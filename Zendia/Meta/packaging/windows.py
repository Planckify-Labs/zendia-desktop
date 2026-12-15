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

from .app_icon import generate_windows_ico
from .linux import LEGACY_HELPER_NAMES, PackagePaths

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
    "zendia-plugin-host.exe",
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


@dataclass
class WindowsPackager:
    paths: PackagePaths
    update_feed_url: str = DEFAULT_UPDATE_FEED_URL

    def render_wxs(self, stage_dir: Path, *, icon_path: Path | None = None) -> str:
        """Generates a WiX Toolset v4 `.wxs` source file for building `Zendia-<version>-windows-<arch>.msi`."""
        msi_version = _msi_version(self.paths.version)
        wix_arch = "arm64" if self.paths.arch == "aarch64" else "x64"
        stage_str = str(stage_dir)
        reg_guid = str(uuid.uuid5(uuid.NAMESPACE_DNS, f"zendia.windows.registry.{self.paths.arch}")).upper()
        shortcut_guid = str(uuid.uuid5(uuid.NAMESPACE_DNS, f"zendia.windows.shortcuts.{self.paths.arch}")).upper()

        icon_block = ""
        shortcut_icon_attr = ""
        if icon_path is not None:
            icon_block = (
                f'    <Icon Id="ZendiaIcon.ico" SourceFile="{icon_path}" />\n'
                '    <Property Id="ARPPRODUCTICON" Value="ZendiaIcon.ico" />\n'
            )
            shortcut_icon_attr = '\n                  Icon="ZendiaIcon.ico"'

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
{icon_block}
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
                  Target="[INSTALLFOLDER]bin\\zendia.exe"
                  WorkingDirectory="INSTALLFOLDER"{shortcut_icon_attr} />
        <Shortcut Id="DesktopShortcut"
                  Directory="DesktopFolder"
                  Name="Zendia"
                  Description="Zendia Web Browser"
                  Target="[INSTALLFOLDER]bin\\zendia.exe"
                  WorkingDirectory="INSTALLFOLDER"{shortcut_icon_attr} />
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

    def render_wixl_wxs(self, *, icon_path: Path | None = None, license_rtf: Path | None = None) -> str:
        """Generates a WiX v3 `.wxs` manifest with a step-by-step setup wizard compatible with Linux `wixl --ext ui`."""
        msi_version = _msi_version(self.paths.version)
        wix_arch = "arm64" if self.paths.arch == "aarch64" else "x64"
        reg_guid = str(uuid.uuid5(uuid.NAMESPACE_DNS, f"zendia.windows.registry.{self.paths.arch}")).upper()
        shortcut_guid = str(uuid.uuid5(uuid.NAMESPACE_DNS, f"zendia.windows.shortcuts.{self.paths.arch}")).upper()

        icon_block = ""
        shortcut_icon_attr = ""
        if icon_path is not None:
            icon_block = (
                f'    <Icon Id="ZendiaIcon.ico" SourceFile="{icon_path}" />\n'
                '    <Property Id="ARPPRODUCTICON" Value="ZendiaIcon.ico" />\n'
            )
            shortcut_icon_attr = '\n                    Icon="ZendiaIcon.ico"'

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
    <MajorUpgrade DowngradeErrorMessage="A newer version of Zendia is already installed." />
    <Media Id="1" Cabinet="zendia.cab" EmbedCab="yes" />
{icon_block}
    <Property Id="WIXUI_INSTALLDIR" Value="INSTALLFOLDER" />
    <Property Id="ARPNOMODIFY" Value="1" />
    <Property Id="WIXUI_EXITDIALOGOPTIONALTEXT" Value="Zendia has been installed. You can launch it from the Start Menu or Desktop shortcut." />

    <Directory Id="TARGETDIR" Name="SourceDir">
      <Directory Id="LocalAppDataFolder">
        <Directory Id="INSTALLFOLDER" Name="Zendia" />
      </Directory>
      <Directory Id="ProgramMenuFolder">
        <Directory Id="ApplicationProgramsFolder" Name="Zendia">
          <Component Id="ApplicationShortcuts" Guid="{shortcut_guid}" Win64="yes">
            <Shortcut Id="StartMenuShortcut"
                      Name="Zendia"
                      Description="Zendia Web Browser"
                      Target="[INSTALLFOLDER]bin\\zendia.exe"
                      WorkingDirectory="INSTALLFOLDER"{shortcut_icon_attr} />
            <Shortcut Id="DesktopShortcut"
                      Directory="DesktopFolder"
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
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities" Name="ApplicationDescription" Type="string" Value="Zendia Web Browser" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\URLAssociations" Name="http" Type="string" Value="ZendiaURL" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\URLAssociations" Name="https" Type="string" Value="ZendiaURL" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\FileAssociations" Name=".html" Type="string" Value="ZendiaHTML" />
        <RegistryValue Root="HKCU" Key="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\FileAssociations" Name=".htm" Type="string" Value="ZendiaHTML" />
        <RegistryValue Root="HKCU" Key="Software\\RegisteredApplications" Name="Zendia" Type="string" Value="Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities" />
      </Component>
    </DirectoryRef>

    <Feature Id="ProductFeature" Title="Zendia Browser" Level="1">
      <ComponentGroupRef Id="ZendiaFiles" />
      <ComponentRef Id="ApplicationShortcuts" />
      <ComponentRef Id="BrowserCapabilities" />
    </Feature>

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
        build_msi: bool = False,
        sign_cert: str | None = None,
        timestamp_url: str = "http://timestamp.digicert.com",
    ) -> dict[str, Path | None]:
        output_dir = output_dir.resolve()
        output_dir.mkdir(parents=True, exist_ok=True)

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

        icon_path = generate_windows_ico(self.paths.mascot_data_path, output_dir / "zendia.ico")
        wxs_text = self.render_wxs(stage_dir, icon_path=icon_path)
        # Validate XML well-formedness on every host OS.
        ET.fromstring(wxs_text)
        wxs_path = output_dir / "zendia-installer.wxs"
        wxs_path.write_text(wxs_text, encoding="utf-8")

        msi_name = f"Zendia-{self.paths.version}-windows-{self.paths.arch}.msi"
        msi_path: Path | None = None
        msi_sha: Path | None = None

        if build_msi:
            if not (bin_dir / "zendia.exe").is_file():
                raise FileNotFoundError(f"Expected `zendia.exe` in {zendia_bin} before building .msi")
            if not (bin_dir / "ladybird-hub.exe").is_file() and not (bin_dir / "Hub.exe").is_file():
                raise FileNotFoundError(f"Expected `ladybird-hub.exe` in {engine_dir} before building .msi")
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
                wixl_wxs = output_dir / "zendia-installer-wixl.wxs"
                wixl_text = self.render_wixl_wxs(icon_path=icon_path, license_rtf=license_rtf)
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
                files_wxs.write_text(heat_proc.stdout, encoding="utf-8")
                subprocess.run(
                    [
                        wixl,
                        "--ext",
                        "ui",
                        "-a",
                        wix_arch,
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
            else:
                raise RuntimeError("Need either WiX Toolset v4 (`wix`) or Linux `msitools` (`wixl` + `wixl-heat`) for --build-msi")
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
            "icon": icon_path,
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
