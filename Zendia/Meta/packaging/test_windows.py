# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Unit tests for Windows packaging and `.ico` generation in `packaging.windows`."""

from __future__ import annotations

import shutil
import struct
import subprocess
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

from .app_icon import render_zendia_icon_svg, write_ico_from_pngs
from .brand import ICNS_ENTRIES, ICON_ICNS, ICON_ICO, ICON_SVG, INSTALLER_BANNER, INSTALLER_DIALOG, MASCOT_DATA
from .linux import PackagePaths
from .windows import WindowsPackager, read_pe_file_version, pe_has_icon


def _make_minimal_pe64_with_version(major: int, minor: int, build: int, rev: int) -> bytes:
    """Builds a minimal PE32+ binary containing a single RT_VERSION resource with VS_FIXEDFILEINFO."""
    pe_off = 0x80
    rsrc_rva = 0x2000
    rsrc_raw_off = 0x200
    # 3 nested resource directory tables (16 + 8 = 24 bytes each) + 1 data entry (16 bytes) = 88 bytes.
    dir1_off = 0
    dir2_off = 24
    dir3_off = 48
    leaf_off = 72
    blob_off = 88

    vs_fixed = struct.pack(
        "<13I",
        0xFEEF04BD,
        0x00010000,
        (major << 16) | minor,
        (build << 16) | rev,
        (major << 16) | minor,
        (build << 16) | rev,
        0x3F,
        0,
        0x40004,
        2,
        0,
        0,
        0,
    )
    ver_blob = b"\x00" * 40 + vs_fixed

    rsrc = bytearray()
    # Level 1 (Type = RT_VERSION = 16)
    rsrc += struct.pack("<IIHHHH", 0, 0, 0, 0, 0, 1)
    rsrc += struct.pack("<II", 16, 0x80000000 | dir2_off)
    # Level 2 (Name = 1)
    rsrc += struct.pack("<IIHHHH", 0, 0, 0, 0, 0, 1)
    rsrc += struct.pack("<II", 1, 0x80000000 | dir3_off)
    # Level 3 (Language = 0x0409)
    rsrc += struct.pack("<IIHHHH", 0, 0, 0, 0, 0, 1)
    rsrc += struct.pack("<II", 0x0409, leaf_off)
    # DataEntry
    rsrc += struct.pack("<IIII", rsrc_rva + blob_off, len(ver_blob), 0, 0)
    rsrc += ver_blob

    buf = bytearray(rsrc_raw_off + len(rsrc))
    buf[0:2] = b"MZ"
    struct.pack_into("<I", buf, 0x3C, pe_off)
    buf[pe_off : pe_off + 4] = b"PE\0\0"
    opt_size = 240  # PE32+ standard optional header with 16 data directories
    struct.pack_into("<HHIIIHH", buf, pe_off + 4, 0x8664, 1, 0, 0, 0, opt_size, 0x2022)
    opt_off = pe_off + 24
    struct.pack_into("<H", buf, opt_off, 0x20B)  # PE32+
    struct.pack_into("<I", buf, opt_off + 108, 16)  # NumberOfRvaAndSizes
    struct.pack_into("<II", buf, opt_off + 112 + 2 * 8, rsrc_rva, len(rsrc))  # Resource directory
    sec_off = opt_off + opt_size
    buf[sec_off : sec_off + 8] = b".rsrc\0\0\0"
    struct.pack_into("<IIII", buf, sec_off + 8, len(rsrc), rsrc_rva, len(rsrc), rsrc_raw_off)
    buf[rsrc_raw_off : rsrc_raw_off + len(rsrc)] = rsrc
    return bytes(buf)


class WindowsPackagingTests(unittest.TestCase):
    def _make_fake_trees(self, root: Path) -> PackagePaths:
        engine = root / "Build" / "release"
        (engine / "bin").mkdir(parents=True)
        (engine / "vcpkg_installed" / "x64-windows" / "bin").mkdir(parents=True)
        (engine / "share" / "Lagom" / "themes").mkdir(parents=True)

        # Runtime helpers that must be packaged.
        (engine / "bin" / "ladybird-hub.exe").write_bytes(b"MZ-hub")
        (engine / "bin" / "ladybird-render.exe").write_bytes(b"MZ-render")
        (engine / "bin" / "ladybird-net.exe").write_bytes(b"MZ-net")
        (engine / "bin" / "liblagom-core.dll").write_bytes(b"MZ-core-dll")

        # Test/CLI/legacy executables that must be excluded.
        (engine / "bin" / "TestAK.exe").write_bytes(b"MZ-test")
        (engine / "bin" / "ladybird.exe").write_bytes(b"MZ-qt")
        (engine / "bin" / "ladybird-driver.exe").write_bytes(b"MZ-driver")
        (engine / "bin" / "Hub.exe").write_bytes(b"MZ-legacy-hub")

        # Fallback vcpkg DLLs (one overlapping, one unique with a real PE VS_VERSION_INFO resource).
        (engine / "vcpkg_installed" / "x64-windows" / "bin" / "liblagom-core.dll").write_bytes(b"OLD")
        (engine / "vcpkg_installed" / "x64-windows" / "bin" / "libcurl.dll").write_bytes(
            _make_minimal_pe64_with_version(8, 23, 0, 0)
        )

        (engine / "share" / "Lagom" / "themes" / "Default.ini").write_text("[Color]\n", encoding="utf-8")

        zendia_bins = root / "Zendia" / "target" / "release"
        zendia_bins.mkdir(parents=True)
        for name in (
            "zendia.exe",
            "zendia-agent-server.exe",
            "zendia-download-cli.exe",
            "zendia-download-server.exe",
            "zendia-extension-server.exe",
            "zendia-input-server.exe",
            "zendia-plugin-host.exe",
            "zendia-sync-server.exe",
            "zendia-torrent-server.exe",
        ):
            (zendia_bins / name).write_bytes(b"MZ-zendia")

        return PackagePaths(
            source_root=root,
            zendia_root=root / "Zendia",
            engine_build_dir=engine,
            zendia_bin_dir=zendia_bins,
            mascot_data_path=root / "missing-mascot.rs",
            version="0.1.0",
            arch="x86_64",
        )

    def test_stages_bin_layout_excludes_tests_and_generates_valid_wxs(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            paths = self._make_fake_trees(root)
            out_dir = root / "dist"
            result = WindowsPackager(paths=paths).package_windows(out_dir, build_msi=False)

            stage_dir = result["stage_dir"]
            assert stage_dir is not None
            bin_dir = stage_dir / "bin"
            share_dir = stage_dir / "share" / "Lagom"

            # Zendia binaries + runtime helpers + DLLs live in `bin/`.
            self.assertTrue((bin_dir / "zendia.exe").is_file())
            self.assertTrue((bin_dir / "zendia-sync-server.exe").is_file())
            self.assertTrue((bin_dir / "zendia-download-cli.exe").is_file())
            self.assertTrue((bin_dir / "ladybird-hub.exe").is_file())
            self.assertTrue((bin_dir / "ladybird-render.exe").is_file())
            self.assertEqual((bin_dir / "liblagom-core.dll").read_bytes(), b"MZ-core-dll")
            self.assertEqual(read_pe_file_version(bin_dir / "libcurl.dll"), "8.23.0.0")

            # Test/CLI/legacy executables are excluded.
            self.assertFalse((bin_dir / "TestAK.exe").exists())
            self.assertFalse((bin_dir / "ladybird.exe").exists())
            self.assertFalse((bin_dir / "ladybird-driver.exe").exists())
            self.assertFalse((bin_dir / "Hub.exe").exists())

            # Resources and updater markers live in `share/Lagom/`.
            self.assertEqual((share_dir / "package-format").read_text(encoding="utf-8").strip(), "WindowsInstall")
            self.assertEqual((share_dir / "zendia-version").read_text(encoding="utf-8").strip(), "0.1.0")
            self.assertTrue((share_dir / "themes" / "Default.ini").is_file())

            # WiX v4 manifest parses cleanly and targets `[INSTALLFOLDER]bin\zendia.exe`.
            wxs_path = result["wxs"]
            assert wxs_path is not None
            wxs_text = wxs_path.read_text(encoding="utf-8")
            ET.fromstring(wxs_text)
            self.assertIn('Target="[INSTALLFOLDER]bin\\zendia.exe"', wxs_text)
            self.assertIn('"[INSTALLFOLDER]bin\\zendia.exe" "%1"', wxs_text)

    def test_build_msi_requires_zendia_and_hub_binaries(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            paths = self._make_fake_trees(root)
            (paths.zendia_bin_dir / "zendia.exe").unlink()
            with self.assertRaises(FileNotFoundError):
                WindowsPackager(paths=paths).package_windows(root / "dist", build_msi=True)

    def test_write_ico_from_pngs_packs_valid_header(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fake_png = b"\x89PNG\r\n\x1a\n" + b"payload"
            p16 = root / "16.png"
            p256 = root / "256.png"
            p16.write_bytes(fake_png)
            p256.write_bytes(fake_png + b"extra")
            ico = write_ico_from_pngs({16: p16, 256: p256}, root / "zendia.ico")
            raw = ico.read_bytes()
            reserved, ico_type, count = struct.unpack_from("<HHH", raw, 0)
            self.assertEqual((reserved, ico_type, count), (0, 1, 2))
            w1, h1 = struct.unpack_from("<BB", raw, 6)
            w2, h2 = struct.unpack_from("<BB", raw, 22)
            self.assertEqual((w1, h1), (16, 16))
            self.assertEqual((w2, h2), (0, 0))  # 256px is encoded as 0 in ICO directory entries.

    def test_pe_has_icon_reads_the_resource_types(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            program = Path(tmp) / "a.exe"
            program.write_bytes(_make_minimal_pe64_with_version(1, 2, 3, 4))
            self.assertFalse(pe_has_icon(program))
            # The same tree with its one type changed from `RT_VERSION` to `RT_GROUP_ICON`.
            raw = bytearray(program.read_bytes())
            struct.pack_into("<I", raw, 0x200 + 16, 14)
            program.write_bytes(bytes(raw))
            self.assertTrue(pe_has_icon(program))
            program.write_bytes(b"MZ-not-a-program")
            self.assertFalse(pe_has_icon(program))

    def test_committed_brand_icon_matches_the_emblem(self) -> None:
        # Run `packaging/brand.py` after changing the emblem.
        self.assertEqual(ICON_SVG.read_text(encoding="utf-8"), render_zendia_icon_svg(MASCOT_DATA))
        raw = ICON_ICO.read_bytes()
        _, ico_type, count = struct.unpack_from("<HHH", raw, 0)
        sizes = {struct.unpack_from("<B", raw, 6 + 16 * index)[0] or 256 for index in range(count)}
        self.assertEqual(ico_type, 1)
        self.assertLessEqual({16, 32, 48, 256}, sizes)

        icns = ICON_ICNS.read_bytes()
        self.assertEqual((icns[:4], struct.unpack(">I", icns[4:8])[0]), (b"icns", len(icns)))
        offset, entries = 8, []
        while offset < len(icns):
            code, length = icns[offset : offset + 4], struct.unpack_from(">I", icns, offset + 4)[0]
            # A PNG's width is the first field of its header chunk.
            entries.append((code, struct.unpack_from(">I", icns, offset + 8 + 16)[0]))
            offset += length
        self.assertEqual(tuple(entries), ICNS_ENTRIES)

    def test_build_msi_with_wixl_on_linux(self) -> None:
        if not (shutil.which("wixl") and shutil.which("wixl-heat")):
            self.skipTest("wixl / wixl-heat not installed")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            paths = self._make_fake_trees(root)
            result = WindowsPackager(paths=paths).package_windows(root / "dist", build_msi=True)
            msi = result["msi"]
            sha = result["sha256"]
            assert msi is not None and sha is not None
            self.assertTrue(msi.is_file())
            self.assertTrue(sha.is_file())
            # Real MSI Compound File Binary magic header expected by `updater.rs`.
            self.assertEqual(msi.read_bytes()[:8], b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1")
            if shutil.which("msiinfo"):
                # The wizard shows Zendia's pictures, not `wixl`'s stock ones.
                for binary, expected in (
                    ("Binary.WixUI_Bmp_Banner", INSTALLER_BANNER),
                    ("Binary.WixUI_Bmp_Dialog", INSTALLER_DIALOG),
                ):
                    embedded = subprocess.check_output(["msiinfo", "extract", str(msi), binary])
                    self.assertEqual(embedded, expected.read_bytes(), binary)

                registry = subprocess.check_output(["msiinfo", "export", str(msi), "Registry"], text=True)
                for key in (
                    "Classes\\ZendiaHTML\\DefaultIcon",
                    "Classes\\ZendiaURL\\DefaultIcon",
                    "StartMenuInternet\\Zendia\\DefaultIcon",
                    "ApplicationIcon",
                    "AppUserModelId\\Zendia",
                    "IconUri",
                ):
                    self.assertIn(key, registry)

                def export_table(table: str) -> list[dict[str, str]]:
                    out = subprocess.check_output(["msiinfo", "export", str(msi), table], text=True)
                    lines = out.splitlines()
                    headers = lines[0].split("\t")
                    return [dict(zip(headers, line.split("\t"))) for line in lines[3:] if line.strip()]

                dialogs = {row["Dialog"]: row for row in export_table("Dialog")}
                controls = export_table("Control")
                events = export_table("ControlEvent")
                for dlg in ("WelcomeDlg", "ZendiaLicenseDlg", "ZendiaInstallDirDlg", "VerifyReadyDlg", "ProgressDlg", "ExitDialog"):
                    self.assertIn(dlg, dialogs)

                by_dlg: dict[str, dict[str, dict[str, str]]] = {}
                for ctl in controls:
                    by_dlg.setdefault(ctl["Dialog_"], {})[ctl["Control"]] = ctl

                # Verify MSI ICE23 / Error 2834: every dialog's Control_Next pointers form a single closed loop
                # starting from Control_First (except 1-control/error dialogs with no Control_Next pointers at all).
                for dlg_name, dlg_row in dialogs.items():
                    ctls = by_dlg.get(dlg_name, {})
                    first = dlg_row["Control_First"]
                    self.assertIn(first, ctls, f"{dlg_name}: missing Control_First {first!r}")
                    for col in ("Control_Default", "Control_Cancel"):
                        if dlg_row[col]:
                            self.assertIn(dlg_row[col], ctls, f"{dlg_name}: missing {col} {dlg_row[col]!r}")
                    with_next = {cid for cid, crow in ctls.items() if crow.get("Control_Next")}
                    if not with_next:
                        continue
                    visited: list[str] = []
                    cur = first
                    while cur:
                        if cur in visited:
                            self.assertEqual(cur, first, f"{dlg_name}: Control_Next loop does not return to {first!r}")
                            break
                        self.assertIn(cur, ctls, f"{dlg_name}: dangling Control_Next {cur!r}")
                        visited.append(cur)
                        cur = ctls[cur].get("Control_Next", "")
                    else:
                        self.fail(f"{dlg_name}: Control_Next chain from {first!r} terminated early at {visited[-1]!r}")
                    self.assertEqual(
                        set(visited),
                        with_next,
                        f"{dlg_name}: Control_Next does not form a single loop (visited={visited}, with_next={sorted(with_next)})",
                    )

                for ev in events:
                    if ev["Event"] in ("NewDialog", "SpawnDialog", "SpawnWaitDialog"):
                        self.assertIn(ev["Argument"], dialogs, f"Missing target dialog for {ev}")

                # Verify RTF license text has a delimiter space after every `\par` before text/numbers.
                license_ctl = by_dlg["ZendiaLicenseDlg"]["LicenseText"]["Text"]
                self.assertIn(r"\par\par Copyright (c)", license_ctl)
                self.assertIn(r"\par\par 1. Redistributions", license_ctl)
                self.assertIn(r"\par\par 2. Redistributions", license_ctl)
                self.assertIn(r'\par\par THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"', license_ctl)

                # Verify MajorUpgrade safety: versioned PE DLLs must carry their PE FileVersion in MSI `File.Version`,
                # REINSTALLMODE must be `amus`, and AllowSameVersionUpgrades must be enabled so upgrades never drop DLLs.
                file_rows = {row["FileName"].split("|", 1)[-1]: row for row in export_table("File")}
                self.assertEqual(file_rows["libcurl.dll"]["Version"], "8.23.0.0")
                props = {row["Property"]: row.get("Value", "") for row in export_table("Property")}
                self.assertEqual(props.get("REINSTALLMODE"), "amus")
                upgrade_props = {row.get("ActionProperty", "") for row in export_table("Upgrade")}
                self.assertIn("WIX_SAME_VERSION_UPGRADE_DETECTED", upgrade_props)


if __name__ == "__main__":
    unittest.main()
