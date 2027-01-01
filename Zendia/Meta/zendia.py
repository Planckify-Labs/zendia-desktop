#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Builds, runs, packages and checks Zendia.

Zendia runs upstream Ladybird's Hub and engine processes, so `build` and `run` build upstream first with
Meta/ladybird.py, then build the Zendia/ Cargo workspace. This wrapper exists so that no upstream build file has to
know about Zendia.
"""

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

SOURCE_ROOT = Path(__file__).resolve().parents[2]
ZENDIA_ROOT = SOURCE_ROOT / "Zendia"

if str(Path(__file__).resolve().parent) not in sys.path:
    sys.path.insert(0, str(Path(__file__).resolve().parent))

from packaging.linux import (  # noqa: E402
    LinuxPackager,
    PackagePaths,
    normalize_arch,
    read_zendia_version,
    resolve_engine_build_dir,
    resolve_zendia_bin_dir,
)
from packaging.macos import MacOsPackager  # noqa: E402
from packaging.portability import NotPortable  # noqa: E402
from packaging.windows import WindowsPackager  # noqa: E402


def run(command: list[str], cwd: Path) -> None:
    print("+", " ".join(command), flush=True)
    subprocess.run(command, cwd=cwd, check=True)


def check_closures() -> None:
    run([sys.executable, str(ZENDIA_ROOT / "Meta" / "check_closure_captures.py")], SOURCE_ROOT)


def build_upstream() -> None:
    check_closures()
    run([sys.executable, str(SOURCE_ROOT / "Meta" / "ladybird.py"), "build"], SOURCE_ROOT)


def check_engine(*arguments: str) -> None:
    run([sys.executable, str(ZENDIA_ROOT / "Tests" / "Engine" / "run.py"), *arguments], SOURCE_ROOT)


def check_browser(prefix: Path) -> None:
    """Checks what only the whole browser has, unlike the test runner of check_engine(): Zendia's own way to run
    extensions, and its color scheme. Not a part of `build`, which must stay quick: it is for merges, releases and
    whoever asks for it."""
    if shutil.which("kwin_wayland") is None:
        print("SKIPPED the checks in the whole browser: they need KWin (kwin_wayland) for a hidden desktop")
        return
    if not (prefix / "zendia").is_file():
        sys.exit(f"There is no {prefix / 'zendia'} to check. Build it with: Zendia/Meta/zendia.py build")
    for check in ("popups.py", "extension_delays.py", "color_scheme.py", "private_window.py", "big_site_data.py"):
        run([sys.executable, str(ZENDIA_ROOT / "Tests" / "Engine" / check), str(prefix)], SOURCE_ROOT)


def cargo_profile(args: argparse.Namespace) -> list[str]:
    return [] if args.debug else ["--release"]


def command_build(args: argparse.Namespace) -> None:
    if not args.skip_upstream:
        build_upstream()
    run(["cargo", "build", "--workspace", *cargo_profile(args)], ZENDIA_ROOT)
    # Last, so that both builds are there to look into when it fails.
    if not args.skip_upstream:
        check_engine()


def command_run(args: argparse.Namespace) -> None:
    if not args.skip_upstream:
        build_upstream()
    arguments = args.arguments[1:] if args.arguments[:1] == ["--"] else args.arguments
    run(["cargo", "run", "-p", "zendia", "--bin", "zendia", *cargo_profile(args), "--", *arguments], ZENDIA_ROOT)


def command_gallery(args: argparse.Namespace) -> None:
    arguments = args.arguments[1:] if args.arguments[:1] == ["--"] else args.arguments
    run(
        ["cargo", "run", "-p", "zendia", "--bin", "zendia-gallery", *cargo_profile(args), "--", *arguments],
        ZENDIA_ROOT,
    )


def command_check_engine(args: argparse.Namespace) -> None:
    check_closures()
    check_engine(*(["--full"] if args.full else []))
    check_browser(ZENDIA_ROOT / "target" / "release")


def command_check(args: argparse.Namespace) -> None:
    # The icons written from their drawings are up to date, and the code asks only for icons that exist.
    run([sys.executable, str(ZENDIA_ROOT / "Meta" / "icons" / "build.py"), "--check"], ZENDIA_ROOT)
    check_closures()
    run([sys.executable, str(ZENDIA_ROOT / "Meta" / "test_check_closure_captures.py")], SOURCE_ROOT)
    run(["cargo", "fmt", "--all", "--check"], ZENDIA_ROOT)
    run(["cargo", "clippy", "--workspace", "--all-targets"], ZENDIA_ROOT)
    run(["cargo", "test", "--workspace"], ZENDIA_ROOT)
    run([str(ZENDIA_ROOT / "Meta" / "fork-surface.sh")], SOURCE_ROOT)


def _make_linux_packager(args: argparse.Namespace, *, need_binaries: bool = True) -> LinuxPackager:
    version = args.version or read_zendia_version(ZENDIA_ROOT)
    arch = getattr(args, "arch", None) or normalize_arch()
    if need_binaries:
        engine_dir = resolve_engine_build_dir(
            SOURCE_ROOT, Path(args.engine_build_dir) if args.engine_build_dir else None
        )
        bin_dir = resolve_zendia_bin_dir(ZENDIA_ROOT, Path(args.zendia_bin_dir) if args.zendia_bin_dir else None)
    else:
        engine_dir = SOURCE_ROOT / "Build" / "release"
        bin_dir = ZENDIA_ROOT / "target" / "release"
    paths = PackagePaths(
        source_root=SOURCE_ROOT,
        zendia_root=ZENDIA_ROOT,
        engine_build_dir=engine_dir,
        zendia_bin_dir=bin_dir,
        version=version,
        arch=arch,
    )
    return LinuxPackager(paths, link_engine=getattr(args, "link_engine", False))


def command_package_local(args: argparse.Namespace) -> None:
    packager = _make_linux_packager(args, need_binaries=True)
    home = Path.home()
    prefix = Path(args.prefix) if args.prefix else home / ".local" / "opt" / "zendia"
    bin_dir = Path(args.bin_dir) if args.bin_dir else home / ".local" / "bin"
    xdg_data = Path(args.xdg_data_home) if args.xdg_data_home else Path(
        os.environ.get("XDG_DATA_HOME") or (home / ".local" / "share")
    )
    xdg_config = Path(args.xdg_config_home) if args.xdg_config_home else Path(
        os.environ.get("XDG_CONFIG_HOME") or (home / ".config")
    )
    result = packager.package_local(
        prefix=prefix,
        bin_dir=bin_dir,
        xdg_data_home=xdg_data,
        xdg_config_home=xdg_config,
        register_default=args.register_default,
    )
    print(f"Installed Zendia {packager.paths.version} to {result['prefix']}")
    print(f"  launcher: {result['launcher']}")
    print(f"  desktop:  {result['desktop']}")
    print(f"  metainfo: {result['metainfo']}")
    print(f"  icons:    {result['icons']}")


def command_package_tarball(args: argparse.Namespace) -> None:
    packager = _make_linux_packager(args, need_binaries=True)
    archive, sidecar = packager.package_tarball(output_dir=Path(args.output))
    print(f"Built tarball: {archive}")
    print(f"SHA-256 file:  {sidecar}")


def command_package_appimage(args: argparse.Namespace) -> None:
    packager = _make_linux_packager(args, need_binaries=True)
    result = packager.package_appimage(output_dir=Path(args.output), pack=not args.no_pack)
    print(f"Built AppDir:  {result['appdir']}")
    print(f"  AppRun:      {result['apprun']}")
    print(f"  desktop:     {result['desktop']}")
    print(f"  metainfo:    {result['metainfo']}")
    if result["appimage"] is not None:
        print(f"Built AppImage: {result['appimage']}")
        print(f"SHA-256 file:   {result['sha256']}")
    elif not args.no_pack:
        print("Note: `appimagetool` is not installed; validated Zendia.AppDir is ready for packing.")


def command_package_flatpak(args: argparse.Namespace) -> None:
    packager = _make_linux_packager(args, need_binaries=False)
    result = packager.package_flatpak(
        output_dir=Path(args.output),
        tarball_url=args.tarball_url,
        tarball_sha256=args.tarball_sha256,
        build=args.build,
    )
    print(f"Generated Flatpak bundle directory: {result['dir']}")
    print(f"  manifest: {result['manifest']}")
    print(f"  desktop:  {result['desktop']}")
    print(f"  metainfo: {result['metainfo']}")
    print(f"  policies: {result['policies']}")


def command_package_macos(args: argparse.Namespace) -> None:
    version = args.version or read_zendia_version(ZENDIA_ROOT)
    arch = args.arch or normalize_arch()
    paths = PackagePaths(
        source_root=SOURCE_ROOT,
        zendia_root=ZENDIA_ROOT,
        engine_build_dir=Path(args.engine_build_dir) if args.engine_build_dir else SOURCE_ROOT / "Build" / "release",
        zendia_bin_dir=Path(args.zendia_bin_dir) if args.zendia_bin_dir else ZENDIA_ROOT / "target" / "release",
        version=version,
        arch=arch,
    )
    packager = MacOsPackager(paths=paths)
    result = packager.package_app(
        output_dir=Path(args.output),
        sign_identity=args.sign_identity,
        notarize_profile=args.notarize_profile,
        create_dmg=args.dmg,
        create_tarball=not args.no_tarball,
    )
    print(f"Built macOS bundle: {result['app']}")
    print(f"  Info.plist:   {result['info_plist']}")
    print(f"  entitlements: {result['entitlements']}")
    if result["tarball"] is not None:
        print(f"  tarball:      {result['tarball']}")
    if result["dmg"] is not None:
        print(f"  dmg:          {result['dmg']}")


def command_package_windows(args: argparse.Namespace) -> None:
    version = args.version or read_zendia_version(ZENDIA_ROOT)
    arch = args.arch or normalize_arch()
    # Everything that only reads a program let two setups through on which every page crashed.
    must_open_pages = args.build_setup and arch == "x86_64" and not args.untested
    wine = args.test_wine or os.environ.get("ZENDIA_TEST_WINE")
    if must_open_pages and not (wine and Path(wine).is_file()):
        sys.exit(
            "A setup is only for others once pages opened in it: name a Wine that can show windows with --test-wine or "
            "ZENDIA_TEST_WINE (see Tests/README.md), or pass --untested to build one that nobody else gets."
        )
    paths = PackagePaths(
        source_root=SOURCE_ROOT,
        zendia_root=ZENDIA_ROOT,
        engine_build_dir=Path(args.engine_build_dir) if args.engine_build_dir else SOURCE_ROOT / "Build" / "release",
        zendia_bin_dir=Path(args.zendia_bin_dir) if args.zendia_bin_dir else ZENDIA_ROOT / "target" / "release",
        version=version,
        arch=arch,
    )
    packager = WindowsPackager(paths=paths)
    result = packager.package_windows(
        output_dir=Path(args.output),
        build_setup=args.build_setup,
        sign_cert=args.sign_cert,
    )
    print(f"Built Windows stage: {result['stage_dir']}")
    print(f"  WiX manifest: {result['wxs']}")
    if result["setup"] is not None:
        print(f"  setup:        {result['setup']}")
        print(f"  SHA-256:      {result['sha256']}")
        if must_open_pages:
            print("Opening pages in it:", flush=True)
            test = [sys.executable, str(ZENDIA_ROOT / "Tests/Windows/run.py"), "--app", str(result["stage_dir"]), "--wine", wine]
            if subprocess.run(test).returncode:
                # So that nobody takes it for a good one.
                broken = result["setup"].with_name(f"BROKEN-{result['setup'].name}")
                result["setup"].replace(broken)
                result["sha256"].unlink()
                sys.exit(f"Pages don't work in this setup, which is now {broken}")
        else:
            print("  NOT TESTED:   no page was opened in this setup")
    else:
        print("Note: pass --build-setup to build the setup people download.")


# Zendia's release server: GitHub Releases of the desktop repository. Each release carries its packages and the
# update-feed.json that describes them; "latest/download" always serves the newest release's feed.
RELEASES_REPOSITORY = "https://github.com/Planckify-Labs/zendia-desktop"


def _sha256_of(path: Path) -> str:
    import hashlib

    digest = hashlib.sha256()
    with open(path, "rb") as file:
        for chunk in iter(lambda: file.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def command_release_feed(args: argparse.Namespace) -> None:
    """Writes update-feed.json for the packages of a release, as the updater reads it (`UpdateFeed`)."""
    import datetime
    import json

    version = args.version or read_zendia_version(ZENDIA_ROOT)
    packages_dir = Path(args.dir)
    base_url = (args.base_url or f"{RELEASES_REPOSITORY}/releases/download/v{version}").rstrip("/")
    candidates = {
        "linux-x86_64-appimage": packages_dir / f"Zendia-{version}-x86_64.AppImage",
        "linux-x86_64-local": packages_dir / f"zendia-{version}-linux-x86_64.tar.gz",
        "linux-aarch64-appimage": packages_dir / f"Zendia-{version}-aarch64.AppImage",
        "linux-aarch64-local": packages_dir / f"zendia-{version}-linux-aarch64.tar.gz",
        "macos-aarch64": packages_dir / f"zendia-{version}-macos-aarch64.tar.gz",
        "macos-x86_64": packages_dir / f"zendia-{version}-macos-x86_64.tar.gz",
        # NB: Not `windows-x86_64`, which Zendia 0.1 reads, nor `windows-x86_64-setup`, which 0.2.0 to 0.2.3 read and
        #     then fail to start. Without them, those show the download page.
        "windows-x86_64-installer": packages_dir / f"Zendia-{version}-windows-x86_64-setup.exe",
        "windows-aarch64-installer": packages_dir / f"Zendia-{version}-windows-aarch64-setup.exe",
    }
    packages = {}
    for key, path in candidates.items():
        if path.is_file():
            packages[key] = {"url": f"{base_url}/{path.name}", "sha256": _sha256_of(path), "size": path.stat().st_size}
    if not packages:
        raise SystemExit(f"no packages of version {version} in {packages_dir}")
    feed = {
        "version": version,
        "published": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "release_notes_url": args.notes_url or f"{RELEASES_REPOSITORY}/releases/tag/v{version}",
        "manual_download_url": f"{RELEASES_REPOSITORY}/releases/latest",
        "supported": True,
        "packages": packages,
    }
    output = Path(args.output) if args.output else packages_dir / "update-feed.json"
    output.write_text(json.dumps(feed, indent=2) + "\n")
    print(f"Wrote {output} ({', '.join(sorted(packages))})")


def _add_common_package_args(p: argparse.ArgumentParser) -> None:
    p.add_argument("--version", help="Override package version string (defaults to Cargo.toml version)")
    p.add_argument("--engine-build-dir", help="Path to read-only Ladybird Build/release directory")
    p.add_argument("--zendia-bin-dir", help="Path to directory containing built Zendia release binaries")
    p.add_argument(
        "--link-engine",
        action="store_true",
        help="Hardlink engine binaries/libraries/resources instead of copying (fast, zero extra disk)",
    )


def main() -> int:
    parser = argparse.ArgumentParser(description="Builds, runs, packages and checks Zendia")
    commands = parser.add_subparsers(dest="command", required=True)

    build = commands.add_parser("build", help="Build upstream Ladybird, then the Zendia workspace")
    build.add_argument("--skip-upstream", action="store_true", help="Build only the Zendia workspace")
    build.add_argument("--debug", action="store_true", help="Build Zendia's crates without optimizations")
    build.set_defaults(handler=command_build)

    run_parser = commands.add_parser("run", help="Build, then start Zendia. Arguments after -- go to the browser")
    run_parser.add_argument("--skip-upstream", action="store_true", help="Do not build upstream Ladybird first")
    run_parser.add_argument("--debug", action="store_true", help="Build Zendia's crates without optimizations")
    run_parser.add_argument("arguments", nargs=argparse.REMAINDER, help="Arguments for the browser, such as URLs")
    run_parser.set_defaults(handler=command_run)

    gallery = commands.add_parser(
        "gallery",
        help="Run the standalone UI component gallery (zendia-gallery) without building upstream Ladybird",
    )
    gallery.add_argument("--debug", action="store_true", help="Build Zendia's crates without optimizations")
    gallery.add_argument("arguments", nargs=argparse.REMAINDER, help="Arguments for zendia-gallery")
    gallery.set_defaults(handler=command_gallery)

    check = commands.add_parser("check", help="Format check, clippy, tests and the fork check")
    check.set_defaults(handler=command_check)

    engine = commands.add_parser(
        "check-engine", help="Check that pages survive an extension that reads their style sheets (Tests/Engine)"
    )
    engine.add_argument("--full", action="store_true", help="Every crash page. Run it after merging upstream")
    engine.set_defaults(handler=command_check_engine)

    pkg = commands.add_parser("package", help="Package Zendia for distribution (Linux local, tarball, AppImage, Flatpak)")
    pkg_sub = pkg.add_subparsers(dest="package_target", required=True)

    pkg_local = pkg_sub.add_parser("local", help="Install Zendia locally with desktop entry and hicolor icons")
    _add_common_package_args(pkg_local)
    pkg_local.add_argument("--prefix", help="Installation prefix (default: ~/.local/opt/zendia)")
    pkg_local.add_argument("--bin-dir", help="Directory for `zendia` launcher symlink (default: ~/.local/bin)")
    pkg_local.add_argument("--xdg-data-home", help="Target XDG_DATA_HOME for desktop entry, metainfo, and icons")
    pkg_local.add_argument("--xdg-config-home", help="Target XDG_CONFIG_HOME for optional mimeapps.list update")
    pkg_local.add_argument(
        "--register-default",
        action="store_true",
        help="Register zendia.desktop as the default http/https/html handler in XDG_CONFIG_HOME/mimeapps.list",
    )
    pkg_local.set_defaults(handler=command_package_local)

    pkg_tar = pkg_sub.add_parser("tarball", help="Build a relocatable Linux .tar.gz release archive + .sha256")
    _add_common_package_args(pkg_tar)
    pkg_tar.add_argument("--output", required=True, help="Output directory for tarball and .sha256")
    pkg_tar.add_argument("--arch", help="Target architecture (e.g. x86_64, aarch64)")
    pkg_tar.set_defaults(handler=command_package_tarball)

    pkg_appimage = pkg_sub.add_parser("appimage", help="Build a validated Zendia.AppDir (and .AppImage if appimagetool is installed)")
    _add_common_package_args(pkg_appimage)
    pkg_appimage.add_argument("--output", required=True, help="Output directory for Zendia.AppDir / .AppImage")
    pkg_appimage.add_argument("--no-pack", action="store_true", help="Build and validate Zendia.AppDir without invoking appimagetool")
    pkg_appimage.add_argument("--arch", help="Target architecture (e.g. x86_64, aarch64)")
    pkg_appimage.set_defaults(handler=command_package_appimage)

    pkg_flatpak = pkg_sub.add_parser("flatpak", help="Generate and validate a Flatpak manifest, desktop entry, metainfo, and icons")
    _add_common_package_args(pkg_flatpak)
    pkg_flatpak.add_argument("--output", required=True, help="Output directory for the flatpak/ bundle")
    pkg_flatpak.add_argument("--tarball-url", help="Release tarball URL embedded in the Flatpak manifest")
    pkg_flatpak.add_argument("--tarball-sha256", help="SHA-256 of the release tarball embedded in the Flatpak manifest")
    pkg_flatpak.add_argument("--build", action="store_true", help="Also run flatpak-builder (requires flatpak-builder on PATH)")
    pkg_flatpak.set_defaults(handler=command_package_flatpak)

    pkg_macos = pkg_sub.add_parser("macos", help="Build a macOS Zendia.app bundle, Info.plist, entitlements, and .tar.gz / .dmg")
    _add_common_package_args(pkg_macos)
    pkg_macos.add_argument("--output", required=True, help="Output directory for Zendia.app and archives")
    pkg_macos.add_argument("--arch", help="Target architecture (e.g. aarch64, x86_64)")
    pkg_macos.add_argument("--sign-identity", help="macOS codesign Developer ID Application identity")
    pkg_macos.add_argument("--notarize-profile", help="xcrun notarytool keychain profile name")
    pkg_macos.add_argument("--dmg", action="store_true", help="Also build a .dmg disk image via hdiutil (macOS only)")
    pkg_macos.add_argument("--no-tarball", action="store_true", help="Skip building the .tar.gz update archive")
    pkg_macos.set_defaults(handler=command_package_macos)

    pkg_windows = pkg_sub.add_parser("windows", help="Build the setup people download for Windows (with optional Authenticode signing)")
    _add_common_package_args(pkg_windows)
    pkg_windows.add_argument("--output", required=True, help="Output directory for the setup and its parts")
    pkg_windows.add_argument("--arch", help="Target architecture (e.g. x86_64, aarch64)")
    pkg_windows.add_argument(
        "--build-setup",
        action="store_true",
        help="Build the one file people download, with WiX Toolset v4 or `wixl` (see Documentation/WindowsSetup.md)",
    )
    pkg_windows.add_argument("--sign-cert", help="Authenticode certificate (.pfx) for signtool signing")
    pkg_windows.add_argument("--test-wine", metavar="WINE", help="Wine to open pages in the setup for x86_64 with (default: $ZENDIA_TEST_WINE)")
    pkg_windows.add_argument("--untested", action="store_true", help="Build the setup for x86_64 without opening pages in it")
    pkg_windows.set_defaults(handler=command_package_windows)

    feed = commands.add_parser("release-feed", help="Write update-feed.json for a release's packages (the updater's feed)")
    feed.add_argument("--dir", required=True, help="Directory holding the release's .AppImage and .tar.gz")
    feed.add_argument("--version", help="Release version (defaults to Cargo.toml version)")
    feed.add_argument("--base-url", help=f"Where the packages are downloaded from (default: {RELEASES_REPOSITORY} releases)")
    feed.add_argument("--notes-url", help="Release notes page")
    feed.add_argument("--output", help="Output file (default: <dir>/update-feed.json)")
    feed.set_defaults(handler=command_release_feed)

    args = parser.parse_args()
    try:
        args.handler(args)
    except subprocess.CalledProcessError as error:
        return error.returncode
    except NotPortable as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
