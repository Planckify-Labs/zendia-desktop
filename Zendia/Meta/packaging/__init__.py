# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Cross-platform packaging pipeline for Zendia.

Linux packaging (`local`, `tarball`, `appimage`, `flatpak`) is implemented in `linux.py` behind a small platform
packager interface so macOS (`.app` / `.dmg`) and Windows (MSI / portable zip) can plug in alongside it.
"""

from .app_icon import ICON_SIZES, generate_app_icons, render_zendia_icon_svg
from .linux import LinuxPackager, PackagePaths, PlatformPackager

__all__ = [
    "ICON_SIZES",
    "LinuxPackager",
    "PackagePaths",
    "PlatformPackager",
    "generate_app_icons",
    "render_zendia_icon_svg",
]
