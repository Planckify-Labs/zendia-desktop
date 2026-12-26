# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Windows packaging for Zendia: the setup people download (`windows_setup.py`), with optional
Authenticode signing. Inside it is a package for Windows Installer (WiX Toolset v4 `.wxs` manifest,
MajorUpgrade in-place updates, Start Menu/Desktop shortcuts, Add/Remove Programs, and Windows
Default Apps registration for `http`/`https`/HTML), which is never published by itself."""

from __future__ import annotations

import hashlib
import shutil
import struct
import subprocess
import sys
import uuid
import xml.etree.ElementTree as ET
from dataclasses import dataclass
from pathlib import Path

from .brand import ICON_ICO, ICON_PNG, INSTALLER_BANNER, INSTALLER_DIALOG
from .linux import LEGACY_HELPER_NAMES, PackagePaths
from .portability import check_windows_package, remove_build_paths
from .windows_setup import LAUNCHER_PROGRAM, LIBRARY_LIST, SETUP_PROGRAM, add_vc_runtime, libraries_for, write_setup

DEFAULT_UPDATE_FEED_URL = "https://github.com/Planckify-Labs/zendia-desktop/releases/latest/download/update-feed.json"
# Stable UpgradeCode GUID so every Zendia .msi cleanly upgrades previous installations in place.
ZENDIA_MSI_UPGRADE_CODE = "7C9B4E2A-4D1F-4A8E-9C3B-2F6E1D8A5B04"

ZENDIA_WINDOWS_BINARIES: tuple[str, ...] = (
    "zendia.exe",
    "zendia-agent-server.exe",
    "zendia-download-cli.exe",
    "zendia-download-server.exe",
    "zendia-extension-server.exe",
    "zendia-input-server.exe",
    SETUP_PROGRAM,
    "zendia-sync-server.exe",
    "zendia-torrent-server.exe",
)

# Upstream binaries in Build/release/bin that are standalone CLI/Qt tools rather than Zendia runtime helpers.
_EXCLUDED_LADYBIRD_EXES: frozenset[str] = frozenset(
    {
        "ladybird.exe",
        "ladybird-driver.exe",
    }
)


def _is_ladybird_runtime_helper(filename: str, *, has_modern_hub: bool) -> bool:
    """Returns True for Ladybird helper executables needed at runtime (never Test*.exe or CLI tools)."""
    lower = filename.lower()
    if not lower.endswith(".exe") or lower in _EXCLUDED_LADYBIRD_EXES:
        return False
    if lower.startswith("ladybird-"):
        return True
    if not has_modern_hub:
        stem = filename[:-4]
        return stem in LEGACY_HELPER_NAMES
    return False


def _msi_version(raw: str) -> str:
    """Normalizes a semver string into a 3-part numeric Windows Installer ProductVersion (X.Y.Z)."""
    core = raw.split("-", 1)[0].split("+", 1)[0]
    parts = [p for p in core.split(".") if p.isdigit()]
    while len(parts) < 3:
        parts.append("0")
    return ".".join(parts[:3])


def _read_pe_resources(path: Path):
    """`(data, root, rva_to_off, iter_dir)` for the resource tree of a PE32/PE32+ binary, or `None` without one."""
    try:
        data = path.read_bytes()
    except OSError:
        return None
    if len(data) < 0x40 or data[:2] != b"MZ":
        return None
    pe_off = struct.unpack_from("<I", data, 0x3C)[0]
    if pe_off + 24 > len(data) or data[pe_off : pe_off + 4] != b"PE\0\0":
        return None
    num_sections = struct.unpack_from("<H", data, pe_off + 6)[0]
    opt_size = struct.unpack_from("<H", data, pe_off + 20)[0]
    opt_off = pe_off + 24
    if opt_off + 2 > len(data):
        return None
    magic = struct.unpack_from("<H", data, opt_off)[0]
    if magic == 0x10B:
        rsrc_dir_off = opt_off + 96 + 2 * 8
    elif magic == 0x20B:
        rsrc_dir_off = opt_off + 112 + 2 * 8
    else:
        return None
    if rsrc_dir_off + 8 > len(data):
        return None
    rsrc_rva, rsrc_size = struct.unpack_from("<II", data, rsrc_dir_off)
    if rsrc_rva == 0 or rsrc_size == 0:
        return None

    sec_off = opt_off + opt_size
    sections: list[tuple[int, int, int, int]] = []
    for i in range(num_sections):
        off = sec_off + i * 40
        if off + 40 > len(data):
            break
        vsize, vrva, raw_size, raw_ptr = struct.unpack_from("<IIII", data, off + 8)
        sections.append((vrva, max(vsize, raw_size), raw_ptr, raw_size))

    def rva_to_off(rva: int) -> int | None:
        for vrva, span, raw_ptr, raw_size in sections:
            if vrva <= rva < vrva + span:
                delta = rva - vrva
                if delta < raw_size:
                    return raw_ptr + delta
        return None

    rsrc_base = rva_to_off(rsrc_rva)
    if rsrc_base is None:
        return None

    def iter_dir(dir_off: int) -> list[tuple[int, int]]:
        if dir_off + 16 > len(data):
            return []
        num_named, num_id = struct.unpack_from("<HH", data, dir_off + 12)
        entries: list[tuple[int, int]] = []
        pos = dir_off + 16
        for _ in range(num_named + num_id):
            if pos + 8 > len(data):
                break
            entries.append(struct.unpack_from("<II", data, pos))
            pos += 8
        return entries

    return data, rsrc_base, rva_to_off, iter_dir


def pe_has_icon(path: Path) -> bool:
    """Whether Windows has an icon to show for this program (an `RT_GROUP_ICON` resource)."""
    if (resources := _read_pe_resources(path)) is None:
        return False
    _, rsrc_base, _, iter_dir = resources
    return any(type_id == 14 for type_id, _ in iter_dir(rsrc_base))


def read_pe_file_version(path: Path) -> str | None:
    """Extracts the dotted 4-part `VS_FIXEDFILEINFO` file version from a PE32/PE32+ binary, if present.

    Windows Installer's `CostFinalize` compares each MSI `File.Version` entry against existing files on disk
    *before* `RemoveExistingProducts` runs. Linux `wixl` leaves `File.Version` blank unless `DefaultVersion`
    is set on `<File>`, which causes Windows Installer to disallow installing unversioned entries over
    versioned DLLs (e.g. `icuuc78.dll`, `jpeg62.dll`, `sqlite3.dll`) right before `RemoveExistingProducts`
    deletes them, leaving the upgraded installation missing those DLLs.
    """
    if (resources := _read_pe_resources(path)) is None:
        return None
    data, rsrc_base, rva_to_off, iter_dir = resources

    # Resource directory tree: Type (RT_VERSION = 16) -> Name -> Language -> DataEntry.
    for type_id, sub1 in iter_dir(rsrc_base):
        if type_id != 16 or not (sub1 & 0x80000000):
            continue
        for _, sub2 in iter_dir(rsrc_base + (sub1 & 0x7FFFFFFF)):
            if not (sub2 & 0x80000000):
                continue
            for _, leaf in iter_dir(rsrc_base + (sub2 & 0x7FFFFFFF)):
                if leaf & 0x80000000:
                    continue
                leaf_off = rsrc_base + leaf
                if leaf_off + 16 > len(data):
                    continue
                data_rva, data_len = struct.unpack_from("<II", data, leaf_off)
                ver_off = rva_to_off(data_rva)
                if ver_off is None or ver_off + data_len > len(data):
                    continue
                blob = data[ver_off : ver_off + data_len]
                sig_pos = blob.find(b"\xbd\x04\xef\xfe")
                if sig_pos != -1 and sig_pos + 16 <= len(blob):
                    ms, ls = struct.unpack_from("<II", blob, sig_pos + 8)
                    return f"{ms >> 16}.{ms & 0xFFFF}.{ls >> 16}.{ls & 0xFFFF}"
    return None


def annotate_wixl_file_versions(files_wxs_xml: str, stage_dir: Path) -> str:
    """Stamps `DefaultVersion` onto `<File>` elements in `wixl-heat` output for every versioned PE binary."""
    wix_ns = "http://schemas.microsoft.com/wix/2006/wi"
    ET.register_namespace("", wix_ns)
    root = ET.fromstring(files_wxs_xml)
    prefix = "$(var.StageDir)/"
    for elem in root.iter(f"{{{wix_ns}}}File"):
        source = elem.get("Source", "")
        if not source.startswith(prefix):
            continue
        rel = source[len(prefix) :].replace("\\", "/")
        candidate = stage_dir / rel
        if candidate.suffix.lower() not in (".dll", ".exe"):
            continue
        version = read_pe_file_version(candidate)
        if version is not None:
            elem.set("DefaultVersion", version)
    return ET.tostring(root, encoding="unicode", xml_declaration=True)


def finish_wixl_msi(msi_path: Path, *, arch: str) -> None:
    """Sets in the package what `wixl` has no words for.

    `wixl` takes the old version out before the new one is put in, as an installation of its own. If the new one then
    fails or is stopped, neither is left. Taken out inside the installation, the old version comes back.

    It also knows no ARM, so a package for that is written as one for x64, and says here which processor it is for.
    """
    msibuild = shutil.which("msibuild")
    if not msibuild:
        raise RuntimeError("`msibuild` (from `msitools`) is required to build an .msi with `wixl`")
    transitive, registry_key_path, is_64_bit = 0x40, 0x4, 0x100
    attributes = transitive | registry_key_path | is_64_bit
    queries = [
        "UPDATE `InstallExecuteSequence` SET `Sequence` = 1501 WHERE `Action` = 'RemoveExistingProducts'",
        *(
            f"UPDATE `Component` SET `Attributes` = {attributes} WHERE `Component` = '{component}'"
            for component in ("DesktopIcon", "NoDesktopIcon")
        ),
    ]
    subprocess.run([msibuild, str(msi_path), "-q", *queries], check=True)
    if arch == "aarch64":
        summary = ("Installation Database", "Zendia", "Arm64;1033", "{" + str(uuid.uuid4()).upper() + "}")
        subprocess.run([msibuild, str(msi_path), "-s", *summary], check=True)


def verify_msi_upgrade_integrity(msi_path: Path, stage_dir: Path) -> None:
    """Fails packaging if any staged PE binary lost its file version or was omitted from the MSI."""
    msiinfo = shutil.which("msiinfo")
    if not msiinfo:
        return

    def export_table(table: str) -> list[dict[str, str]]:
        out = subprocess.check_output([msiinfo, "export", str(msi_path), table], text=True)
        lines = out.splitlines()
        headers = lines[0].split("\t")
        return [dict(zip(headers, line.split("\t"))) for line in lines[3:] if line.strip()]

    props = {row["Property"]: row.get("Value", "") for row in export_table("Property")}
    if props.get("REINSTALLMODE") != "amus":
        raise RuntimeError(f"Expected REINSTALLMODE=amus in {msi_path}, got {props.get('REINSTALLMODE')!r}")
    order = {row["Action"]: int(row["Sequence"]) for row in export_table("InstallExecuteSequence")}
    if not order["InstallInitialize"] < order["RemoveExistingProducts"] < order["ProcessComponents"]:
        raise RuntimeError(f"{msi_path} takes the old version out where a failed update can't bring it back")

    msi_files: dict[str, str] = {}
    for row in export_table("File"):
        raw_name = row.get("FileName", "")
        long_name = raw_name.split("|", 1)[-1]
        msi_files[long_name.lower()] = row.get("Version", "")

    bin_dir = stage_dir / "bin"
    if not bin_dir.is_dir():
        return
    missing_files: list[str] = []
    missing_versions: list[str] = []
    for item in sorted(bin_dir.iterdir()):
        if not item.is_file() or item.suffix.lower() not in (".dll", ".exe"):
            continue
        key = item.name.lower()
        if key not in msi_files:
            missing_files.append(item.name)
            continue
        expected_ver = read_pe_file_version(item)
        if expected_ver is not None and msi_files[key] != expected_ver:
            missing_versions.append(f"{item.name} (expected {expected_ver}, MSI has {msi_files[key]!r})")

    if missing_files or missing_versions:
        details = []
        if missing_files:
            details.append(f"missing from MSI File table: {', '.join(missing_files)}")
        if missing_versions:
            details.append(f"unversioned/mismatched in MSI File table: {', '.join(missing_versions)}")
        raise RuntimeError(f"MSI upgrade integrity check failed for {msi_path}: {'; '.join(details)}")


# Zendia has an entry of its own there, which opens its setup.
_HIDDEN_FROM_APPS = '    <Property Id="ARPSYSTEMCOMPONENT" Value="1" />\n'

# The setup and the updater say nothing or `DESKTOPICON=0`/`1`. What was said last counts from then on.
_WANTS_DESKTOP_ICON = 'DESKTOPICON="1" OR (NOT DESKTOPICON AND NOT (SAVEDDESKTOPICON="0"))'
_WANTS_NO_DESKTOP_ICON = 'DESKTOPICON="0" OR (NOT DESKTOPICON AND SAVEDDESKTOPICON="0")'

# An update without a window goes where Zendia is already, and keeps what was said about the icon.
_SAVED_PROPERTIES = """    <Property Id="INSTALLFOLDER">
      <RegistrySearch Id="SavedFolder" Root="HKCU" Key="Software\\Zendia" Name="InstallDir" Type="raw" />
    </Property>
    <Property Id="SAVEDDESKTOPICON">
      <RegistrySearch Id="SavedDesktopIcon" Root="HKCU" Key="Software\\Zendia" Name="DesktopIcon" Type="raw" />
    </Property>
"""


def _stage_size(stage_dir: Path) -> int:
    return sum(item.stat().st_size for item in stage_dir.rglob("*") if item.is_file())


def _install_wizard_bitmaps(output_dir: Path) -> None:
    """Puts Zendia's pictures where `wixl`, run in `output_dir`, looks for the setup wizard's before its stock ones."""
    bitmaps = output_dir / "ui" / "bitmaps"
    bitmaps.mkdir(parents=True, exist_ok=True)
    shutil.copy2(INSTALLER_BANNER, bitmaps / "bannrbmp.bmp")
    shutil.copy2(INSTALLER_DIALOG, bitmaps / "dlgbmp.bmp")


@dataclass
class WindowsPackager:
    paths: PackagePaths
    update_feed_url: str = DEFAULT_UPDATE_FEED_URL

    def _guid(self, what: str) -> str:
        return str(uuid.uuid5(uuid.NAMESPACE_DNS, f"zendia.windows.{what}.{self.paths.arch}")).upper()

    def _extra_components(self, *, wix4: bool, installed_bytes: int | None) -> tuple[str, list[str]]:
        """The desktop icon, and Zendia's own entry in Windows' list of apps if it has a setup to remove it with.

        Returns the components, for a place inside `INSTALLFOLDER`, and their names.
        """

        def component(name: str, body: str, condition: str = "") -> str:
            attributes = "" if wix4 else ' Win64="yes"'
            escaped = condition.replace('"', "&quot;")
            if condition and wix4:
                # "Transitive": asked again when the same version is installed over itself.
                attributes += f' Transitive="yes" Condition="{escaped}"'
            inner = f"        <Condition>{escaped}</Condition>\n" if condition and not wix4 else ""
            return (
                f'      <Component Id="{name}" Guid="{self._guid(name)}"{attributes}>\n{inner}{body}      </Component>\n'
            )

        def value(key: str, name: str, text: str, *, kind: str = "string", key_path: bool = False) -> str:
            last = ' KeyPath="yes"' if key_path else ""
            text = text.replace('"', "&quot;")
            return (
                f'        <RegistryValue Root="HKCU" Key="{key}" Name="{name}" Type="{kind}" Value="{text}"{last} />\n'
            )

        settings = "Software\\Zendia"
        shortcut = """        <Shortcut Id="DesktopShortcut"
                  Directory="DesktopFolder"
                  Name="Zendia"
                  Description="Zendia Web Browser"
                  Target="[INSTALLFOLDER]bin\\zendia.exe"
                  WorkingDirectory="INSTALLFOLDER"
                  Icon="ZendiaIcon.ico" />
"""
        components = {
            "DesktopIcon": component(
                "DesktopIcon",
                shortcut + value(settings, "DesktopIcon", "1", key_path=True),
                _WANTS_DESKTOP_ICON,
            ),
            "NoDesktopIcon": component(
                "NoDesktopIcon",
                value(settings, "DesktopIcon", "0", key_path=True),
                _WANTS_NO_DESKTOP_ICON,
            ),
        }
        if installed_bytes is not None:
            apps = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Zendia"
            components["AppsEntry"] = component(
                "AppsEntry",
                value(apps, "DisplayName", "Zendia", key_path=True)
                + value(apps, "DisplayVersion", self.paths.version)
                + value(apps, "Publisher", "Zendia")
                + value(apps, "DisplayIcon", "[INSTALLFOLDER]bin\\zendia.exe,0")
                + value(apps, "InstallLocation", "[INSTALLFOLDER]")
                + value(apps, "UninstallString", f'"[INSTALLFOLDER]bin\\{SETUP_PROGRAM}" --remove')
                + value(apps, "QuietUninstallString", "msiexec.exe /x [ProductCode] /qn")
                + value(apps, "EstimatedSize", str(installed_bytes // 1024), kind="integer")
                + value(apps, "NoModify", "1", kind="integer")
                + value(apps, "NoRepair", "1", kind="integer"),
            )
        return "".join(components.values()), list(components)

    def render_wxs(self, stage_dir: Path, *, icon_path: Path) -> str:
        """Generates a WiX Toolset v4 `.wxs` source file for building `Zendia-<version>-windows-<arch>.msi`."""
        msi_version = _msi_version(self.paths.version)
        wix_arch = "arm64" if self.paths.arch == "aarch64" else "x64"
        stage_str = str(stage_dir)
        reg_guid = self._guid("registry")
        shortcut_guid = self._guid("shortcuts")

        icon_block = (
            f'    <Icon Id="ZendiaIcon.ico" SourceFile="{icon_path}" />\n'
            '    <Property Id="ARPPRODUCTICON" Value="ZendiaIcon.ico" />\n'
        )
        shortcut_icon_attr = '\n                  Icon="ZendiaIcon.ico"'
        has_setup = (stage_dir / "bin" / SETUP_PROGRAM).is_file()
        extras, _ = self._extra_components(wix4=True, installed_bytes=_stage_size(stage_dir) if has_setup else None)
        properties = _SAVED_PROPERTIES + _HIDDEN_FROM_APPS * has_setup

        return f"""<?xml version="1.0" encoding="UTF-8"?>
<Wix xmlns="http://wixtoolset.org/schemas/v4/wxs">
  <Package Name="Zendia"
           Manufacturer="Zendia"
           Version="{msi_version}"
           UpgradeCode="{ZENDIA_MSI_UPGRADE_CODE}"
           Scope="perUser"
           Compressed="yes">
    <SummaryInformation Description="Zendia Web Browser ({wix_arch})" Manufacturer="Zendia" />
    <MajorUpgrade DowngradeErrorMessage="A newer version of Zendia is already installed."
                  AllowSameVersionUpgrades="yes"
                  Schedule="afterInstallInitialize" />
    <MediaTemplate EmbedCab="yes" CompressionLevel="high" />
    <Property Id="REINSTALLMODE" Value="amus" />
{properties}{icon_block}
    <StandardDirectory Id="LocalAppDataFolder">
      <Directory Id="UserProgramsFolder" Name="Programs">
        <Directory Id="INSTALLFOLDER" Name="Zendia" />
      </Directory>
    </StandardDirectory>

    <StandardDirectory Id="ProgramMenuFolder">
      <Directory Id="ApplicationProgramsFolder" Name="Zendia" />
    </StandardDirectory>

    <StandardDirectory Id="DesktopFolder" />

    <ComponentGroup Id="ZendiaFiles" Directory="INSTALLFOLDER">
      <Files Include="{stage_str}\\**" />
    </ComponentGroup>

    <ComponentGroup Id="ZendiaShortcuts">
      <Component Id="ApplicationShortcuts" Directory="ApplicationProgramsFolder" Guid="{shortcut_guid}">
        <Shortcut Id="StartMenuShortcut"
                  Name="Zendia"
                  Description="Zendia Web Browser"
                  Target="[INSTALLFOLDER]bin\\zendia.exe"
                  WorkingDirectory="INSTALLFOLDER"{shortcut_icon_attr}>
          <ShortcutProperty Key="System.AppUserModel.ID" Value="Zendia" />
        </Shortcut>
        <RemoveFolder Id="CleanUpShortCut" Directory="ApplicationProgramsFolder" On="uninstall" />
        <RegistryValue Root="HKCU" Key="Software\\Zendia" Name="Installed" Type="integer" Value="1" KeyPath="yes" />
      </Component>
    </ComponentGroup>

    <ComponentGroup Id="ZendiaBrowserRegistration">
      <Component Id="BrowserCapabilities" Directory="INSTALLFOLDER" Guid="{reg_guid}">
        <RegistryValue Root="HKCU" Key="Software\\Zendia" Name="InstallDir" Type="string" Value="[INSTALLFOLDER]" KeyPath="yes" />
        <RegistryValue Root="HKCU" Key="Software\\Classes\\ZendiaHTML\\shell\\open\\command" Type="string" Value='"[INSTALLFOLDER]bin\\zendia.exe" "%1"' />
        <RegistryValue Root="HKCU" Key="Software\\Classes\\ZendiaURL\\shell\\open\\command" Type="string" Value='"[INSTALLFOLDER]bin\\zendia.exe" "%1"' />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities" Name="ApplicationName" Type="string" Value="Zendia" />
        <RegistryValue Root="HKCU" Key="Software\\Classes\\ZendiaHTML\\DefaultIcon" Type="string" Value="[INSTALLFOLDER]bin\\zendia.exe,0" />
        <RegistryValue Root="HKCU" Key="Software\\Classes\\ZendiaURL\\DefaultIcon" Type="string" Value="[INSTALLFOLDER]bin\\zendia.exe,0" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\DefaultIcon" Type="string" Value="[INSTALLFOLDER]bin\\zendia.exe,0" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities" Name="ApplicationIcon" Type="string" Value="[INSTALLFOLDER]bin\\zendia.exe,0" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities" Name="ApplicationDescription" Type="string" Value="Zendia Web Browser" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\URLAssociations" Name="http" Type="string" Value="ZendiaURL" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\URLAssociations" Name="https" Type="string" Value="ZendiaURL" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\FileAssociations" Name=".html" Type="string" Value="ZendiaHTML" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\FileAssociations" Name=".htm" Type="string" Value="ZendiaHTML" />
        <RegistryValue Root="HKCU" Key="Software\\RegisteredApplications" Name="Zendia" Type="string" Value="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities" />
        <RegistryValue Root="HKCU" Key="Software\\Classes\\AppUserModelId\\Zendia" Name="DisplayName" Type="string" Value="Zendia" />
        <RegistryValue Root="HKCU" Key="Software\\Classes\\AppUserModelId\\Zendia" Name="IconUri" Type="string" Value="[INSTALLFOLDER]share\\zendia.png" />
      </Component>
    </ComponentGroup>

    <ComponentGroup Id="ZendiaExtras" Directory="INSTALLFOLDER">
{extras}    </ComponentGroup>

    <Feature Id="ProductFeature" Title="Zendia Browser" Level="1">
      <ComponentGroupRef Id="ZendiaFiles" />
      <ComponentGroupRef Id="ZendiaShortcuts" />
      <ComponentGroupRef Id="ZendiaBrowserRegistration" />
      <ComponentGroupRef Id="ZendiaExtras" />
    </Feature>
  </Package>
</Wix>
"""

    def _write_license_rtf(self, output_dir: Path) -> Path:
        rtf_path = output_dir / "zendia-license.rtf"
        license_rtf = (
            r"{\rtf1\ansi\deff0{\fonttbl{\f0\fswiss Segoe UI;}}\fs18 "
            r"\b Zendia Web Browser - BSD 2-Clause License\b0\par\par "
            r"Copyright (c) 2026-present, the Zendia developers.\par "
            r"Engine powered by Ladybird (Copyright (c) the Ladybird developers).\par\par "
            r"Redistribution and use in source and binary forms, with or without modification, "
            r"are permitted provided that the following conditions are met:\par\par "
            r"1. Redistributions of source code must retain the above copyright notice, this list "
            r"of conditions and the following disclaimer.\par\par "
            r"2. Redistributions in binary form must reproduce the above copyright notice, this list "
            r"of conditions and the following disclaimer in the documentation and/or other materials "
            r"provided with the distribution.\par\par "
            'THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY '
            r"EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES "
            r"OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT "
            r"SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, "
            r"INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, "
            r"PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS "
            r"INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT "
            r"LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE "
            r"OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.\par}"
        )
        rtf_path.write_text(license_rtf, encoding="utf-8")
        return rtf_path

    def render_wixl_wxs(
        self, *, icon_path: Path, license_rtf: Path | None = None, installed_bytes: int | None = None
    ) -> str:
        """Generates a WiX v3 `.wxs` manifest with a step-by-step setup wizard compatible with Linux `wixl --ext ui`."""
        msi_version = _msi_version(self.paths.version)
        wix_arch = "arm64" if self.paths.arch == "aarch64" else "x64"
        reg_guid = self._guid("registry")
        shortcut_guid = self._guid("shortcuts")

        icon_block = (
            f'    <Icon Id="ZendiaIcon.ico" SourceFile="{icon_path}" />\n'
            '    <Property Id="ARPPRODUCTICON" Value="ZendiaIcon.ico" />\n'
        )
        shortcut_icon_attr = '\n                    Icon="ZendiaIcon.ico"'
        extras, extra_names = self._extra_components(wix4=False, installed_bytes=installed_bytes)
        extra_refs = "".join(f'      <ComponentRef Id="{name}" />\n' for name in extra_names)
        properties = _SAVED_PROPERTIES + _HIDDEN_FROM_APPS * (installed_bytes is not None)

        license_text_control = (
            f'          <Text SourceFile="{license_rtf}" />\n'
            if license_rtf is not None
            else '          <Text>Zendia Web Browser is licensed under the BSD 2-Clause License.</Text>\n'
        )

        return f"""<?xml version="1.0" encoding="UTF-8"?>
<Wix xmlns="http://schemas.microsoft.com/wix/2006/wi">
  <Product Id="*"
           Name="Zendia"
           Manufacturer="Zendia"
           Version="{msi_version}"
           Language="1033"
           UpgradeCode="{ZENDIA_MSI_UPGRADE_CODE}">
    <Package InstallerVersion="500"
             Compressed="yes"
             InstallScope="perUser"
             Description="Zendia Web Browser ({wix_arch})"
             Manufacturer="Zendia" />
    <MajorUpgrade DowngradeErrorMessage="A newer version of Zendia is already installed."
                  AllowSameVersionUpgrades="yes" />
    <Media Id="1" Cabinet="zendia.cab" EmbedCab="yes" />
{properties}{icon_block}
    <Property Id="WIXUI_INSTALLDIR" Value="INSTALLFOLDER" />
    <Property Id="REINSTALLMODE" Value="amus" />
    <Property Id="ARPNOMODIFY" Value="1" />
    <Property Id="WIXUI_EXITDIALOGOPTIONALTEXT" Value="Zendia has been installed. You can launch it from the Start Menu or Desktop shortcut." />

    <Directory Id="TARGETDIR" Name="SourceDir">
      <Directory Id="LocalAppDataFolder">
        <Directory Id="UserProgramsFolder" Name="Programs">
          <Directory Id="INSTALLFOLDER" Name="Zendia" />
        </Directory>
      </Directory>
      <Directory Id="ProgramMenuFolder">
        <Directory Id="ApplicationProgramsFolder" Name="Zendia">
          <Component Id="ApplicationShortcuts" Guid="{shortcut_guid}" Win64="yes">
            <Shortcut Id="StartMenuShortcut"
                      Name="Zendia"
                      Description="Zendia Web Browser"
                      Target="[INSTALLFOLDER]bin\\zendia.exe"
                      WorkingDirectory="INSTALLFOLDER"{shortcut_icon_attr} />
            <RemoveFolder Id="CleanUpShortCut" On="uninstall" />
            <RegistryValue Root="HKCU" Key="Software\\Zendia" Name="Installed" Type="integer" Value="1" KeyPath="yes" />
          </Component>
        </Directory>
      </Directory>
      <Directory Id="DesktopFolder" Name="Desktop" />
    </Directory>

    <DirectoryRef Id="INSTALLFOLDER">
      <Component Id="BrowserCapabilities" Guid="{reg_guid}" Win64="yes">
        <RegistryValue Root="HKCU" Key="Software\\Zendia" Name="InstallDir" Type="string" Value="[INSTALLFOLDER]" KeyPath="yes" />
        <RegistryValue Root="HKCU" Key="Software\\Classes\\ZendiaHTML\\shell\\open\\command" Type="string" Value='"[INSTALLFOLDER]bin\\zendia.exe" "%1"' />
        <RegistryValue Root="HKCU" Key="Software\\Classes\\ZendiaURL\\shell\\open\\command" Type="string" Value='"[INSTALLFOLDER]bin\\zendia.exe" "%1"' />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities" Name="ApplicationName" Type="string" Value="Zendia" />
        <RegistryValue Root="HKCU" Key="Software\\Classes\\ZendiaHTML\\DefaultIcon" Type="string" Value="[INSTALLFOLDER]bin\\zendia.exe,0" />
        <RegistryValue Root="HKCU" Key="Software\\Classes\\ZendiaURL\\DefaultIcon" Type="string" Value="[INSTALLFOLDER]bin\\zendia.exe,0" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\DefaultIcon" Type="string" Value="[INSTALLFOLDER]bin\\zendia.exe,0" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities" Name="ApplicationIcon" Type="string" Value="[INSTALLFOLDER]bin\\zendia.exe,0" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities" Name="ApplicationDescription" Type="string" Value="Zendia Web Browser" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\URLAssociations" Name="http" Type="string" Value="ZendiaURL" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\URLAssociations" Name="https" Type="string" Value="ZendiaURL" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\FileAssociations" Name=".html" Type="string" Value="ZendiaHTML" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\FileAssociations" Name=".htm" Type="string" Value="ZendiaHTML" />
        <RegistryValue Root="HKCU" Key="Software\\RegisteredApplications" Name="Zendia" Type="string" Value="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities" />
        <RegistryValue Root="HKCU" Key="Software\\Classes\\AppUserModelId\\Zendia" Name="DisplayName" Type="string" Value="Zendia" />
        <RegistryValue Root="HKCU" Key="Software\\Classes\\AppUserModelId\\Zendia" Name="IconUri" Type="string" Value="[INSTALLFOLDER]share\\zendia.png" />
      </Component>
{extras}    </DirectoryRef>

    <Feature Id="ProductFeature" Title="Zendia Browser" Level="1">
      <ComponentGroupRef Id="ZendiaFiles" />
      <ComponentRef Id="ApplicationShortcuts" />
      <ComponentRef Id="BrowserCapabilities" />
{extra_refs}    </Feature>

    <UIRef Id="ZendiaSetupUI" />
  </Product>

  <Fragment>
    <UI Id="ZendiaSetupUI">
      <TextStyle Id="WixUI_Font_Normal" FaceName="Tahoma" Size="8" />
      <TextStyle Id="WixUI_Font_Bigger" FaceName="Tahoma" Size="12" />
      <TextStyle Id="WixUI_Font_Title" FaceName="Tahoma" Size="9" Bold="yes" />
      <Property Id="DefaultUIFont" Value="WixUI_Font_Normal" />

      <DialogRef Id="ErrorDlg" />
      <DialogRef Id="FatalError" />
      <DialogRef Id="FilesInUse" />
      <DialogRef Id="MsiRMFilesInUse" />
      <DialogRef Id="PrepareDlg" />
      <DialogRef Id="ProgressDlg" />
      <DialogRef Id="ResumeDlg" />
      <DialogRef Id="UserExit" />
      <DialogRef Id="WelcomeDlg" />
      <DialogRef Id="VerifyReadyDlg" />
      <DialogRef Id="ExitDialog" />
      <DialogRef Id="MaintenanceWelcomeDlg" />
      <DialogRef Id="MaintenanceTypeDlg" />
      <DialogRef Id="CancelDlg" />
      <DialogRef Id="OutOfDiskDlg" />
      <DialogRef Id="OutOfRbDiskDlg" />
      <DialogRef Id="WaitForCostingDlg" />

      <Dialog Id="ZendiaLicenseDlg" Width="370" Height="270" Title="[ProductName] Setup">
        <Control Id="LicenseAcceptedCheckBox" Type="CheckBox" X="20" Y="207" Width="330" Height="18" CheckBoxValue="1" Property="LicenseAccepted" Text="I accept the terms in the License Agreement" />
        <Control Id="Back" Type="PushButton" X="180" Y="243" Width="56" Height="17" Text="Back">
          <Publish Event="NewDialog" Value="WelcomeDlg">1</Publish>
        </Control>
        <Control Id="Next" Type="PushButton" X="236" Y="243" Width="56" Height="17" Default="yes" Text="Next" DisableCondition="LicenseAccepted &lt;&gt; &quot;1&quot;" EnableCondition="LicenseAccepted = &quot;1&quot;">
          <Publish Event="NewDialog" Value="ZendiaInstallDirDlg" Condition="LicenseAccepted = &quot;1&quot;" />
        </Control>
        <Control Id="Cancel" Type="PushButton" X="304" Y="243" Width="56" Height="17" Cancel="yes" Text="Cancel">
          <Publish Event="SpawnDialog" Value="CancelDlg" />
        </Control>
        <Control Id="BannerBitmap" Type="Bitmap" X="0" Y="0" Width="370" Height="44" TabSkip="no" Text="WixUI_Bmp_Banner" />
        <Control Id="BannerLine" Type="Line" X="0" Y="44" Width="370" Height="0" />
        <Control Id="Title" Type="Text" X="15" Y="6" Width="280" Height="15" Transparent="yes" NoPrefix="yes" Text="{{\\WixUI_Font_Title}}End-User License Agreement" />
        <Control Id="Description" Type="Text" X="25" Y="23" Width="300" Height="15" Transparent="yes" NoPrefix="yes" Text="Please read the following license agreement carefully." />
        <Control Id="LicenseText" Type="ScrollableText" X="20" Y="60" Width="330" Height="140" Sunken="yes" TabSkip="no">
{license_text_control}        </Control>
        <Control Id="BottomLine" Type="Line" X="0" Y="234" Width="370" Height="0" />
      </Dialog>

      <Dialog Id="ZendiaInstallDirDlg" Width="370" Height="270" Title="[ProductName] Setup">
        <Control Id="Folder" Type="Edit" X="20" Y="92" Width="330" Height="18" Property="WIXUI_INSTALLDIR" Indirect="yes" />
        <Control Id="Back" Type="PushButton" X="180" Y="243" Width="56" Height="17" Text="Back">
          <Publish Event="NewDialog" Value="ZendiaLicenseDlg" />
        </Control>
        <Control Id="Next" Type="PushButton" X="236" Y="243" Width="56" Height="17" Default="yes" Text="Next">
          <Publish Event="SetTargetPath" Value="[WIXUI_INSTALLDIR]" Order="1" />
          <Publish Event="NewDialog" Value="VerifyReadyDlg" Order="2" />
        </Control>
        <Control Id="Cancel" Type="PushButton" X="304" Y="243" Width="56" Height="17" Cancel="yes" Text="Cancel">
          <Publish Event="SpawnDialog" Value="CancelDlg" />
        </Control>
        <Control Id="BannerBitmap" Type="Bitmap" X="0" Y="0" Width="370" Height="44" TabSkip="no" Text="WixUI_Bmp_Banner" />
        <Control Id="BannerLine" Type="Line" X="0" Y="44" Width="370" Height="0" />
        <Control Id="Title" Type="Text" X="15" Y="6" Width="280" Height="15" Transparent="yes" NoPrefix="yes" Text="{{\\WixUI_Font_Title}}Destination Folder" />
        <Control Id="Description" Type="Text" X="25" Y="23" Width="300" Height="15" Transparent="yes" NoPrefix="yes" Text="Choose the folder where [ProductName] will be installed." />
        <Control Id="FolderLabel" Type="Text" X="20" Y="70" Width="330" Height="20" NoPrefix="yes" Text="Install [ProductName] to:" />
        <Control Id="FolderNote" Type="Text" X="20" Y="122" Width="330" Height="40" NoPrefix="yes" Text="Click Next to install to this folder, or enter a different installation path above." />
        <Control Id="BottomLine" Type="Line" X="0" Y="234" Width="370" Height="0" />
      </Dialog>

      <Publish Dialog="WelcomeDlg" Control="Next" Event="NewDialog" Value="ZendiaLicenseDlg" Condition="NOT Installed" />
      <Publish Dialog="WelcomeDlg" Control="Next" Event="NewDialog" Value="VerifyReadyDlg" Condition="Installed AND PATCH" />

      <Publish Dialog="VerifyReadyDlg" Control="Back" Event="NewDialog" Value="ZendiaInstallDirDlg" Order="1" Condition="NOT Installed" />
      <Publish Dialog="VerifyReadyDlg" Control="Back" Event="NewDialog" Value="MaintenanceTypeDlg" Order="2" Condition="Installed AND NOT PATCH" />
      <Publish Dialog="VerifyReadyDlg" Control="Back" Event="NewDialog" Value="WelcomeDlg" Order="3" Condition="Installed AND PATCH" />

      <Publish Dialog="MaintenanceWelcomeDlg" Control="Next" Event="NewDialog" Value="MaintenanceTypeDlg" />
      <Publish Dialog="MaintenanceTypeDlg" Control="RepairButton" Event="NewDialog" Value="VerifyReadyDlg" />
      <Publish Dialog="MaintenanceTypeDlg" Control="RemoveButton" Event="NewDialog" Value="VerifyReadyDlg" />
      <Publish Dialog="MaintenanceTypeDlg" Control="Back" Event="NewDialog" Value="MaintenanceWelcomeDlg" />

      <Publish Dialog="ExitDialog" Control="Finish" Event="EndDialog" Value="Return" Order="999" />

      <InstallUISequence>
        <Show Dialog="WelcomeDlg" Before="ProgressDlg" Condition="NOT Installed OR PATCH" />
      </InstallUISequence>
    </UI>

    <UIRef Id="WixUI_Common" />
  </Fragment>
</Wix>
"""

    def package_windows(
        self,
        output_dir: Path,
        *,
        build_setup: bool = False,
        keep_package: bool = False,
        sign_cert: str | None = None,
        timestamp_url: str = "http://timestamp.digicert.com",
    ) -> dict[str, Path | None]:
        output_dir = output_dir.resolve()
        output_dir.mkdir(parents=True, exist_ok=True)
        # The setup carries the package, and only tests look at it by itself.
        build_package = build_setup or keep_package

        stage_dir = output_dir / "Zendia"
        if stage_dir.exists():
            shutil.rmtree(stage_dir)
        bin_dir = stage_dir / "bin"
        bin_dir.mkdir(parents=True, exist_ok=True)

        # Ladybird's `platform_init` resolves `share/Lagom` from `find_prefix(app_dir)` (`<prefix>/bin` -> `<prefix>`),
        # so all executables and DLLs live in `<INSTALLFOLDER>/bin` alongside `<INSTALLFOLDER>/share/Lagom`.
        lagom_share = stage_dir / "share" / "Lagom"
        lagom_share.mkdir(parents=True, exist_ok=True)
        (lagom_share / "package-format").write_text("WindowsInstall\n", encoding="utf-8")
        (lagom_share / "update-feed-url").write_text(f"{self.update_feed_url}\n", encoding="utf-8")

        zendia_bin = self.paths.zendia_bin_dir
        if zendia_bin and zendia_bin.is_dir():
            for name in ZENDIA_WINDOWS_BINARIES:
                src = zendia_bin / name
                if src.is_file():
                    shutil.copy2(src, bin_dir / name)

        engine_dir = self.paths.engine_build_dir
        if engine_dir and engine_dir.is_dir():
            has_modern_hub = any(
                (engine_dir / sub / "ladybird-hub.exe").is_file() for sub in ("bin", "libexec")
            )
            for bin_sub in ("bin", "libexec"):
                engine_bin = engine_dir / bin_sub
                if not engine_bin.is_dir():
                    continue
                for item in sorted(engine_bin.iterdir()):
                    if not item.is_file():
                        continue
                    suffix = item.suffix.lower()
                    if suffix == ".dll":
                        shutil.copy2(item, bin_dir / item.name)
                    elif suffix == ".exe" and _is_ladybird_runtime_helper(item.name, has_modern_hub=has_modern_hub):
                        shutil.copy2(item, bin_dir / item.name)

            # Fallback for vcpkg runtime DLLs that were not copied into `Build/release/bin`.
            for triplet in ("x64-windows", "arm64-windows"):
                vcpkg_bin = engine_dir / "vcpkg_installed" / triplet / "bin"
                if not vcpkg_bin.is_dir():
                    continue
                for item in sorted(vcpkg_bin.iterdir()):
                    if item.is_file() and item.suffix.lower() == ".dll":
                        dst = bin_dir / item.name
                        if not dst.exists():
                            shutil.copy2(item, dst)

            engine_share = engine_dir / "share" / "Lagom"
            if engine_share.is_dir():
                shutil.copytree(engine_share, lagom_share, dirs_exist_ok=True)
        # Bundle an up-to-date Mozilla CA root store so sites using newer roots (e.g. Certainly Root R1
        # for open.spotify.com) verify cleanly on Windows where OpenSSL does not trigger WinHTTP CTL downloads.
        cacert_dst = lagom_share / "cacert.pem"
        if not cacert_dst.is_file():
            for candidate in (
                Path("/etc/ssl/certs/ca-certificates.crt"),
                Path("/etc/pki/tls/certs/ca-bundle.crt"),
                Path("/etc/ssl/cert.pem"),
            ):
                if candidate.is_file():
                    shutil.copy2(candidate, cacert_dst)
                    break
        (lagom_share / "zendia-version").write_text(f"{self.paths.version}\n", encoding="utf-8")
        shutil.copy2(ICON_PNG, stage_dir / "share" / "zendia.png")

        if unbranded := [exe.name for exe in sorted(bin_dir.glob("*.exe")) if not pe_has_icon(exe)]:
            print(
                f"warning: no Zendia icon in {', '.join(unbranded)}. Build the engine with "
                "Meta/windows-identity.cmake and Zendia's programs for an MSVC target.",
                file=sys.stderr,
            )

        if missing := add_vc_runtime(bin_dir, self.paths.arch):
            print(
                f"warning: {', '.join(missing)} not found. Without them, Zendia does not start on a PC that has no "
                "Microsoft C++ runtime. Set ZENDIA_VC_REDIST_DIR to the folder that has them.",
                file=sys.stderr,
            )
        check_windows_package(bin_dir, arch=self.paths.arch)
        # NB: The extension host is built from the cgx-webext checkout beside this one (Zendia/Cargo.toml), so the
        #     programs name its folder too. The builds may be on another drive, or linked to from here.
        build_folders = [self.paths.source_root, self.paths.source_root.parent / "cgx-webext", Path.home()]
        for folder in (self.paths.engine_build_dir, self.paths.zendia_bin_dir):
            if folder:
                build_folders += [folder.absolute(), folder.resolve()]
        remove_build_paths((path for path in stage_dir.rglob("*") if path.is_file()), build_folders)
        setup_program = bin_dir / SETUP_PROGRAM
        setup_libraries = libraries_for(setup_program, bin_dir) if setup_program.is_file() else []
        if setup_program.is_file():
            names = "".join(f"{library.name}\n" for library in setup_libraries)
            (bin_dir / LIBRARY_LIST).write_text(names, encoding="utf-8")

        icon_path = output_dir / "zendia.ico"
        shutil.copy2(ICON_ICO, icon_path)
        wxs_text = self.render_wxs(stage_dir, icon_path=icon_path)
        # Validate XML well-formedness on every host OS.
        ET.fromstring(wxs_text)
        wxs_path = output_dir / "zendia-installer.wxs"
        wxs_path.write_text(wxs_text, encoding="utf-8")

        msi_name = f"Zendia-{self.paths.version}-windows-{self.paths.arch}.msi"
        msi_path: Path | None = None
        setup_path: Path | None = None
        setup_sha: Path | None = None

        launcher = (zendia_bin or Path()) / LAUNCHER_PROGRAM
        if build_setup and not (setup_program.is_file() and launcher.is_file()):
            raise FileNotFoundError(f"Expected `{SETUP_PROGRAM}` and `{LAUNCHER_PROGRAM}` in {zendia_bin}")

        if build_package:
            if not (bin_dir / "zendia.exe").is_file():
                raise FileNotFoundError(f"Expected `zendia.exe` in {zendia_bin} before building the setup")
            if not (bin_dir / "ladybird-hub.exe").is_file() and not (bin_dir / "Hub.exe").is_file():
                raise FileNotFoundError(f"Expected `ladybird-hub.exe` in {engine_dir} before building the setup")
            wix = shutil.which("wix")
            wixl = shutil.which("wixl")
            wixl_heat = shutil.which("wixl-heat")
            wix_arch = "arm64" if self.paths.arch == "aarch64" else "x64"
            msi_path = output_dir / msi_name
            if wix:
                subprocess.run(
                    [wix, "build", "-arch", wix_arch, "-o", str(msi_path), str(wxs_path)],
                    cwd=output_dir,
                    check=True,
                )
            elif wixl and wixl_heat:
                license_rtf = self._write_license_rtf(output_dir)
                _install_wizard_bitmaps(output_dir)
                wixl_wxs = output_dir / "zendia-installer-wixl.wxs"
                wixl_text = self.render_wixl_wxs(
                    icon_path=icon_path,
                    license_rtf=license_rtf,
                    installed_bytes=_stage_size(stage_dir) if setup_program.is_file() else None,
                )
                ET.fromstring(wixl_text)
                wixl_wxs.write_text(wixl_text, encoding="utf-8")

                files_wxs = output_dir / "zendia-files-wixl.wxs"
                staged_files = sorted(str(p) for p in stage_dir.rglob("*") if p.is_file())
                heat_proc = subprocess.run(
                    [
                        wixl_heat,
                        "--directory-ref",
                        "INSTALLFOLDER",
                        "--component-group",
                        "ZendiaFiles",
                        "--var",
                        "var.StageDir",
                        "--win64",
                        "-p",
                        f"{stage_dir}/",
                    ],
                    input="\n".join(staged_files) + "\n",
                    text=True,
                    capture_output=True,
                    check=True,
                )
                files_wxs.write_text(annotate_wixl_file_versions(heat_proc.stdout, stage_dir), encoding="utf-8")
                subprocess.run(
                    [
                        wixl,
                        "--ext",
                        "ui",
                        "-a",
                        "x64",
                        "-D",
                        f"StageDir={stage_dir}",
                        "-D",
                        "Win64=yes",
                        "-o",
                        str(msi_path),
                        str(wixl_wxs),
                        str(files_wxs),
                    ],
                    cwd=output_dir,
                    check=True,
                )
                finish_wixl_msi(msi_path, arch=self.paths.arch)
                verify_msi_upgrade_integrity(msi_path, stage_dir)
            else:
                raise RuntimeError("Need either WiX Toolset v4 (`wix`) or Linux `msitools` (`wixl` + `wixl-heat`) for --build-setup")
            if sign_cert and msi_path.is_file():
                _sign(msi_path, sign_cert, timestamp_url)
            if build_setup:
                # NB: The launcher is the start of the setup, so it loses its build folders like the staged programs.
                clean_launcher = output_dir / LAUNCHER_PROGRAM
                shutil.copy2(launcher, clean_launcher)
                remove_build_paths([clean_launcher], build_folders)
                setup_path = write_setup(
                    msi_path.with_name(f"{msi_path.stem}-setup.exe"),
                    launcher=clean_launcher,
                    program=setup_program,
                    libraries=setup_libraries,
                    package=msi_path,
                    version=self.paths.version,
                    installed_bytes=_stage_size(stage_dir),
                )
                clean_launcher.unlink()
                if sign_cert:
                    _sign(setup_path, sign_cert, timestamp_url)
                setup_sha = _write_sha256(setup_path)
            if not keep_package:
                msi_path.unlink()
                msi_path = None

        return {
            "stage_dir": stage_dir,
            "wxs": wxs_path,
            "icon": icon_path,
            "package": msi_path,
            "setup": setup_path,
            "sha256": setup_sha,
        }


def _sign(path: Path, certificate: str, timestamp_url: str) -> None:
    signtool = shutil.which("signtool")
    if not signtool:
        raise RuntimeError("`signtool` is required for --sign-cert")
    subprocess.run(
        [signtool, "sign", "/fd", "SHA256", "/tr", timestamp_url, "/td", "SHA256", "/f", certificate, str(path)],
        check=True,
    )


def _write_sha256(path: Path) -> Path:
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            digest.update(chunk)
    sidecar = path.with_name(f"{path.name}.sha256")
    sidecar.write_text(f"{digest.hexdigest()}  {path.name}\n", encoding="utf-8")
    return sidecar
