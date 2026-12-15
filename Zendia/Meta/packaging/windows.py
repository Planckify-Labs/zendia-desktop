# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Windows packaging for Zendia: WiX Toolset v4 `.wxs` manifest, `.msi` installer
(with MajorUpgrade in-place updates, Start Menu/Desktop shortcuts, Add/Remove Programs,
and Windows Default Apps registration for `http`/`https`/HTML), and optional Authenticode signing."""

from __future__ import annotations

import hashlib
import shutil
import subprocess
import uuid
import xml.etree.ElementTree as ET
from dataclasses import dataclass
from pathlib import Path

from .linux import PackagePaths

DEFAULT_UPDATE_FEED_URL = "https://github.com/Planckify-Labs/zendia-desktop/releases/latest/download/update-feed.json"
# Stable UpgradeCode GUID so every Zendia .msi cleanly upgrades previous installations in place.
ZENDIA_MSI_UPGRADE_CODE = "7C9B4E2A-4D1F-4A8E-9C3B-2F6E1D8A5B04"


def _msi_version(raw: str) -> str:
    """Normalizes a semver string into a 3-part numeric Windows Installer ProductVersion (X.Y.Z)."""
    core = raw.split("-", 1)[0].split("+", 1)[0]
    parts = [p for p in core.split(".") if p.isdigit()]
    while len(parts) < 3:
        parts.append("0")
    return ".".join(parts[:3])


@dataclass
class WindowsPackager:
    paths: PackagePaths
    update_feed_url: str = DEFAULT_UPDATE_FEED_URL

    def render_wxs(self, stage_dir: Path) -> str:
        """Generates a WiX Toolset v4 `.wxs` source file for building `Zendia-<version>-windows-<arch>.msi`."""
        msi_version = _msi_version(self.paths.version)
        wix_arch = "arm64" if self.paths.arch == "aarch64" else "x64"
        stage_str = str(stage_dir)
        reg_guid = str(uuid.uuid5(uuid.NAMESPACE_DNS, f"zendia.windows.registry.{self.paths.arch}")).upper()
        shortcut_guid = str(uuid.uuid5(uuid.NAMESPACE_DNS, f"zendia.windows.shortcuts.{self.paths.arch}")).upper()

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
                  Schedule="afterInstallInitialize" />
    <MediaTemplate EmbedCab="yes" CompressionLevel="high" />

    <StandardDirectory Id="LocalAppDataFolder">
      <Directory Id="INSTALLFOLDER" Name="Zendia" />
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
                  Target="[INSTALLFOLDER]zendia.exe"
                  WorkingDirectory="INSTALLFOLDER" />
        <Shortcut Id="DesktopShortcut"
                  Directory="DesktopFolder"
                  Name="Zendia"
                  Description="Zendia Web Browser"
                  Target="[INSTALLFOLDER]zendia.exe"
                  WorkingDirectory="INSTALLFOLDER" />
        <RemoveFolder Id="CleanUpShortCut" Directory="ApplicationProgramsFolder" On="uninstall" />
        <RegistryValue Root="HKCU" Key="Software\\Zendia" Name="Installed" Type="integer" Value="1" KeyPath="yes" />
      </Component>
    </ComponentGroup>

    <ComponentGroup Id="ZendiaBrowserRegistration">
      <Component Id="BrowserCapabilities" Directory="INSTALLFOLDER" Guid="{reg_guid}">
        <RegistryValue Root="HKCU" Key="Software\\Zendia" Name="InstallDir" Type="string" Value="[INSTALLFOLDER]" KeyPath="yes" />
        <RegistryValue Root="HKCU" Key="Software\\Classes\\ZendiaHTML\\shell\\open\\command" Type="string" Value='"[INSTALLFOLDER]zendia.exe" "%1"' />
        <RegistryValue Root="HKCU" Key="Software\\Classes\\ZendiaURL\\shell\\open\\command" Type="string" Value='"[INSTALLFOLDER]zendia.exe" "%1"' />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities" Name="ApplicationName" Type="string" Value="Zendia" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities" Name="ApplicationDescription" Type="string" Value="Zendia Web Browser" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\URLAssociations" Name="http" Type="string" Value="ZendiaURL" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\URLAssociations" Name="https" Type="string" Value="ZendiaURL" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\FileAssociations" Name=".html" Type="string" Value="ZendiaHTML" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\FileAssociations" Name=".htm" Type="string" Value="ZendiaHTML" />
        <RegistryValue Root="HKCU" Key="Software\\RegisteredApplications" Name="Zendia" Type="string" Value="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities" />
      </Component>
    </ComponentGroup>

    <Feature Id="ProductFeature" Title="Zendia Browser" Level="1">
      <ComponentGroupRef Id="ZendiaFiles" />
      <ComponentGroupRef Id="ZendiaShortcuts" />
      <ComponentGroupRef Id="ZendiaBrowserRegistration" />
    </Feature>
  </Package>
</Wix>
"""

    def package_windows(
        self,
        output_dir: Path,
        *,
        build_msi: bool = False,
        sign_cert: str | None = None,
        timestamp_url: str = "http://timestamp.digicert.com",
    ) -> dict[str, Path | None]:
        output_dir = output_dir.resolve()
        output_dir.mkdir(parents=True, exist_ok=True)

        stage_dir = output_dir / "Zendia"
        if stage_dir.exists():
            shutil.rmtree(stage_dir)
        stage_dir.mkdir(parents=True, exist_ok=True)

        lagom_share = stage_dir / "share" / "Lagom"
        lagom_share.mkdir(parents=True, exist_ok=True)
        (lagom_share / "package-format").write_text("WindowsInstall\n", encoding="utf-8")
        (lagom_share / "update-feed-url").write_text(f"{self.update_feed_url}\n", encoding="utf-8")

        zendia_bin = self.paths.zendia_bin_dir
        if zendia_bin and zendia_bin.is_dir():
            for name in (
                "zendia.exe",
                "zendia-agent-server.exe",
                "zendia-download-server.exe",
                "zendia-extension-server.exe",
                "zendia-input-server.exe",
                "zendia-plugin-host.exe",
                "zendia-sync-server.exe",
                "zendia-torrent-server.exe",
                "zendia-translate-server.exe",
            ):
                src = zendia_bin / name
                if src.is_file():
                    shutil.copy2(src, stage_dir / name)

        engine_dir = self.paths.engine_build_dir
        if engine_dir and engine_dir.is_dir():
            for bin_sub in ("bin", "libexec"):
                engine_bin = engine_dir / bin_sub
                if engine_bin.is_dir():
                    for item in engine_bin.iterdir():
                        if item.is_file() and (item.suffix.lower() in (".exe", ".dll")):
                            shutil.copy2(item, stage_dir / item.name)
            engine_share = engine_dir / "share" / "Lagom"
            if engine_share.is_dir():
                shutil.copytree(engine_share, lagom_share, dirs_exist_ok=True)
        (lagom_share / "zendia-version").write_text(f"{self.paths.version}\n", encoding="utf-8")

        wxs_text = self.render_wxs(stage_dir)
        # Validate XML well-formedness on every host OS.
        ET.fromstring(wxs_text)
        wxs_path = output_dir / "zendia-installer.wxs"
        wxs_path.write_text(wxs_text, encoding="utf-8")

        msi_name = f"Zendia-{self.paths.version}-windows-{self.paths.arch}.msi"
        msi_path: Path | None = None
        msi_sha: Path | None = None

        if build_msi:
            wix = shutil.which("wix")
            if not wix:
                raise RuntimeError("WiX Toolset v4 (`wix`) is required for --build-msi")
            wix_arch = "arm64" if self.paths.arch == "aarch64" else "x64"
            msi_path = output_dir / msi_name
            subprocess.run(
                [wix, "build", "-arch", wix_arch, "-o", str(msi_path), str(wxs_path)],
                cwd=output_dir,
                check=True,
            )
            if sign_cert and msi_path.is_file():
                signtool = shutil.which("signtool")
                if not signtool:
                    raise RuntimeError("`signtool` is required for --sign-cert")
                subprocess.run(
                    [
                        signtool,
                        "sign",
                        "/fd",
                        "SHA256",
                        "/tr",
                        timestamp_url,
                        "/td",
                        "SHA256",
                        "/f",
                        sign_cert,
                        str(msi_path),
                    ],
                    check=True,
                )
            if msi_path.is_file():
                msi_sha = _write_sha256(msi_path)

        return {
            "stage_dir": stage_dir,
            "wxs": wxs_path,
            "msi": msi_path,
            "sha256": msi_sha,
        }


def _write_sha256(path: Path) -> Path:
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            digest.update(chunk)
    sidecar = path.with_name(f"{path.name}.sha256")
    sidecar.write_text(f"{digest.hexdigest()}  {path.name}\n", encoding="utf-8")
    return sidecar
