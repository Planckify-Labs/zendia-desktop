# The Windows setup

What people download to install Zendia on Windows: one file, `Zendia-<version>-windows-<arch>-setup.exe`. It shows one tile of glass on the desktop, with the logo's disc over its bowl. Pressing the disc installs. The disc sinks into the bowl as the work goes on, and once it has settled, the tile grows into Zendia's own window. There is no page to click through and no "Finish".

It is the only thing we publish for Windows, and there is no `.msi` to download since 2026-12-23. Windows Installer still does the installing: the setup has a package for it inside, which is what brings the old version back when an update fails. The updater downloads the same setup and runs it with `--quiet`.

The updater finds it in `update-feed.json` as `windows-<arch>-installer`. The feed leaves out `windows-<arch>`, which 0.1 reads (it takes only an `.msi`), and `windows-<arch>-setup`, which 0.2.0 to 0.2.3 read but never manage to start (see "Update and restart"). All of those send people to the download page.

## The parts

| Where | What it is |
| --- | --- |
| `UI/SetupLauncher` | The file that is downloaded. It needs nothing but Windows, unpacks the setup into a folder of its own, runs it, and clears up. If the setup's window can't be shown, it opens the plain wizard of the package. |
| `UI/Setup` | The window (`zendia-setup.exe`). `play` decides what happens, `scene` and `pages` where everything is and what is written, `draw` draws it with the app's own glass, `view` puts it in a window. None of these know of Windows. |
| `UI/Setup/src/windows` | What only Windows can do: running the package, finding and closing the Zendia that is here, folders and drives, opening Zendia. |
| `UI/Freya/src/setup_handoff.rs` | Zendia's side of the handoff, and how it is asked to quit. |
| `Meta/packaging/windows_setup.py` | Puts it all into one file. |

## Looking at it without Windows

    cargo run -p zendia-setup -- --pretend install

This runs the real window over a made-up desktop. Nothing is installed. Instead of `install`, it takes `update`, `again`, `newer`, `space`, `blocked`, `damaged`, `remove` or `slow`, with `--night` or `--day`, `--still` (less motion), `--solid` (no transparency) and `--desktop <picture>`. `cargo run -p zendia-setup --example moments -- <folder>` draws every moment to pictures.

## Building it

Both programs are built for the MSVC target. The launcher has Microsoft's runtime inside, because it runs before anything is unpacked:

    cargo build --release -p zendia-setup
    cargo rustc --release -p zendia-setup-launcher --bin zendia-setup-launcher -- -C target-feature=+crt-static
    python3 Meta/zendia.py package windows --output <folder> --build-setup --test-wine <wine>

Set `ZENDIA_VC_REDIST_DIR` to the folder with `msvcp140.dll` and `vcruntime140.dll` unless Visual Studio's environment is there. Without them the packager warns, and Zendia does not start on a PC that has no Microsoft runtime.

On Linux, the scripts in `Meta/windows-cross` build the engine for it, from a Visual Studio tree on the disk (`VS`, by default `~/win-cross/vs2026`) and Wine (`WINE`). Run `setup.sh`, `ports.sh`, `deps.sh` and `engine.sh` in this order; after a change to the engine, `engine.sh` alone is enough. Then load `Build/win-cross/env.sh`, build Zendia's programs with `--target x86_64-pc-windows-msvc`, and package with `--engine-build-dir Build/release-windows`.

For Windows on ARM, set `ARCH=aarch64` for the same four scripts, after the engine for x86-64 is built from the same sources: the build runs its style sheet compiler. Everything goes to `Build/win-cross-arm64` and `Build/release-windows-arm64`. `ENGINE_DIR` puts the engine's build, some 7 GB, in another folder, such as one on a drive with more room. Then run `ui-skia.sh`, load `env.sh` and `ui-env.sh` from `Build/win-cross-arm64`, build with `--target aarch64-pc-windows-msvc`, and package with `--arch aarch64`.

`--sign-cert` signs the package and the finished file. The signature goes after the archive, so nothing may be added later. An unsigned file makes Windows warn people before it opens.

## Without a window

    Zendia-…-setup.exe --quiet [--folder <folder>] [--no-desktop-icon]

It ends with 0 when Zendia is installed, 2 when nothing was changed, and 3 when it failed. It closes a Zendia that is running, and does not open one unless `--reopen` asks for it.

## Update and restart

Zendia starts the new version's setup itself, and ends:

    Zendia-…-setup.exe --quiet --after <process> --reopen <zendia.exe> -- <Zendia's arguments>

The setup waits for that process to end, installs, and opens the installed `zendia.exe` with those arguments and the same tabs. If nothing could be installed, it opens `--reopen`'s program instead, so the browser always comes back.

0.2.0 to 0.2.3 had a PowerShell script do this. It was started with `DETACHED_PROCESS`, so PowerShell had no console and never ran the script: the button only closed the browser.

## What the package remembers

- **The folder** (`HKCU\Software\Zendia`, `InstallDir`). New installations go to `%LOCALAPPDATA%\Programs\Zendia`, and one that is there already stays where it is. Older versions went to `%LOCALAPPDATA%\Zendia`, which is also where people's own data is.
- **The desktop icon** (`DesktopIcon`). `DESKTOPICON=0` or `1` sets it. An update that says nothing keeps it.

An update takes the old version out inside the installation, so if it fails or is stopped, the old version comes back. `wixl` can't say so, and `finish_wixl_msi` sets it afterwards.

## Closing Zendia, and opening it

To replace Zendia's files, the setup sets the event `Local\ZendiaQuit-<process>`. Zendia then writes down its session and quits. If it doesn't within ten seconds, or is a version that does not listen, its processes are ended. After an update it opens with the same tabs.

To open it, the setup starts `zendia.exe` with `ZENDIA_SETUP_HANDOFF="<setup's process> <left> <top> <width> <height>"`. Zendia opens its window there, hidden, and says when it has drawn it (`Local\ZendiaSetup-<process>-FirstPage` or `-Ready`). The tile grows to that place, the setup sets `-Show`, and Zendia shows itself. Neither waits for the other for ever: the setup goes on after 12 seconds, and Zendia shows itself after 15, or when the setup has ended.

## Removing Zendia

Windows' list of apps opens `zendia-setup.exe --remove`, which runs from a copy, so Zendia's folder can go. Bookmarks, passwords and history stay unless they are switched off. Then only Zendia's own two folders are deleted, never a profile that is kept elsewhere.

## The glass

The window is larger than the tile and shows nothing else: Windows' own blur, round corners, line and shadow are all off, since they would show where the window ends.

The setup takes a picture of the screens before its window shows, for the glass to bend. It stays in memory and is never written down. It is not taken again, so something that moves behind the tile later does not move in it. How much of the desktop the tile hides (`draw::COAT`) is set by `words_read_on_any_desktop`: everything that is written has to read over any wallpaper.

## Tests

`cargo test -p zendia-setup -p zendia-setup-launcher` runs everywhere. Built for Windows, the tests of `windows` run as well, also under Wine, with two more when these are set: `ZENDIA_SETUP_TEST_PROGRAM` (a program that does Zendia's side of the handoff) and `ZENDIA_SETUP_TEST_FILE` (a finished setup, which is then installed and removed for real, so not on a PC with Zendia on it).

Wine goes on when it is told to stop, and has no compositor. These need a real PC: stopping and coming back to the old version, the window over the desktop on one and on several screens, and the moment the tile becomes Zendia.
