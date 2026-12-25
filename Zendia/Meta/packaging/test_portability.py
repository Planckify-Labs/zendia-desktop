# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Unit tests for the check that a package starts on other computers, in `packaging.portability`."""

from __future__ import annotations

import platform
import shutil
import struct
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from . import portability
from .linux import SYSTEM_LIB_PREFIXES, _discover_ldd_libs
from .portability import NotPortable
from .portability import check_linux_package
from .portability import check_windows_package
from .portability import is_too_new
from .portability import linux_needs
from .portability import remove_build_paths

_SUM = "float sum(const float* a, int n) { float s = 0; for (int i = 0; i < n; i++) s += a[i] * 1.5f; return s; }\n"


def _windows_program(major: int, minor: int) -> bytes:
    """The headers of a 64-bit Windows program without any code, which says the oldest Windows it runs on."""
    data = bytearray(0x200)
    data[0:2] = b"MZ"
    struct.pack_into("<I", data, 0x3C, 0x80)
    data[0x80:0x84] = b"PE\0\0"
    struct.pack_into("<HHIIIHH", data, 0x84, 0x8664, 0, 0, 0, 0, 240, 0x22)
    struct.pack_into("<H", data, 0x98, 0x20B)
    struct.pack_into("<HH", data, 0x98 + 48, major, minor)
    return bytes(data)


class PortabilityTests(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        (self.root / "bin").mkdir()
        (self.root / "lib").mkdir()

    def _compile(self, name: str, *flags: str, source: str = _SUM) -> Path:
        compiler = shutil.which("cc")
        if not compiler or not shutil.which("objdump") or platform.machine() != "x86_64":
            self.skipTest("needs cc and objdump on x86-64")
        code = self.root / "code.c"
        code.write_text(source)
        output = self.root / name
        subprocess.run([compiler, "-O2", "-shared", "-fPIC", *flags, "-o", output, code], check=True)
        return output

    def _check(self) -> None:
        check_linux_package(self.root, arch="x86_64", system_libs=SYSTEM_LIB_PREFIXES)

    def test_versions_of_the_oldest_linux(self) -> None:
        for version in ("GLIBC_2.35", "GLIBC_2.4", "GLIBCXX_3.4.30", "CXXABI_1.3.13", "GCC_12.0.0", "OPENSSL_3.5.0"):
            self.assertFalse(is_too_new(version), version)
        # A program with `GLIBC_ABI_DT_RELR` does not start on Ubuntu 22.04 even if all its numbers are old enough.
        for version in ("GLIBC_2.36", "GLIBC_2.100", "GLIBC_3", "GLIBCXX_3.4.31", "CXXABI_1.3.15", "GLIBC_ABI_DT_RELR"):
            self.assertTrue(is_too_new(version), version)

    def test_reads_what_a_program_needs(self) -> None:
        # A weak version: the program starts without it.
        text = (
            "Dynamic Section:\n  NEEDED               libc.so.6\n  SONAME               liba.so\n\n"
            "Version definitions:\n1 0x01 0x0c0f0e92 OWN_9\n\nVersion References:\n  required from libc.so.6:\n"
            "    0x09691a75 0x00 03 GLIBC_2.2.5\n    0x069691b9 0x02 22 GLIBC_2.39\n"
        )
        with (
            mock.patch.object(portability, "_tool", return_value="objdump"),
            mock.patch.object(subprocess, "run", return_value=mock.Mock(stdout=text)),
        ):
            self.assertEqual(linux_needs(Path("a")), (["libc.so.6"], ["GLIBC_2.2.5"]))

    def test_refuses_a_newer_linux(self) -> None:
        self._compile("bin/zendia", "-march=x86-64-v2")
        with mock.patch.object(portability, "linux_needs", return_value=(["libc.so.6"], ["GLIBC_2.44"])):
            with self.assertRaisesRegex(NotPortable, r"zendia \(GLIBC_2\.44\) need a newer Linux than Ubuntu 22\.04"):
                self._check()

    def test_refuses_instructions_of_newer_processors(self) -> None:
        with mock.patch.object(portability, "linux_needs", return_value=([], [])):
            self._compile("bin/zendia", "-march=x86-64-v2")
            self._check()
            for level in ("x86-64-v3", "x86-64-v4"):
                self._compile("lib/liblagom-ak.so.0", f"-march={level}")
                with self.assertRaisesRegex(NotPortable, r"^(?s:.*)liblagom-ak\.so\.0 .*older processors"):
                    self._check()
            (self.root / "lib" / "liblagom-ak.so.0").unlink()
            # It picks the code for the processor while it runs.
            self._compile("lib/libdav1d.so.7", "-march=x86-64-v3")
            self._check()

    def test_refuses_a_library_that_is_nowhere(self) -> None:
        self._compile("lib/libother.so.1", "-Wl,-soname,libother.so.1")
        source = "float sum(const float*, int); float twice(const float* a, int n) { return 2 * sum(a, n); }\n"
        self._compile("bin/zendia", str(self.root / "lib" / "libother.so.1"), source=source)
        with mock.patch.object(portability, "is_too_new", return_value=False):
            self._check()
            (self.root / "lib" / "libother.so.1").unlink()
            with self.assertRaisesRegex(NotPortable, r"libother\.so\.1 \(for zendia\) is not in the package"):
                self._check()

    def test_bundles_libatomic(self) -> None:
        library = self._compile("lib/libuser.so", "-Wl,--no-as-needed", "-latomic")
        self.assertEqual([path.name for path in _discover_ldd_libs([library], [self.root / "lib"])], ["libatomic.so.1"])

    def test_refuses_a_newer_windows(self) -> None:
        folder = self.root / "bin"
        (folder / "zendia.exe").write_bytes(_windows_program(6, 0))
        (folder / "broken.dll").write_bytes(b"MZ-not-a-program")
        (folder / "zendia-setup.files").write_text("a.dll\n")
        check_windows_package(folder, arch="aarch64")
        (folder / "new.dll").write_bytes(_windows_program(10, 1))
        with self.assertRaisesRegex(NotPortable, r"new\.dll \(10\.1\) need a newer Windows than 10"):
            check_windows_package(folder, arch="aarch64")

    def test_removes_the_folders_it_was_built_in(self) -> None:
        home = Path("/home/somebody")
        source = home / "work" / "zendia"
        program = self.root / "zendia.exe"
        built = [
            b"MZ\0/home/somebody/.cargo/registry/lib.rs\0",
            b"/home/somebody/work/zendia\\AK\\Format.cpp\0",
            "\\home\\somebody\\vcpkg".encode("utf-16-le"),
        ]
        program.write_bytes(b"".join(built))
        remove_build_paths([program], [home, source])
        after = program.read_bytes()
        self.assertEqual(len(after), len(b"".join(built)))
        self.assertNotIn(b"somebody", after)
        self.assertNotIn("somebody".encode("utf-16-le"), after)
        self.assertNotIn(b"work", after)
        self.assertIn(b"/.cargo/registry/lib.rs\0", after)
        self.assertIn(b"\\AK\\Format.cpp\0", after)


if __name__ == "__main__":
    unittest.main()
