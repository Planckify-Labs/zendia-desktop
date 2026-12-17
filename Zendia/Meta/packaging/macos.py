# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""macOS packaging for Zendia: `.app` bundle, Info.plist, hardened-runtime entitlements,
optional codesign/notarization, `.tar.gz` update archive, and `.dmg` image."""

from __future__ import annotations

import hashlib
import plistlib
import shutil
import subprocess
import tarfile
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .brand import ICON_ICNS
from .linux import PackagePaths

DEFAULT_UPDATE_FEED_URL = "https://github.com/Planckify-Labs/zendia-desktop/releases/latest/download/update-feed.json"

BUNDLE_ID = "io.zendia.browser"
DISPLAY_NAME = "Zendia"


@dataclass
class MacOsPackager:
    paths: PackagePaths
    update_feed_url: str = DEFAULT_UPDATE_FEED_URL

    def build_info_plist(self) -> dict[str, Any]:
        return {
            "CFBundleDevelopmentRegion": "en",
            "CFBundleDisplayName": DISPLAY_NAME,
            "CFBundleExecutable": "zendia",
            "CFBundleIconFile": "zendia.icns",
            "CFBundleIdentifier": BUNDLE_ID,
            "CFBundleInfoDictionaryVersion": "6.0",
            "CFBundleName": DISPLAY_NAME,
            "CFBundlePackageType": "APPL",
            "CFBundleShortVersionString": self.paths.version,
            "CFBundleVersion": self.paths.version,
            "LSMinimumSystemVersion": "13.0",
            "NSHighResolutionCapable": True,
            "NSSupportsAutomaticGraphicsSwitching": True,
            "NSCameraUsageDescription": "Zendia requests camera access when a website asks to use your camera.",
            "NSMicrophoneUsageDescription": "Zendia requests microphone access when a website asks to use your microphone.",
            "NSLocationUsageDescription": "Zendia requests location access when a website asks for your location.",
            "CFBundleURLTypes": [
                {
                    "CFBundleURLName": "Web site URL",
                    "CFBundleURLSchemes": ["http", "https"],
                }
            ],
            "CFBundleDocumentTypes": [
                {
                    "CFBundleTypeName": "HTML Document",
                    "CFBundleTypeRole": "Viewer",
                    "CFBundleTypeExtensions": ["html", "htm", "shtml", "xhtml"],
                    "LSItemContentTypes": ["public.html"],
                }
            ],
        }

    def build_entitlements_plist(self) -> dict[str, Any]:
        """Hardened runtime entitlements required by JIT, Metal, camera/mic, and helper processes."""
        return {
            "com.apple.security.cs.allow-jit": True,
            "com.apple.security.cs.allow-unsigned-executable-memory": True,
            "com.apple.security.cs.disable-library-validation": True,
            "com.apple.security.device.audio-input": True,
            "com.apple.security.device.camera": True,
            "com.apple.security.personal-information.location": True,
            "com.apple.security.network.client": True,
            "com.apple.security.network.server": True,
        }

    def package_app(
        self,
        output_dir: Path,
        *,
        sign_identity: str | None = None,
        notarize_profile: str | None = None,
        create_dmg: bool = False,
        create_tarball: bool = True,
    ) -> dict[str, Path | None]:
        output_dir = output_dir.resolve()
        output_dir.mkdir(parents=True, exist_ok=True)

        bundle_dir = output_dir / "Zendia.app"
        if bundle_dir.exists():
            shutil.rmtree(bundle_dir)

        contents_dir = bundle_dir / "Contents"
        macos_dir = contents_dir / "MacOS"
        resources_dir = contents_dir / "Resources"
        frameworks_dir = contents_dir / "Frameworks"
        for d in (macos_dir, resources_dir, frameworks_dir):
            d.mkdir(parents=True, exist_ok=True)

        shutil.copy2(ICON_ICNS, resources_dir / "zendia.icns")

        # Write Info.plist & entitlements
        info_plist = contents_dir / "Info.plist"
        with open(info_plist, "wb") as f:
            plistlib.dump(self.build_info_plist(), f)

        entitlements_path = output_dir / "zendia-entitlements.plist"
        with open(entitlements_path, "wb") as f:
            plistlib.dump(self.build_entitlements_plist(), f)

        # Stage update feed URL & package format marker
        lagom_share = resources_dir / "share" / "Lagom"
        lagom_share.mkdir(parents=True, exist_ok=True)
        (lagom_share / "package-format").write_text("MacOsApp\n", encoding="utf-8")
        (lagom_share / "update-feed-url").write_text(f"{self.update_feed_url}\n", encoding="utf-8")

        # Copy available Zendia binaries (on non-macOS hosts this can still validate bundle layout)
        zendia_bin = self.paths.zendia_bin_dir
        if zendia_bin and zendia_bin.is_dir():
            for name in (
                "zendia",
                "zendia-agent-server",
                "zendia-download-server",
                "zendia-extension-server",
                "zendia-input-server",
                "zendia-plugin-host",
                "zendia-sync-server",
                "zendia-torrent-server",
                "zendia-download-cli",
            ):
                src = zendia_bin / name
                if src.is_file():
                    shutil.copy2(src, macos_dir / name)

        # Copy engine binaries, dylibs, and Lagom resources if present
        engine_dir = self.paths.engine_build_dir
        if engine_dir and engine_dir.is_dir():
            for bin_sub in ("bin", "libexec"):
                engine_bin = engine_dir / bin_sub
                if engine_bin.is_dir():
                    for item in engine_bin.iterdir():
                        if item.is_file() and (item.name.startswith("ladybird-") or item.name in ("WebContent", "RequestServer", "ImageDecoder", "WebWorker", "WebDriver")):
                            shutil.copy2(item, macos_dir / item.name)
            engine_lib = engine_dir / "lib"
            if engine_lib.is_dir():
                for item in engine_lib.glob("*.dylib"):
                    shutil.copy2(item, frameworks_dir / item.name)
            engine_share = engine_dir / "share" / "Lagom"
            if engine_share.is_dir():
                shutil.copytree(engine_share, lagom_share, dirs_exist_ok=True)
        (lagom_share / "zendia-version").write_text(f"{self.paths.version}\n", encoding="utf-8")

        if sign_identity:
            codesign = shutil.which("codesign")
            if not codesign:
                raise RuntimeError("`codesign` is required for --sign-identity (macOS only)")
            subprocess.run(
                [
                    codesign,
                    "--deep",
                    "--force",
                    "--options",
                    "runtime",
                    "--entitlements",
                    str(entitlements_path),
                    "--sign",
                    sign_identity,
                    str(bundle_dir),
                ],
                check=True,
            )

        tarball_path: Path | None = None
        tarball_sha: Path | None = None
        if create_tarball:
            tarball_path = output_dir / f"zendia-{self.paths.version}-macos-{self.paths.arch}.tar.gz"
            with tarfile.open(tarball_path, "w:gz") as tar:
                tar.add(bundle_dir, arcname="Zendia.app")
            tarball_sha = _write_sha256(tarball_path)

        dmg_path: Path | None = None
        if create_dmg:
            hdiutil = shutil.which("hdiutil")
            if not hdiutil:
                raise RuntimeError("`hdiutil` is required for --dmg (macOS only)")
            dmg_path = output_dir / f"Zendia-{self.paths.version}-macos-{self.paths.arch}.dmg"
            if dmg_path.exists():
                dmg_path.unlink()
            subprocess.run(
                [
                    hdiutil,
                    "create",
                    "-volname",
                    DISPLAY_NAME,
                    "-srcfolder",
                    str(bundle_dir),
                    "-ov",
                    "-format",
                    "UDZO",
                    str(dmg_path),
                ],
                check=True,
            )
            _write_sha256(dmg_path)
            if notarize_profile:
                xcrun = shutil.which("xcrun")
                if not xcrun:
                    raise RuntimeError("`xcrun` is required for --notarize-profile (macOS only)")
                subprocess.run(
                    [xcrun, "notarytool", "submit", str(dmg_path), "--keychain-profile", notarize_profile, "--wait"],
                    check=True,
                )
                subprocess.run([xcrun, "stapler", "staple", str(dmg_path)], check=True)

        return {
            "app": bundle_dir,
            "info_plist": info_plist,
            "entitlements": entitlements_path,
            "tarball": tarball_path,
            "sha256": tarball_sha,
            "dmg": dmg_path,
        }


def _write_sha256(path: Path) -> Path:
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            digest.update(chunk)
    sidecar = path.with_name(f"{path.name}.sha256")
    sidecar.write_text(f"{digest.hexdigest()}  {path.name}\n", encoding="utf-8")
    return sidecar
