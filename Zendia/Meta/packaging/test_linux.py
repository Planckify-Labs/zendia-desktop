# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Unit tests for Linux ELF RUNPATH rewriting in `packaging.linux`."""

from __future__ import annotations

import os
import shutil
import stat
import struct
import subprocess
import tempfile
import unittest
from pathlib import Path

from .linux import (
    _DT_NULL,
    _DT_RPATH,
    _DT_RUNPATH,
    _DT_STRSZ,
    _DT_STRTAB,
    _PT_DYNAMIC,
    _PT_LOAD,
    _discover_runtime_dlopen_libs,
    _read_elf_runpaths,
    _rewrite_elf_runpath,
    _strip_debug_info,
    _verify_packaged_runpaths,
)


def _make_minimal_elf(
    runpath: bytes | None,
    *,
    is_64bit: bool = True,
    little_endian: bool = True,
    tag: int = _DT_RUNPATH,
) -> bytes:
    """Builds a minimal valid ELF binary containing PT_LOAD, PT_DYNAMIC, and a .dynstr table."""
    endian = "<" if little_endian else ">"
    ei_class = 2 if is_64bit else 1
    ei_data = 1 if little_endian else 2

    strtab = b"\x00libfoo.so.0\x00"
    rpath_str_offset = len(strtab)
    if runpath is not None:
        strtab += runpath + b"\x00"
    strtab += b"tail.so\x00"

    if is_64bit:
        ehdr_size = 64
        ph_size = 56
        dyn_fmt = endian + "qQ"
        dyn_size = 16
    else:
        ehdr_size = 52
        ph_size = 32
        dyn_fmt = endian + "iI"
        dyn_size = 8

    phoff = ehdr_size
    phnum = 2
    dyn_off = phoff + phnum * ph_size
    dyn_entries: list[tuple[int, int]] = []
    # Strtab follows the dynamic table (max 4 entries: STRTAB, STRSZ, optional RPATH/RUNPATH, NULL).
    dyn_count = 4 if runpath is not None else 3
    strtab_off = dyn_off + dyn_count * dyn_size
    strtab_vaddr = 0x400000 + strtab_off

    dyn_entries.append((_DT_STRTAB, strtab_vaddr))
    dyn_entries.append((_DT_STRSZ, len(strtab)))
    if runpath is not None:
        dyn_entries.append((tag, rpath_str_offset))
    dyn_entries.append((_DT_NULL, 0))

    dyn_bytes = b"".join(struct.pack(dyn_fmt, t, v) for t, v in dyn_entries)
    total_size = strtab_off + len(strtab)

    ident = b"\x7fELF" + bytes([ei_class, ei_data, 1, 0]) + b"\x00" * 8
    if is_64bit:
        ehdr = ident + struct.pack(
            endian + "HHIQQQIHHHHHH",
            3,  # ET_DYN
            62,  # EM_X86_64
            1,  # EV_CURRENT
            0,  # e_entry
            phoff,
            0,  # e_shoff
            0,  # e_flags
            ehdr_size,
            ph_size,
            phnum,
            0,
            0,
            0,
        )
        ph_load = struct.pack(
            endian + "IIQQQQQQ",
            _PT_LOAD,
            5,  # PF_R | PF_X
            0,
            0x400000,
            0x400000,
            total_size,
            total_size,
            0x1000,
        )
        ph_dyn = struct.pack(
            endian + "IIQQQQQQ",
            _PT_DYNAMIC,
            6,
            dyn_off,
            0x400000 + dyn_off,
            0x400000 + dyn_off,
            len(dyn_bytes),
            len(dyn_bytes),
            8,
        )
    else:
        ehdr = ident + struct.pack(
            endian + "HHIIIIIHHHHHH",
            3,
            3,
            1,
            0,
            phoff,
            0,
            0,
            ehdr_size,
            ph_size,
            phnum,
            0,
            0,
            0,
        )
        ph_load = struct.pack(
            endian + "IIIIIIII",
            _PT_LOAD,
            0,
            0x400000,
            0x400000,
            total_size,
            total_size,
            5,
            0x1000,
        )
        ph_dyn = struct.pack(
            endian + "IIIIIIII",
            _PT_DYNAMIC,
            dyn_off,
            0x400000 + dyn_off,
            0x400000 + dyn_off,
            len(dyn_bytes),
            len(dyn_bytes),
            6,
            4,
        )

    blob = ehdr + ph_load + ph_dyn + dyn_bytes + strtab
    assert len(blob) == total_size
    return blob


class ElfRunpathTests(unittest.TestCase):
    def test_rewrite_elf64_and_elf32_both_endians_and_tags(self) -> None:
        old = b"/home/dev/ladybird/Build/release/vcpkg_installed/x64-linux-dynamic/lib:/home/dev/ladybird/Build/release/lib:"
        with tempfile.TemporaryDirectory() as tmp:
            for is_64bit in (True, False):
                for little_endian in (True, False):
                    for tag in (_DT_RUNPATH, _DT_RPATH):
                        p = Path(tmp) / f"bin_{is_64bit}_{little_endian}_{tag}"
                        p.write_bytes(_make_minimal_elf(old, is_64bit=is_64bit, little_endian=little_endian, tag=tag))
                        self.assertEqual(_read_elf_runpaths(p), [old.decode()])

                        changed = _rewrite_elf_runpath(p, "$ORIGIN:$ORIGIN/../lib")
                        self.assertTrue(changed)
                        self.assertEqual(_read_elf_runpaths(p), ["$ORIGIN:$ORIGIN/../lib"])

                        # Rewriting again to the same value is a no-op.
                        self.assertFalse(_rewrite_elf_runpath(p, "$ORIGIN:$ORIGIN/../lib"))
                        # Trailing strings in .dynstr remain intact.
                        self.assertIn(b"\x00tail.so\x00", p.read_bytes())

    def test_rewrite_breaks_hardlink_without_mutating_source(self) -> None:
        old = b"/home/dev/ladybird/Build/release/lib:/home/dev/ladybird/Build/release/vcpkg/lib"
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / "build_lib.so"
            dst = Path(tmp) / "packaged_lib.so"
            src.write_bytes(_make_minimal_elf(old))
            os.link(src, dst)
            self.assertEqual(src.stat().st_ino, dst.stat().st_ino)

            self.assertTrue(_rewrite_elf_runpath(dst, "$ORIGIN"))
            # Hardlink was broken: source still has its original build-tree runpath.
            self.assertNotEqual(src.stat().st_ino, dst.stat().st_ino)
            self.assertEqual(_read_elf_runpaths(src), [old.decode()])
            self.assertEqual(_read_elf_runpaths(dst), ["$ORIGIN"])

    def test_rewrite_preserves_hardlink_when_already_matching(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / "vcpkg_lib.so"
            dst = Path(tmp) / "packaged_vcpkg_lib.so"
            src.write_bytes(_make_minimal_elf(b"$ORIGIN"))
            os.link(src, dst)

            self.assertFalse(_rewrite_elf_runpath(dst, "$ORIGIN"))
            self.assertEqual(src.stat().st_ino, dst.stat().st_ino)

    def test_rewrite_preserves_readonly_mode_and_ignores_non_elf(self) -> None:
        old = b"/home/dev/ladybird/Build/release/lib:"
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "ro.so"
            p.write_bytes(_make_minimal_elf(old))
            p.chmod(0o555)
            self.assertTrue(_rewrite_elf_runpath(p, "$ORIGIN"))
            self.assertEqual(_read_elf_runpaths(p), ["$ORIGIN"])
            self.assertEqual(stat.S_IMODE(p.stat().st_mode), 0o555)

            script = Path(tmp) / "launcher.sh"
            script.write_text("#!/bin/sh\necho hi\n", encoding="utf-8")
            self.assertFalse(_rewrite_elf_runpath(script, "$ORIGIN"))

            no_rpath = Path(tmp) / "no_rpath"
            no_rpath.write_bytes(_make_minimal_elf(None))
            self.assertFalse(_rewrite_elf_runpath(no_rpath, "$ORIGIN"))

    def test_verify_packaged_runpaths(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "libexec").mkdir()
            (root / "lib").mkdir()
            (root / "libexec" / "ladybird-render").write_bytes(_make_minimal_elf(b"$ORIGIN:$ORIGIN/../lib"))
            (root / "lib" / "liblagom-web.so.0").write_bytes(_make_minimal_elf(b"$ORIGIN"))
            _verify_packaged_runpaths(root)

            (root / "libexec" / "stale").write_bytes(_make_minimal_elf(b"/abs/Build/release/lib"))
            with self.assertRaises(RuntimeError):
                _verify_packaged_runpaths(root)

    def test_rewrite_real_engine_binary_if_built(self) -> None:
        source_root = Path(__file__).resolve().parents[3]
        render_bin = source_root / "Build" / "release" / "libexec" / "ladybird-render"
        readelf = shutil.which("readelf")
        if not render_bin.is_file() or not readelf:
            self.skipTest("Build/release/libexec/ladybird-render or readelf not available")

        with tempfile.TemporaryDirectory() as tmp:
            copy_bin = Path(tmp) / "ladybird-render"
            shutil.copy2(render_bin, copy_bin)
            self.assertTrue(_rewrite_elf_runpath(copy_bin, "$ORIGIN:$ORIGIN/../lib"))
            out = subprocess.check_output([readelf, "-d", str(copy_bin)], text=True)
            self.assertIn("[$ORIGIN:$ORIGIN/../lib]", out)

    def test_strip_keeps_function_names_and_never_touches_a_shared_file(self) -> None:
        compiler, nm, readelf = (shutil.which(tool) for tool in ("cc", "nm", "readelf"))
        if not compiler or not nm or not readelf or not shutil.which("strip"):
            self.skipTest("cc, nm, readelf or strip not available")
        with tempfile.TemporaryDirectory() as tmp:
            names = ("a.c", "built.so", "copied.so", "plain.so", "text.txt")
            source, built, copied, plain, text = (Path(tmp) / name for name in names)
            source.write_text("static __attribute__((noinline, used)) int hidden_function(int a) { return a + 1; }\n")
            subprocess.run([compiler, "-g", "-shared", "-fPIC", "-Wl,--build-id", "-o", built, source], check=True)
            shutil.copy2(built, copied)
            copied.chmod(0o555)
            text.write_text("not a program")
            subprocess.run([compiler, "-shared", "-fPIC", "-o", plain, source], check=True)
            plain_bytes = plain.read_bytes()

            def sections(path: Path) -> str:
                return subprocess.check_output([readelf, "-SW", path], text=True)

            def build_id(path: Path) -> str:
                return subprocess.check_output([readelf, "-n", path], text=True).split("Build ID:")[1].split()[0]

            self.assertIn(".debug_info", sections(copied))
            _strip_debug_info([copied, plain, text])
            self.assertEqual(plain.read_bytes(), plain_bytes, "a library without debug info is left alone")
            self.assertNotIn(".debug_", sections(copied))
            self.assertIn("hidden_function", subprocess.check_output([nm, copied], text=True))
            self.assertEqual(build_id(copied), build_id(built))
            self.assertEqual(stat.S_IMODE(copied.stat().st_mode), 0o555)
            self.assertEqual(text.read_text(), "not a program")

            linked = Path(tmp) / "linked.so"
            os.link(built, linked)
            with self.assertRaises(RuntimeError):
                _strip_debug_info([linked])
            self.assertIn(".debug_info", sections(built))

    def test_discover_runtime_dlopen_libs(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            vcpkg_lib = Path(tmp) / "lib"
            vcpkg_lib.mkdir()
            avcodec_real = vcpkg_lib / "libavcodec-ladybird.so.63.24.100"
            avcodec_real.write_bytes(b"fake")
            os.symlink(avcodec_real.name, vcpkg_lib / "libavcodec-ladybird.so.63")
            swr_real = vcpkg_lib / "libswresample-ladybird.so.7.6.100"
            swr_real.write_bytes(b"fake")
            os.symlink(swr_real.name, vcpkg_lib / "libswresample-ladybird.so.7")
            (vcpkg_lib / "libunrelated.so.1").write_bytes(b"fake")

            found_names = sorted(p.name for p in _discover_runtime_dlopen_libs([vcpkg_lib]))
            self.assertEqual(
                found_names,
                [
                    "libavcodec-ladybird.so.63",
                    "libavcodec-ladybird.so.63.24.100",
                    "libswresample-ladybird.so.7",
                    "libswresample-ladybird.so.7.6.100",
                ],
            )


if __name__ == "__main__":
    unittest.main()
