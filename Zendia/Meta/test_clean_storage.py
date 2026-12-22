#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Tests for clean_storage.py, on small made-up target directories. Run this file directly."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from clean_storage import CargoTarget  # noqa: E402
from clean_storage import delete  # noqa: E402
from clean_storage import freed_bytes  # noqa: E402
from clean_storage import ninja_leftovers  # noqa: E402

DAY = 86400
NOW = 1_800_000_000


def base36(number: int) -> str:
    digits = ""
    while number:
        number, digit = divmod(number, 36)
        digits = "0123456789abcdefghijklmnopqrstuvwxyz"[digit] + digits
    return digits


class CleanStorageTest(unittest.TestCase):
    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.profile = self.root / "Zendia/target/debug"
        (self.profile / "deps").mkdir(parents=True)
        self.count = 0

    def add_unit(self, name, deps=(), *, age=0.0, stem=None, ours=True, source=True, rustc=1, failed=False) -> str:
        """Writes one unit as cargo does. `deps` are hashes returned by earlier calls. Returns the unit's hash."""
        self.count += 1
        unit_hash = f"{self.count:016x}"
        stem = stem or f"lib-{name}"
        directory = self.profile / ".fingerprint" / f"{name}-{unit_hash}"
        directory.mkdir(parents=True)
        info = {
            "rustc": rustc,
            "features": "[]",
            "path": 7,
            "profile": 1,
            "deps": [[hash(self.names[dep]) % 1000, self.names[dep], False, int(dep, 16)] for dep in deps],
        }
        self.names = {**self.names, unit_hash: name}
        (directory / f"{stem}.json").write_text(json.dumps(info))
        (directory / stem).write_text("" if failed else int(unit_hash, 16).to_bytes(8, "little").hex())
        (directory / "invoked.timestamp").touch()
        source_path = self.root / "Zendia" / name / "lib.rs" if ours else Path("/registry") / name / "lib.rs"
        if ours and source:
            source_path.parent.mkdir(parents=True, exist_ok=True)
            source_path.touch()
        crate = name.replace("-", "_")
        (self.profile / f"deps/{crate}-{unit_hash}.d").write_text(f"out: {source_path} other.rs\n")
        (self.profile / f"deps/lib{crate}-{unit_hash}.rlib").write_text("code")
        for path in directory.iterdir():
            os.utime(path, (NOW - age * DAY, NOW - age * DAY))
        return unit_hash

    names: dict[str, str] = {}

    def add_session(self, crate: str, cache: str, age: float, suffix: str = "done") -> Path:
        started = base36(int((NOW - age * DAY + 0.03) * 1_000_000))
        directory = self.profile / "incremental" / f"{crate}-{cache}"
        session = directory / f"s-{started}-abc-{suffix}"
        session.mkdir(parents=True)
        (directory / f"s-{started}-abc.lock").touch()
        return session

    def target(self, shared: bool = False) -> CargoTarget:
        return CargoTarget(self.root / "Zendia/target", self.root / "Zendia", self.root, shared)

    def stale(self, keep_days: float = 3, shared: bool = False) -> set[str]:
        return {unit.hash for unit in self.target(shared).stale_units(NOW - keep_days * DAY)}

    def test_a_new_dependency_retires_the_old_unit_and_what_was_built_on_it(self) -> None:
        serde = self.add_unit("serde", ours=False, age=0.5)
        old_core = self.add_unit("core", [serde], age=0.5)
        old_app = self.add_unit("app", [old_core], age=0.5, stem="bin-app")
        printing = self.add_unit("printing", age=0.1)
        new_core = self.add_unit("core", [serde, printing], age=0.1)
        self.add_unit("app", [new_core], age=0.1, stem="bin-app")
        self.assertEqual(self.stale(), {old_core, old_app})

    def test_other_checkouts_in_the_same_directory_keep_their_units(self) -> None:
        serde = self.add_unit("serde", ours=False, age=0.5)
        self.add_unit("core", age=0.5)
        self.add_unit("core", [serde], age=0.1)
        self.assertEqual(self.stale(shared=True), set())

    def test_variants_stay_while_they_are_used(self) -> None:
        old_serde = self.add_unit("serde", ours=False, age=2)
        new_serde = self.add_unit("serde", ours=False, age=1)
        old_app = self.add_unit("app", [old_serde], age=2, stem="bin-app")
        self.add_unit("app", [new_serde], age=1, stem="bin-app")
        self.assertEqual(self.stale(keep_days=3), set())
        self.assertEqual(self.stale(keep_days=0), {old_app, old_serde})

    def test_the_only_build_of_a_program_stays_however_old(self) -> None:
        serde = self.add_unit("serde", ours=False, age=90)
        self.add_unit("app", [serde], age=90, stem="bin-app")
        self.assertEqual(self.stale(), set())

    def test_the_variant_linked_as_the_built_program_stays(self) -> None:
        old = self.add_unit("app", age=9, stem="bin-app")
        self.add_unit("app", age=8, stem="bin-app")
        self.assertEqual(self.stale(), {old})
        os.link(self.profile / f"deps/libapp-{old}.rlib", self.profile / "app")
        self.assertEqual(self.stale(), set())

    def test_a_removed_source_file_and_an_old_compiler_retire_units(self) -> None:
        removed = self.add_unit("removed", age=0.2, source=False)
        old_compiler = self.add_unit("app", age=0.2, rustc=0)
        self.add_unit("app", age=0.1)
        self.assertEqual(self.stale(), {removed, old_compiler})

    def test_a_dependency_rebuilt_later_is_still_found(self) -> None:
        rebuilt = self.add_unit("serde", ours=False, age=9)
        app = self.add_unit("app", [rebuilt], age=9, stem="bin-app")
        info_path = self.profile / f".fingerprint/app-{app}/bin-app.json"
        info = json.loads(info_path.read_text())
        info["deps"][0][3] = 999
        info_path.write_text(json.dumps(info))
        self.assertEqual(self.stale(), set())
        self.add_unit("serde", ours=False, age=9.5, rustc=0)
        old_png = self.add_unit("png", ours=False, age=9.5)
        old_serde = self.add_unit("serde", [old_png], ours=False, age=9.5, rustc=0)
        self.assertLessEqual({old_png, old_serde}, self.stale())

    def test_a_second_run_finds_nothing(self) -> None:
        serde = self.add_unit("serde", ours=False, age=5)
        lib_old = self.add_unit("core", [serde], age=5)
        self.add_unit("app", [lib_old], age=5, stem="bin-app")
        self.add_unit("core", [serde], age=4)
        for keep_days in (3, 0):
            for unit in self.target().stale_units(NOW - keep_days * DAY):
                for path in unit.files:
                    delete(path)
            self.assertEqual(self.stale(keep_days), set())

    def test_an_unusable_linked_program_does_not_hold_its_dependencies(self) -> None:
        serde = self.add_unit("serde", ours=False, age=5)
        app = self.add_unit("app", [serde], age=5, stem="bin-app")
        self.add_unit("app", age=4, stem="bin-app")
        os.link(self.profile / f"deps/libapp-{app}.rlib", self.profile / "app")
        self.assertEqual(self.stale(), {app, serde})

    def test_incremental_caches_follow_their_unit(self) -> None:
        self.add_unit("app", age=0.5)
        dependency = self.add_unit("dep", age=0.2)
        self.add_unit("app", [dependency], age=0.1)
        old_cache = self.add_session("app", "old", 0.5).parent
        replaced = self.add_session("app", "new", 0.3)
        interrupted = self.add_session("app", "new", 0.05, "working")
        current = self.add_session("app", "new", 0.1)
        target = self.target()
        caches, sessions = target.stale_incremental(target.stale_units(NOW - 3 * DAY), NOW - 3 * DAY)
        self.assertEqual(caches, [old_cache])
        self.assertIn(replaced, sessions)
        self.assertIn(interrupted, sessions)
        self.assertNotIn(current, sessions)

    def test_a_crate_that_fails_to_compile_keeps_its_cache(self) -> None:
        self.add_unit("app", age=0.1, failed=True)
        self.add_session("app", "cache", 6)
        target = self.target()
        self.assertEqual(target.stale_incremental(target.stale_units(NOW), NOW), ([], []))

    def test_hard_links_that_stay_free_nothing(self) -> None:
        inside, outside = self.root / "inside", self.root / "outside"
        inside.write_bytes(b"x" * 65536)
        size = freed_bytes([inside])
        self.assertGreater(size, 0)
        os.link(inside, outside)
        self.assertEqual(freed_bytes([inside]), 0)
        self.assertEqual(freed_bytes([inside, outside]), size)

    @unittest.skipUnless(shutil.which("ninja"), "needs ninja")
    def test_listing_ninja_leftovers_deletes_nothing(self) -> None:
        build = self.root / "Build/release"
        build.mkdir(parents=True)
        rule = "rule touch\n command = touch $out\n"
        (build / "build.ninja").write_text(f"{rule}build kept: touch\nbuild dropped: touch\n")
        subprocess.run(["ninja"], cwd=build, check=True, capture_output=True)
        (build / "build.ninja").write_text(f"{rule}build kept: touch\n")
        self.assertEqual(ninja_leftovers(self.root), [build / "dropped"])
        self.assertTrue((build / "dropped").exists())


if __name__ == "__main__":
    unittest.main()
