# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Linux packaging implementation for Zendia (local install, release tarball, AppImage / AppDir, Flatpak manifest).

Reads upstream Ladybird build outputs (`Build/release`) strictly read-only, bundles only the runtime shared libraries
required by Zendia and Ladybird's helper processes, installs Freedesktop `.desktop` + AppStream metainfo + hicolor
icons from Zendia's logo, and validates every generated descriptor with `desktop-file-validate` and
`appstreamcli` when installed.
"""

from __future__ import annotations

import abc
import hashlib
import json
import os
import platform
import re
import shutil
import stat
import struct
import subprocess
import tarfile
import tempfile
from dataclasses import dataclass
from datetime import date
from pathlib import Path
from typing import Iterable

from .app_icon import ICON_SIZES, generate_app_icons
from .portability import NotPortable, check_linux_package

APP_ID = "com.planckify.zendia"
DESKTOP_ID = "zendia.desktop"

# Core libc / graphics / display libraries provided by every Linux base system (standard AppImage excludelist subset)
# that must NOT be bundled from the host even if present in a search path.
SYSTEM_LIB_PREFIXES: tuple[str, ...] = (
    "linux-vdso.so",
    "ld-linux",
    "libc.so",
    "libm.so",
    "libdl.so",
    "librt.so",
    "libpthread.so",
    "libresolv.so",
    "libutil.so",
    "libnsl.so",
    "libanl.so",
    "libstdc++.so",
    "libgcc_s.so",
    "libGL.so",
    "libGLX.so",
    "libGLdispatch.so",
    "libEGL.so",
    "libOpenGL.so",
    "libvulkan.so",
    "libdrm.so",
    "libX11.so",
    "libX11-xcb.so",
    "libxcb.so",
    "libwayland-client.so",
    "libwayland-egl.so",
    "libwayland-cursor.so",
    "libasound.so",
    "libpulse.so",
    "libdbus-1.so",
)

# Shared libraries loaded at runtime via `dlopen(..., RTLD_LOCAL)` rather than ELF `DT_NEEDED`, so `ldd` alone
# cannot discover them. Mirrors `BundledFFmpeg::AVCODEC` / `BundledFFmpeg::LIBSWRESAMPLE` in `UI/cmake/InstallRules.cmake`.
RUNTIME_DLOPEN_LIB_PREFIXES: tuple[str, ...] = (
    "libavcodec-ladybird.so",
    "libswresample-ladybird.so",
)

# Libraries of the system that not every Linux has, so they are bundled. `libmimalloc-secure.so` needs this one.
BUNDLED_SYSTEM_LIB_PREFIXES: tuple[str, ...] = ("libatomic.so",)

ZENDIA_BINARIES: tuple[str, ...] = (
    "zendia",
    "zendia-extension-server",
    "zendia-agent-server",
    "zendia-download-server",
    "zendia-torrent-server",
    "zendia-sync-server",
    "zendia-input-server",
    "zendia-download-cli",
)

# Pre-December-2026 Ladybird helper names superseded by `ladybird-*`. Skipped when `ladybird-hub` is present
# so stale helper binaries left in an incremental `Build/release/libexec` do not bloat packages.
LEGACY_HELPER_NAMES: frozenset[str] = frozenset(
    {
        "AudioServer",
        "CameraServer",
        "CdmServer",
        "Compositor",
        "Hub",
        "ImageDecoder",
        "MediaServer",
        "RequestServer",
        "SystemProbe",
        "VideoDecoderServer",
        "WebContent",
        "WebRTCClient",
    }
)

DEFAULT_MIME_TYPES: tuple[str, ...] = (
    "text/html",
    "text/xml",
    "application/xhtml+xml",
    "x-scheme-handler/http",
    "x-scheme-handler/https",
    "application/pdf",
    "application/json",
)


@dataclass(frozen=True)
class PackagePaths:
    source_root: Path
    zendia_root: Path
    engine_build_dir: Path
    zendia_bin_dir: Path
    version: str
    arch: str


class PlatformPackager(abc.ABC):
    """Cross-platform packager contract shared across Linux (implemented), macOS, and Windows."""

    def __init__(self, paths: PackagePaths, *, link_engine: bool = False) -> None:
        self.paths = paths
        self.link_engine = link_engine

    @abc.abstractmethod
    def package_local(
        self,
        *,
        prefix: Path,
        bin_dir: Path,
        xdg_data_home: Path,
        xdg_config_home: Path,
        register_default: bool = False,
    ) -> dict[str, Path]:
        ...

    @abc.abstractmethod
    def package_tarball(self, *, output_dir: Path) -> tuple[Path, Path]:
        ...


def read_zendia_version(zendia_root: Path) -> str:
    for cargo_toml in (
        zendia_root / "UI" / "Freya" / "Cargo.toml",
        zendia_root / "Cargo.toml",
    ):
        if cargo_toml.is_file():
            text = cargo_toml.read_text(encoding="utf-8")
            m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.MULTILINE)
            if m:
                return m.group(1)
    raise RuntimeError(f"No version in {zendia_root / 'Cargo.toml'}")


def normalize_arch() -> str:
    machine = platform.machine().lower()
    if machine in ("x86_64", "amd64"):
        return "x86_64"
    if machine in ("aarch64", "arm64"):
        return "aarch64"
    return machine


def resolve_engine_build_dir(source_root: Path, explicit: Path | None) -> Path:
    """Finds Ladybird's read-only `Build/release` directory across main checkouts and git worktrees."""
    candidates: list[Path] = []
    if explicit is not None:
        candidates.append(explicit.expanduser().resolve())
    env_hub = os.environ.get("LADYBIRD_HUB")
    if env_hub:
        hub_path = Path(env_hub).expanduser().resolve()
        if hub_path.parent.name == "libexec":
            candidates.append(hub_path.parent.parent)
    candidates.append(source_root / "Build" / "release")
    # Git worktree sibling fallback (e.g. `../ladybird/Build/release`).
    candidates.append(source_root.parent / "ladybird" / "Build" / "release")
    for candidate in candidates:
        has_hub = (candidate / "libexec" / "ladybird-hub").is_file() or (candidate / "libexec" / "Hub").is_file()
        if has_hub and (candidate / "share" / "Lagom").is_dir():
            return candidate
    searched = ", ".join(str(c) for c in candidates)
    raise FileNotFoundError(f"Could not find Ladybird Build/release (checked: {searched})")


def resolve_zendia_bin_dir(zendia_root: Path, explicit: Path | None) -> Path:
    candidates: list[Path] = []
    if explicit is not None:
        candidates.append(explicit.expanduser().resolve())
    cargo_target = os.environ.get("CARGO_TARGET_DIR")
    if cargo_target:
        candidates.append(Path(cargo_target).expanduser().resolve() / "release")
    candidates.append(zendia_root / "target" / "release")
    candidates.append(zendia_root.parent / ".rpqa" / "bin")
    candidates.append(zendia_root.parent.parent / "ladybird" / "Zendia" / "target" / "release")
    for candidate in candidates:
        if (candidate / "zendia").is_file():
            return candidate
    searched = ", ".join(str(c) for c in candidates)
    raise FileNotFoundError(f"Could not find built `zendia` binary (checked: {searched})")


def _copy_or_link(src: Path, dst: Path, *, link: bool) -> None:
    dst.parent.mkdir(parents=True, exist_ok=True)
    if dst.exists() or dst.is_symlink():
        dst.unlink()
    if src.is_symlink():
        os.symlink(os.readlink(src), dst)
        return
    if link:
        try:
            os.link(src, dst)
            return
        except OSError:
            pass
    shutil.copy2(src, dst)


def _copy_tree(src: Path, dst: Path, *, link: bool) -> None:
    dst.mkdir(parents=True, exist_ok=True)
    for root, dirs, files in os.walk(src, followlinks=False):
        rel = Path(root).relative_to(src)
        target_root = dst / rel
        target_root.mkdir(parents=True, exist_ok=True)
        for d in dirs:
            src_d = Path(root) / d
            if src_d.is_symlink():
                _copy_or_link(src_d, target_root / d, link=False)
        for f in files:
            _copy_or_link(Path(root) / f, target_root / f, link=link)


def _is_executable_file(path: Path) -> bool:
    try:
        st = path.stat()
    except OSError:
        return False
    return stat.S_ISREG(st.st_mode) and bool(st.st_mode & 0o111)


def _sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def _write_sha256_sidecar(artifact: Path) -> Path:
    digest = _sha256_file(artifact)
    sidecar = Path(f"{artifact}.sha256")
    sidecar.write_text(f"{digest}  {artifact.name}\n", encoding="utf-8")
    return sidecar


def _is_system_lib(name: str) -> bool:
    return any(name.startswith(prefix) for prefix in SYSTEM_LIB_PREFIXES)


_ELF_MAGIC = b"\x7fELF"
_PT_LOAD = 1
_PT_DYNAMIC = 2
_DT_NULL = 0
_DT_STRTAB = 5
_DT_STRSZ = 10
_DT_RPATH = 15
_DT_RUNPATH = 29


def _find_elf_runpath_entries(f) -> list[tuple[int, int, bytes]]:
    """Returns `(file_offset, d_tag, raw_value_bytes)` for each DT_RPATH / DT_RUNPATH in an ELF file."""
    f.seek(0)
    ident = f.read(16)
    if len(ident) < 16 or ident[:4] != _ELF_MAGIC:
        return []

    ei_class = ident[4]
    ei_data = ident[5]
    if ei_class not in (1, 2) or ei_data not in (1, 2):
        return []
    endian = "<" if ei_data == 1 else ">"

    if ei_class == 2:
        f.seek(32)
        (e_phoff,) = struct.unpack(endian + "Q", f.read(8))
        f.seek(54)
        e_phentsize, e_phnum = struct.unpack(endian + "HH", f.read(4))
        ph_fmt = endian + "IIQQQQQQ"
        dyn_fmt = endian + "qQ"
        dyn_sz = 16
    else:
        f.seek(28)
        (e_phoff,) = struct.unpack(endian + "I", f.read(4))
        f.seek(42)
        e_phentsize, e_phnum = struct.unpack(endian + "HH", f.read(4))
        ph_fmt = endian + "IIIIIIII"
        dyn_fmt = endian + "iI"
        dyn_sz = 8

    if e_phoff == 0 or e_phnum == 0 or e_phentsize < struct.calcsize(ph_fmt):
        return []

    loads: list[tuple[int, int, int]] = []
    dyn_off: int | None = None
    dyn_filesz = 0
    f.seek(e_phoff)
    ph_bytes = f.read(e_phentsize * e_phnum)
    if len(ph_bytes) < e_phentsize * e_phnum:
        return []

    for i in range(e_phnum):
        off = i * e_phentsize
        if ei_class == 2:
            p_type, _p_flags, p_offset, p_vaddr, _p_paddr, p_filesz, _p_memsz, _p_align = struct.unpack_from(
                ph_fmt, ph_bytes, off
            )
        else:
            p_type, p_offset, p_vaddr, _p_paddr, p_filesz, _p_memsz, _p_flags, _p_align = struct.unpack_from(
                ph_fmt, ph_bytes, off
            )
        if p_type == _PT_LOAD:
            loads.append((p_vaddr, p_offset, p_filesz))
        elif p_type == _PT_DYNAMIC:
            dyn_off = p_offset
            dyn_filesz = p_filesz

    if dyn_off is None or dyn_filesz < dyn_sz:
        return []

    f.seek(dyn_off)
    dyn_bytes = f.read(dyn_filesz)
    strtab_vaddr: int | None = None
    strtab_size: int | None = None
    rpath_entries: list[tuple[int, int]] = []
    for pos in range(0, len(dyn_bytes) - (len(dyn_bytes) % dyn_sz), dyn_sz):
        d_tag, d_val = struct.unpack_from(dyn_fmt, dyn_bytes, pos)
        if d_tag == _DT_NULL:
            break
        if d_tag == _DT_STRTAB:
            strtab_vaddr = d_val
        elif d_tag == _DT_STRSZ:
            strtab_size = d_val
        elif d_tag in (_DT_RPATH, _DT_RUNPATH):
            rpath_entries.append((d_tag, d_val))

    if strtab_vaddr is None or not rpath_entries:
        return []

    strtab_off: int | None = None
    for p_vaddr, p_offset, p_filesz in loads:
        if p_vaddr <= strtab_vaddr < p_vaddr + p_filesz:
            strtab_off = p_offset + (strtab_vaddr - p_vaddr)
            break
    if strtab_off is None:
        return []

    results: list[tuple[int, int, bytes]] = []
    for d_tag, str_offset in rpath_entries:
        abs_off = strtab_off + str_offset
        f.seek(abs_off)
        max_read = (strtab_size - str_offset) if (strtab_size is not None and str_offset < strtab_size) else 4096
        chunk = f.read(max(1, max_read))
        nul = chunk.find(b"\x00")
        if nul < 0:
            raise ValueError(f"Unterminated DT_RUNPATH/DT_RPATH string at offset {abs_off}")
        results.append((abs_off, d_tag, chunk[:nul]))
    return results


def _read_elf_runpaths(path: Path) -> list[str]:
    """Reads all DT_RPATH / DT_RUNPATH strings from an ELF file, or [] if not an ELF file or none set."""
    if path.is_symlink() or not path.is_file():
        return []
    with path.open("rb") as f:
        return [raw.decode("utf-8", errors="surrogateescape") for _, _, raw in _find_elf_runpath_entries(f)]


def _break_hardlink(path: Path) -> None:
    """Replaces a hardlinked file with an independent copy so in-place edits never mutate its source."""
    st = path.stat()
    if st.st_nlink <= 1:
        return
    fd, tmp_name = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent)
    tmp_path = Path(tmp_name)
    try:
        os.close(fd)
        shutil.copy2(path, tmp_path)
        os.replace(tmp_path, path)
    except Exception:
        if tmp_path.exists():
            tmp_path.unlink()
        raise


def _rewrite_elf_runpath(path: Path, new_runpath: str) -> bool:
    """Rewrites existing DT_RPATH / DT_RUNPATH entries on an ELF file to `new_runpath`.

    Ladybird's helper processes run with `LD_LIBRARY_PATH` stripped by `Process::helper_process_environment()`, so
    packaged ELF binaries and shared libraries must carry `$ORIGIN`-relative `DT_RUNPATH` entries instead of the
    hardcoded `Build/release` build-tree runpaths.

    Breaks any hardlink before writing so `Build/release` remains strictly read-only. Returns True if modified.
    """
    if path.is_symlink() or not path.is_file():
        return False

    with path.open("rb") as f:
        entries = _find_elf_runpath_entries(f)
    if not entries:
        return False

    new_bytes = new_runpath.encode("utf-8")
    if all(raw == new_bytes for _, _, raw in entries):
        return False

    # Never mutate a file shared with Build/release via `--link-engine`.
    _break_hardlink(path)

    needs_patchelf = any(len(new_bytes) > len(raw) for _, _, raw in entries)
    if needs_patchelf:
        patchelf = shutil.which("patchelf")
        if not patchelf:
            raise RuntimeError(
                f"Cannot rewrite RUNPATH on {path} to {new_runpath!r}: new runpath is longer than existing entry "
                "and `patchelf` is not installed."
            )
        subprocess.run([patchelf, "--set-rpath", new_runpath, str(path)], check=True)
        return True

    st = path.stat()
    orig_mode = stat.S_IMODE(st.st_mode)
    made_writable = False
    if not (orig_mode & stat.S_IWUSR):
        path.chmod(orig_mode | stat.S_IWUSR)
        made_writable = True
    try:
        with path.open("r+b") as f:
            for file_offset, _d_tag, old_bytes in entries:
                padded = new_bytes + b"\x00" * (len(old_bytes) - len(new_bytes))
                f.seek(file_offset)
                f.write(padded)
    finally:
        if made_writable:
            path.chmod(orig_mode)
    return True


def _has_debug_info(path: Path) -> bool:
    """Whether a file is a 64-bit little-endian ELF with a `.debug_info` section."""
    if path.is_symlink() or not path.is_file():
        return False
    with path.open("rb") as f:
        header = f.read(64)
        if len(header) < 64 or header[:6] != b"\x7fELF\x02\x01":
            return False
        (sections_at,) = struct.unpack_from("<Q", header, 40)
        entry_size, count, names_index = struct.unpack_from("<HHH", header, 58)
        if not sections_at or names_index >= count:
            return False
        f.seek(sections_at + names_index * entry_size)
        names_at, names_size = struct.unpack_from("<QQ", f.read(entry_size), 24)
        f.seek(names_at)
        return b"\0.debug_info\0" in f.read(names_size)


def _strip_debug_info(paths: Iterable[Path]) -> None:
    """Removes the debug info (line tables, types) of copied ELF files, a third of an installed Zendia.

    The symbol tables stay: crash reports take the names of functions from them. The build ID stays too, so an address
    in a report can still be looked up in the build tree's files.
    """
    # NB: Files without debug info must stay as they are: vcpkg patches the runpath of its libraries, and `strip` breaks
    #     the segments of a library patched like that.
    files = [path for path in paths if _has_debug_info(path)]
    strip = shutil.which("strip")
    if not strip:
        print("`strip` is not installed: the package keeps its debug info and is larger than it needs to be")
        return
    for path in files:
        if path.stat().st_nlink > 1:
            raise RuntimeError(f"Refusing to strip {path}: it is shared with another file")
        mode = stat.S_IMODE(path.stat().st_mode)
        path.chmod(mode | stat.S_IWUSR)
        try:
            subprocess.run([strip, "--strip-debug", "--preserve-dates", str(path)], check=True)
        finally:
            path.chmod(mode)


def _verify_packaged_runpaths(root: Path) -> None:
    """Ensures no packaged ELF file retains an absolute build-tree DT_RPATH / DT_RUNPATH."""
    bad: list[tuple[Path, str]] = []
    for subdir in ("bin", "libexec", "lib"):
        directory = root / subdir
        if not directory.is_dir():
            continue
        for entry in sorted(directory.iterdir()):
            for runpath in _read_elf_runpaths(entry):
                for component in runpath.split(":"):
                    if component and not component.startswith("$ORIGIN"):
                        bad.append((entry, runpath))
                        break
    if bad:
        details = ", ".join(f"{p.relative_to(root)} ({rp})" for p, rp in bad[:5])
        raise RuntimeError(f"Packaged ELF files still contain non-$ORIGIN RUNPATH entries: {details}")


def _discover_runtime_dlopen_libs(allowed_roots: list[Path]) -> list[Path]:
    """Finds runtime `dlopen()`-loaded engine libraries (and their SONAME symlinks) under `allowed_roots`."""
    found: list[Path] = []
    for root in allowed_roots:
        if not root.is_dir():
            continue
        for entry in sorted(root.iterdir()):
            if any(entry.name == prefix or entry.name.startswith(prefix + ".") for prefix in RUNTIME_DLOPEN_LIB_PREFIXES):
                if entry.is_file() or entry.is_symlink():
                    found.append(entry)
    return found


def _discover_ldd_libs(binaries: Iterable[Path], allowed_roots: list[Path]) -> list[Path]:
    """Transitively discovers all shared libraries under `allowed_roots` referenced by `binaries` via `ldd`."""
    resolved_roots = [r.resolve() for r in allowed_roots if r.is_dir()]
    if not resolved_roots:
        return []

    ld_path = ":".join(str(r) for r in resolved_roots)
    env = os.environ.copy()
    existing_ld = env.get("LD_LIBRARY_PATH", "")
    env["LD_LIBRARY_PATH"] = f"{ld_path}:{existing_ld}" if existing_ld else ld_path

    queue: list[Path] = list(binaries)
    seen_scanned: set[Path] = set()
    collected: dict[Path, Path] = {}

    while queue:
        target = queue.pop()
        try:
            real_target = target.resolve()
        except OSError:
            continue
        if real_target in seen_scanned:
            continue
        seen_scanned.add(real_target)

        proc = subprocess.run(
            ["ldd", str(real_target)],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        if proc.returncode != 0:
            continue
        for line in proc.stdout.splitlines():
            m = re.search(r"=>\s+(/\S+)\s+\(", line)
            if not m:
                continue
            dep_path = Path(m.group(1))
            if _is_system_lib(dep_path.name):
                continue
            try:
                dep_real = dep_path.resolve()
            except OSError:
                continue
            in_allowed = any(
                dep_path.parent.resolve() == root or dep_real.parent == root or str(dep_real).startswith(str(root) + "/")
                for root in resolved_roots
            )
            if not in_allowed and not dep_path.name.startswith(BUNDLED_SYSTEM_LIB_PREFIXES):
                continue
            if dep_path.name.startswith("liblagom-test"):
                continue
            if dep_path not in collected:
                collected[dep_path] = dep_real
                queue.append(dep_real)

    return sorted(collected.keys())


def render_desktop_entry(
    *,
    exec_command: str,
    icon_name: str = "zendia",
    startup_wm_class: str = "zendia",
) -> str:
    mime_str = ";".join(DEFAULT_MIME_TYPES) + ";"
    return (
        "[Desktop Entry]\n"
        "Version=1.0\n"
        "Name=Zendia\n"
        "GenericName=Web Browser\n"
        "Comment=Fast, private, keyboard-first web browser built on Ladybird\n"
        "Keywords=Internet;WWW;Browser;Web;Explorer;Ladybird;Zendia;\n"
        f"Exec={exec_command} %u\n"
        f"Icon={icon_name}\n"
        "Terminal=false\n"
        "Type=Application\n"
        f"MimeType={mime_str}\n"
        "StartupNotify=true\n"
        f"StartupWMClass={startup_wm_class}\n"
        "Categories=Network;WebBrowser;\n"
        "Actions=new-window;new-private-window;profile-manager;\n"
        "\n"
        "[Desktop Action new-window]\n"
        "Name=Open a New Window\n"
        f"Exec={exec_command} --new-window %u\n"
        "\n"
        "[Desktop Action new-private-window]\n"
        "Name=Open a New Private Window\n"
        f"Exec={exec_command} --private-window %u\n"
        "\n"
        "[Desktop Action profile-manager]\n"
        "Name=Pick a Profile\n"
        f"Exec={exec_command} --ProfileManager\n"
    )


def render_metainfo_xml(*, version: str, desktop_id: str) -> str:
    today = date.today().isoformat()
    return (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<component type="desktop-application">\n'
        f"  <id>{APP_ID}</id>\n"
        "  <metadata_license>CC0-1.0</metadata_license>\n"
        "  <project_license>BSD-2-Clause</project_license>\n"
        "  <name>Zendia</name>\n"
        "  <summary>Fast, private, keyboard-first web browser built on Ladybird</summary>\n"
        "  <description>\n"
        "    <p>\n"
        "      Zendia pairs the Ladybird web engine with vertical workspaces, Liquid Glass chrome,\n"
        "      keyboard-first navigation, isolated user profiles, and built-in download management.\n"
        "    </p>\n"
        "  </description>\n"
        f'  <launchable type="desktop-id">{desktop_id}</launchable>\n'
        '  <url type="homepage">https://github.com/Planckify-Labs/zendia-desktop</url>\n'
        '  <developer id="com.planckify">\n'
        "    <name>The Zendia Developers</name>\n"
        "  </developer>\n"
        '  <content_rating type="oars-1.1" />\n'
        "  <provides>\n"
        "    <binary>zendia</binary>\n"
        "  </provides>\n"
        "  <releases>\n"
        f'    <release version="{version}" date="{today}" />\n'
        "  </releases>\n"
        "</component>\n"
    )


def validate_desktop_file(desktop_path: Path) -> None:
    validator = shutil.which("desktop-file-validate")
    if validator:
        subprocess.run([validator, str(desktop_path)], check=True)


def validate_metainfo_file(metainfo_path: Path) -> None:
    appstreamcli = shutil.which("appstreamcli")
    if appstreamcli:
        subprocess.run([appstreamcli, "validate", "--no-net", str(metainfo_path)], check=True)


def update_mimeapps_default(xdg_config_home: Path, desktop_id: str) -> Path:
    """Registers `desktop_id` as default browser ONLY inside `xdg_config_home/mimeapps.list`."""
    xdg_config_home.mkdir(parents=True, exist_ok=True)
    mimeapps = xdg_config_home / "mimeapps.list"
    lines = mimeapps.read_text(encoding="utf-8").splitlines() if mimeapps.is_file() else []

    section_name = "[Default Applications]"
    desired = {
        "x-scheme-handler/http": desktop_id,
        "x-scheme-handler/https": desktop_id,
        "text/html": desktop_id,
        "application/xhtml+xml": desktop_id,
    }

    out: list[str] = []
    in_default = False
    found_default = False
    seen_keys: set[str] = set()

    for line in lines:
        stripped = line.strip()
        if stripped.startswith("[") and stripped.endswith("]"):
            if in_default:
                for k, v in desired.items():
                    if k not in seen_keys:
                        out.append(f"{k}={v}")
            in_default = stripped == section_name
            if in_default:
                found_default = True
            out.append(line)
            continue
        if in_default and "=" in line:
            key = line.split("=", 1)[0].strip()
            if key in desired:
                out.append(f"{key}={desired[key]}")
                seen_keys.add(key)
                continue
        out.append(line)

    if in_default:
        for k, v in desired.items():
            if k not in seen_keys:
                out.append(f"{k}={v}")
    elif not found_default:
        if out and out[-1] != "":
            out.append("")
        out.append(section_name)
        for k, v in desired.items():
            out.append(f"{k}={v}")

    mimeapps.write_text("\n".join(out) + "\n", encoding="utf-8")
    return mimeapps


class LinuxPackager(PlatformPackager):
    """Packages Zendia for Linux: local install, release tarball, AppImage/AppDir, and Flatpak manifest."""

    def _populate_runtime_tree(self, root: Path, *, package_format: str) -> list[Path]:
        bin_dir = root / "bin"
        libexec_dir = root / "libexec"
        lib_dir = root / "lib"
        share_lagom = root / "share" / "Lagom"
        bin_dir.mkdir(parents=True, exist_ok=True)
        libexec_dir.mkdir(parents=True, exist_ok=True)
        lib_dir.mkdir(parents=True, exist_ok=True)

        installed_bins: list[Path] = []

        # 1. Zendia UI + service binaries.
        for name in ZENDIA_BINARIES:
            src = self.paths.zendia_bin_dir / name
            if src.is_file() and _is_executable_file(src):
                dst = bin_dir / name
                _copy_or_link(src, dst, link=self.link_engine)
                dst.chmod(0o755)
                installed_bins.append(dst)
        if not (bin_dir / "zendia").is_file():
            raise FileNotFoundError(f"Expected main `zendia` binary in {self.paths.zendia_bin_dir}")

        # 2. Upstream Ladybird engine helpers from `Build/release/libexec` (strictly read-only).
        engine_libexec = self.paths.engine_build_dir / "libexec"
        has_modern_hub = (engine_libexec / "ladybird-hub").is_file()
        for entry in sorted(engine_libexec.iterdir()):
            if has_modern_hub and entry.name in LEGACY_HELPER_NAMES:
                continue
            if _is_executable_file(entry):
                dst = libexec_dir / entry.name
                _copy_or_link(entry, dst, link=self.link_engine)
                dst.chmod(0o755)
                installed_bins.append(dst)
        # NB: Ladybird names its helper processes `ladybird-*` since December 2026; `Hub` is the name before that.
        if not (libexec_dir / "ladybird-hub").is_file() and not (libexec_dir / "Hub").is_file():
            raise FileNotFoundError(f"Expected `ladybird-hub` executable in {engine_libexec}")

        # 3. Runtime shared libraries referenced by `bin/*` and `libexec/*`, plus `dlopen()`-loaded bundled FFmpeg.
        allowed_lib_roots = [
            self.paths.engine_build_dir / "lib",
            self.paths.engine_build_dir / "vcpkg_installed" / "x64-linux-dynamic" / "lib",
            self.paths.engine_build_dir / "vcpkg_installed" / "arm64-linux-dynamic" / "lib",
        ]
        dlopen_libs = _discover_runtime_dlopen_libs(allowed_lib_roots)
        libs_by_path: dict[Path, Path] = {entry: entry for entry in dlopen_libs}
        for dep in _discover_ldd_libs([*installed_bins, *dlopen_libs], allowed_lib_roots):
            libs_by_path.setdefault(dep, dep)
        libs = sorted(libs_by_path.keys())
        copied_real_files: set[Path] = set()
        for lib_entry in libs:
            real_target = lib_entry.resolve()
            real_dst = lib_dir / real_target.name
            if real_target not in copied_real_files:
                _copy_or_link(real_target, real_dst, link=self.link_engine)
                copied_real_files.add(real_target)
            if lib_entry.name != real_target.name:
                link_dst = lib_dir / lib_entry.name
                if link_dst.exists() or link_dst.is_symlink():
                    link_dst.unlink()
                os.symlink(real_target.name, link_dst)

        # NB: `--link-engine` shares its files with the build tree, which keeps its debug info.
        if not self.link_engine:
            _strip_debug_info([*bin_dir.iterdir(), *libexec_dir.iterdir(), *lib_dir.iterdir()])

        # 3b. Rewrite build-tree DT_RUNPATH/DT_RPATH entries to `$ORIGIN`-relative paths.
        # Ladybird's `Process::helper_process_environment()` strips `LD_LIBRARY_PATH` when spawning sandboxed helpers
        # (such as `ladybird-render`), so leaving `Build/release` in `DT_RUNPATH` makes installed helpers load stale
        # or ABI-mismatched libraries from the build tree (and fail to start on machines without it).
        for entry in sorted(bin_dir.iterdir()):
            _rewrite_elf_runpath(entry, "$ORIGIN:$ORIGIN/../lib")
        for entry in sorted(libexec_dir.iterdir()):
            _rewrite_elf_runpath(entry, "$ORIGIN:$ORIGIN/../lib")
        for entry in sorted(lib_dir.iterdir()):
            _rewrite_elf_runpath(entry, "$ORIGIN")
        _verify_packaged_runpaths(root)

        # 4. Ladybird engine resources (`share/Lagom/{fonts,icons,ladybird,themes}`).
        _copy_tree(self.paths.engine_build_dir / "share" / "Lagom", share_lagom, link=self.link_engine)

        # What the browser has the kernel read at its start (`UI/Freya/src/read_ahead.rs`), in the order it's needed.
        # A start uses next to nothing of ICU's data, which is large.
        hub_libs = {lib.resolve().name for lib in _discover_ldd_libs([libexec_dir / "ladybird-hub"], [lib_dir])}
        needed = ["libexec/ladybird-hub"]
        needed += [f"lib/{name}" for name in sorted(hub_libs) if not name.startswith("libicudata.")]
        needed += ["bin/zendia"]
        (share_lagom / "read-at-start.txt").write_text(
            "".join(f"{file}\n" for file in needed if (root / file).is_file()), encoding="utf-8"
        )

        # 5. Package metadata markers read by `LinuxUpdateBackend`.
        (share_lagom / "package-format").write_text(f"{package_format}\n", encoding="utf-8")
        (share_lagom / "zendia-version").write_text(f"{self.paths.version}\n", encoding="utf-8")
        return installed_bins

    def _check_portability(self, root: Path) -> None:
        # NB: Not for `package_local`, which is for the computer that builds.
        check_linux_package(root, arch=self.paths.arch, system_libs=SYSTEM_LIB_PREFIXES)

    def _write_local_launcher(self, prefix: Path) -> Path:
        launcher = prefix / "zendia"
        launcher.write_text(
            "#!/bin/sh\n"
            "# Zendia local installation launcher (generated by Meta/zendia.py package local).\n"
            "set -eu\n"
            'HERE="$(readlink -f "$0")"\n'
            'HERE="${HERE%/*}"\n'
            'export LD_LIBRARY_PATH="$HERE/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"\n'
            'export ZENDIA_INSTALL_DIR="$HERE"\n'
            'export ZENDIA_PACKAGE_FORMAT="local"\n'
            'exec "$HERE/bin/zendia" "$@"\n',
            encoding="utf-8",
        )
        launcher.chmod(0o755)
        return launcher

    def package_local(
        self,
        *,
        prefix: Path,
        bin_dir: Path,
        xdg_data_home: Path,
        xdg_config_home: Path,
        register_default: bool = False,
    ) -> dict[str, Path]:
        prefix = prefix.expanduser().resolve()
        bin_dir = bin_dir.expanduser().resolve()
        xdg_data_home = xdg_data_home.expanduser().resolve()
        xdg_config_home = xdg_config_home.expanduser().resolve()

        if prefix.exists():
            shutil.rmtree(prefix)
        prefix.mkdir(parents=True, exist_ok=True)

        self._populate_runtime_tree(prefix, package_format="LocalInstall")
        launcher = self._write_local_launcher(prefix)

        # Symlink in `<bin_dir>/zendia`.
        bin_dir.mkdir(parents=True, exist_ok=True)
        bin_link = bin_dir / "zendia"
        if bin_link.exists() or bin_link.is_symlink():
            bin_link.unlink()
        os.symlink(launcher, bin_link)

        # Install hicolor icons made from Zendia's logo.
        hicolor_root = xdg_data_home / "icons" / "hicolor"
        generate_app_icons(hicolor_root, icon_name="zendia")

        # Install & validate `.desktop` entry.
        apps_dir = xdg_data_home / "applications"
        apps_dir.mkdir(parents=True, exist_ok=True)
        desktop_path = apps_dir / DESKTOP_ID
        desktop_path.write_text(render_desktop_entry(exec_command=str(launcher)), encoding="utf-8")
        validate_desktop_file(desktop_path)

        # Install & validate AppStream metainfo.
        metainfo_dir = xdg_data_home / "metainfo"
        metainfo_dir.mkdir(parents=True, exist_ok=True)
        metainfo_path = metainfo_dir / f"{APP_ID}.metainfo.xml"
        metainfo_path.write_text(
            render_metainfo_xml(version=self.paths.version, desktop_id=DESKTOP_ID),
            encoding="utf-8",
        )
        validate_metainfo_file(metainfo_path)

        # Refresh desktop & icon caches ONLY inside `xdg_data_home`.
        if upd_desktop := shutil.which("update-desktop-database"):
            subprocess.run([upd_desktop, str(apps_dir)], check=False)
        if gtk_cache := shutil.which("gtk-update-icon-cache"):
            subprocess.run([gtk_cache, "-f", "-t", str(hicolor_root)], check=False)

        result: dict[str, Path] = {
            "prefix": prefix,
            "launcher": launcher,
            "bin_link": bin_link,
            "desktop": desktop_path,
            "metainfo": metainfo_path,
            "icons": hicolor_root,
        }
        if register_default:
            result["mimeapps"] = update_mimeapps_default(xdg_config_home, DESKTOP_ID)
        return result

    def package_tarball(self, *, output_dir: Path) -> tuple[Path, Path]:
        output_dir = output_dir.expanduser().resolve()
        output_dir.mkdir(parents=True, exist_ok=True)
        archive = output_dir / f"zendia-{self.paths.version}-linux-{self.paths.arch}.tar.gz"

        with tempfile.TemporaryDirectory(prefix="zendia-tarball-") as tmp:
            stage = Path(tmp) / "zendia"
            self._populate_runtime_tree(stage, package_format="LocalInstall")
            self._check_portability(stage)
            self._write_local_launcher(stage)
            with tarfile.open(archive, "w:gz") as tf:
                tf.add(stage, arcname="zendia")

        sidecar = _write_sha256_sidecar(archive)
        return archive, sidecar

    def package_appimage(self, *, output_dir: Path, pack: bool = True) -> dict[str, Path | None]:
        output_dir = output_dir.expanduser().resolve()
        output_dir.mkdir(parents=True, exist_ok=True)
        appdir = output_dir / "Zendia.AppDir"
        if appdir.exists():
            shutil.rmtree(appdir)

        usr = appdir / "usr"
        self._populate_runtime_tree(usr, package_format="AppImage")
        try:
            self._check_portability(usr)
        except NotPortable:
            # Nothing may be left that could still be packed by hand.
            shutil.rmtree(appdir)
            raise

        # Icons inside `usr/share/icons/hicolor` + top-level `zendia.png` and `.DirIcon`.
        hicolor_root = usr / "share" / "icons" / "hicolor"
        icons = generate_app_icons(hicolor_root, icon_name="zendia")
        top_icon = appdir / "zendia.png"
        shutil.copy2(icons["256"], top_icon)
        dir_icon = appdir / ".DirIcon"
        if dir_icon.exists() or dir_icon.is_symlink():
            dir_icon.unlink()
        os.symlink("zendia.png", dir_icon)

        # Desktop entry at AppDir root and `usr/share/applications/`.
        desktop_text = render_desktop_entry(exec_command="zendia")
        root_desktop = appdir / DESKTOP_ID
        root_desktop.write_text(desktop_text, encoding="utf-8")
        usr_apps = usr / "share" / "applications"
        usr_apps.mkdir(parents=True, exist_ok=True)
        shutil.copy2(root_desktop, usr_apps / DESKTOP_ID)
        validate_desktop_file(root_desktop)

        # Metainfo under `usr/share/metainfo/`.
        metainfo_dir = usr / "share" / "metainfo"
        metainfo_dir.mkdir(parents=True, exist_ok=True)
        metainfo_path = metainfo_dir / f"{APP_ID}.metainfo.xml"
        metainfo_path.write_text(
            render_metainfo_xml(version=self.paths.version, desktop_id=DESKTOP_ID),
            encoding="utf-8",
        )
        validate_metainfo_file(metainfo_path)

        # `AppRun` launcher.
        apprun = appdir / "AppRun"
        apprun.write_text(
            "#!/bin/sh\n"
            "set -eu\n"
            'HERE="$(readlink -f "$0")"\n'
            'HERE="${HERE%/*}"\n'
            'export LD_LIBRARY_PATH="$HERE/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"\n'
            'export ZENDIA_PACKAGE_FORMAT="appimage"\n'
            'exec "$HERE/usr/bin/zendia" "$@"\n',
            encoding="utf-8",
        )
        apprun.chmod(0o755)

        appimage_path: Path | None = None
        sha_path: Path | None = None
        appimagetool = shutil.which("appimagetool") if pack else None
        if appimagetool:
            appimage_path = output_dir / f"Zendia-{self.paths.version}-{self.paths.arch}.AppImage"
            env = os.environ.copy()
            env.setdefault("ARCH", self.paths.arch)
            env.setdefault("APPIMAGE_EXTRACT_AND_RUN", "1")
            subprocess.run([appimagetool, str(appdir), str(appimage_path)], env=env, check=True)
            sha_path = _write_sha256_sidecar(appimage_path)

        return {
            "appdir": appdir,
            "apprun": apprun,
            "desktop": root_desktop,
            "metainfo": metainfo_path,
            "appimage": appimage_path,
            "sha256": sha_path,
        }

    def package_flatpak(
        self,
        *,
        output_dir: Path,
        tarball_url: str | None = None,
        tarball_sha256: str | None = None,
        build: bool = False,
    ) -> dict[str, Path]:
        output_dir = output_dir.expanduser().resolve()
        fp_dir = output_dir / "flatpak"
        if fp_dir.exists():
            shutil.rmtree(fp_dir)
        fp_dir.mkdir(parents=True, exist_ok=True)

        desktop_name = f"{APP_ID}.desktop"
        desktop_path = fp_dir / desktop_name
        desktop_path.write_text(
            render_desktop_entry(exec_command="zendia", icon_name=APP_ID, startup_wm_class=APP_ID),
            encoding="utf-8",
        )
        validate_desktop_file(desktop_path)

        metainfo_path = fp_dir / f"{APP_ID}.metainfo.xml"
        metainfo_path.write_text(
            render_metainfo_xml(version=self.paths.version, desktop_id=desktop_name),
            encoding="utf-8",
        )
        validate_metainfo_file(metainfo_path)

        hicolor_root = fp_dir / "icons" / "hicolor"
        generate_app_icons(hicolor_root, icon_name=APP_ID)

        launch_script = fp_dir / "launch-zendia.sh"
        launch_script.write_text(
            "#!/usr/bin/env bash\n"
            "set -euo pipefail\n"
            'export LD_LIBRARY_PATH="/app/zendia/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"\n'
            'export ZENDIA_PACKAGE_FORMAT="flatpak"\n'
            'exec /app/zendia/bin/zendia "$@"\n',
            encoding="utf-8",
        )
        launch_script.chmod(0o755)

        policies_path = fp_dir / "policies.json"
        policies_path.write_text(
            json.dumps({"policies": {"DisableAppUpdate": True}}, indent=2) + "\n",
            encoding="utf-8",
        )

        tar_url = (
            tarball_url
            or f"https://github.com/Planckify-Labs/zendia-desktop/releases/download/v{self.paths.version}/zendia-{self.paths.version}-linux-{self.paths.arch}.tar.gz"
        )
        tar_sha = tarball_sha256 or ("0" * 64)

        icon_install_lines = "\n".join(
            f"      - install -Dm644 icons/hicolor/{size}x{size}/apps/{APP_ID}.png "
            f"/app/share/icons/hicolor/{size}x{size}/apps/{APP_ID}.png"
            for size in ICON_SIZES
        )
        manifest_path = fp_dir / f"{APP_ID}.yml"
        manifest_text = (
            f"app-id: {APP_ID}\n"
            "runtime: org.freedesktop.Platform\n"
            "runtime-version: '24.08'\n"
            "sdk: org.freedesktop.Sdk\n"
            "command: zendia\n"
            "finish-args:\n"
            "  - --share=ipc\n"
            "  - --share=network\n"
            "  - --socket=wayland\n"
            "  - --socket=fallback-x11\n"
            "  - --socket=pulseaudio\n"
            "  - --device=dri\n"
            "  - --filesystem=xdg-download\n"
            "  - --talk-name=org.freedesktop.Notifications\n"
            "  - --talk-name=org.freedesktop.secrets\n"
            "  - --talk-name=org.freedesktop.ScreenSaver\n"
            "  - --own-name=org.mpris.MediaPlayer2.zendia.*\n"
            "modules:\n"
            "  - name: zendia\n"
            "    buildsystem: simple\n"
            "    build-commands:\n"
            "      - mkdir -p /app/zendia /app/zendia/distribution /app/bin\n"
            "      - cp -a zendia/. /app/zendia/\n"
            "      - install -Dm755 launch-zendia.sh /app/bin/zendia\n"
            "      - install -Dm644 policies.json /app/zendia/distribution/policies.json\n"
            f"      - install -Dm644 {desktop_name} /app/share/applications/{desktop_name}\n"
            f"      - install -Dm644 {APP_ID}.metainfo.xml /app/share/metainfo/{APP_ID}.metainfo.xml\n"
            f"      - install -Dm644 icons/hicolor/scalable/apps/{APP_ID}.svg /app/share/icons/hicolor/scalable/apps/{APP_ID}.svg\n"
            f"{icon_install_lines}\n"
            "    sources:\n"
            "      - type: archive\n"
            f"        url: {tar_url}\n"
            f"        sha256: {tar_sha}\n"
            "        strip-components: 0\n"
            "      - type: file\n"
            "        path: launch-zendia.sh\n"
            "      - type: file\n"
            "        path: policies.json\n"
            "      - type: file\n"
            f"        path: {desktop_name}\n"
            "      - type: file\n"
            f"        path: {APP_ID}.metainfo.xml\n"
            "      - type: dir\n"
            "        path: icons\n"
            "        dest: icons\n"
        )
        manifest_path.write_text(manifest_text, encoding="utf-8")

        # Validate YAML syntax when PyYAML is available.
        try:
            import yaml  # type: ignore[import-not-found]

            parsed = yaml.safe_load(manifest_text)
            if not isinstance(parsed, dict) or parsed.get("app-id") != APP_ID:
                raise ValueError("Generated Flatpak manifest failed YAML validation")
        except ImportError:
            pass

        if build:
            fp_builder = shutil.which("flatpak-builder")
            if not fp_builder:
                raise RuntimeError("`flatpak-builder` is not installed on this machine; manifest generated only.")
            subprocess.run(
                [fp_builder, "--force-clean", str(fp_dir / "build-dir"), str(manifest_path)],
                cwd=fp_dir,
                check=True,
            )

        return {
            "dir": fp_dir,
            "manifest": manifest_path,
            "desktop": desktop_path,
            "metainfo": metainfo_path,
            "launcher": launch_script,
            "policies": policies_path,
            "icons": hicolor_root,
        }
