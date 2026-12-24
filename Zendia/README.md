# Zendia

Zendia is a web browser built on [Ladybird](https://github.com/LadybirdBrowser/ladybird), with a Rust UI written with
[Freya](https://github.com/freya-rs/freya). It works like a regular browser, with an optional vim mode,
Chrome and Firefox extensions through [cgx-webext](https://github.com/Planckify-Labs/cgx-webext), and AI agents that
automate tasks in the browser.

This directory holds all of Zendia's own code. The rest of the tree is upstream Ladybird, which we merge regularly and
change only in the places `FORK.md` lists. The design is in `Documentation/Architecture.md`.

## Layout

| Directory | What it holds |
| --- | --- |
| `Documentation/` | The architecture, a page for each larger feature, and plans |
| `UI/Freya/` | The window (`zendia`), and the gallery of its parts (`zendia-gallery`) |
| `UI/Setup/`, `UI/SetupLauncher/` | The Windows setup (`Documentation/WindowsSetup.md`) |
| `UI/Headless/` | The browser core without a window. Not built yet |
| `Libraries/BrowserCore/` | The browser itself: every command, tabs and spaces, settings, history, bookmarks and passwords |
| `Libraries/HubProtocol/` | The client side of Ladybird's Hub protocol |
| `Libraries/Keymap/` | The keymap engine: modes, profiles and compiled key tables |
| `Libraries/ModuleApi/` | What extensions and agents use to add commands and UI |
| `Libraries/Automation/` | Page snapshots and references to elements, for agents |
| `Libraries/Download*/`, `Libraries/Aria2Rpc/` | The download engine, archives, the video helpers, and aria2's interface |
| `Libraries/SyncProtocol/` | What the window and SyncServer say to each other |
| `Libraries/SiteSecurity/` | The certificate and connection of a site, for Page Info |
| `Libraries/Service/`, `Libraries/Sandbox/` | What every service process is built on, and its sandbox |
| `Libraries/Print/` | `println!` that doesn't panic when nobody reads it |
| `Services/AgentServer/` | Runs the agents installed on the computer and gives them the browser's tools |
| `Services/ExtensionServer/` | Runs Chrome and Firefox extensions through cgx-webext |
| `Services/DownloadServer/`, `Services/TorrentServer/` | Downloads and torrents |
| `Services/DownloadCli/` | Downloads from a terminal (`Documentation/Automation.md`) |
| `Services/SyncServer/` | Mozilla accounts and Firefox Sync |
| `Services/InputServer/` | A process for the keymap engine. Not built yet: keys are handled in the window's process |
| `Base/res/` | Icons, the logo, keyboard profiles and other resources |
| `Tests/` | Tests that need the whole browser, and performance measurements |
| `Meta/` | Building, packaging, the upstream merge and the fork check |
| `Vendor/` | Third-party code we change or ship: Freya's window layer and Readability |

## Building and running

This directory is a Cargo workspace of its own. Cargo finds it before the engine's workspace, so the engine's
`Cargo.toml` needs no change.

Install what Ladybird needs as its [build instructions](../Documentation/BuildInstructionsLadybird.md) describe, and
clone [cgx-webext](https://github.com/Planckify-Labs/cgx-webext) next to this repository, because the workspace uses
it from there. Then:

```sh
Zendia/Meta/zendia.py run -- --temporary-profile https://ladybird.org
```

That builds upstream with `Meta/ladybird.py`, then this workspace, then starts the browser. `Zendia/Meta/zendia.py build`
only builds, `--skip-upstream` skips the upstream build, and `Zendia/Meta/zendia.py check` runs the format check,
clippy, the tests and the fork check.

To inspect Zendia's Freya theme, component kit, icons, declared UI, page surfaces, and keymap without building upstream
Ladybird or starting a Hub process, run the standalone UI gallery:

```sh
Zendia/Meta/zendia.py gallery
```

Pass `--debug` for faster debug builds, or pass gallery flags after `--` (for example `-- --section kit --theme light`).

## Packaging

```sh
Zendia/Meta/zendia.py package local
```

That installs Zendia for you, on this computer. `package tarball`, `package appimage` and `package windows` make the
files people download. Those three stop when a program needs a newer system or processor than we support (Ubuntu 22.04,
Windows 10, and x86-64 with SSE4.2), as a normal build on a newer computer does. For a package that others can run:

- configure the engine with `LADYBIRD_BASELINE_CPU_TARGET=ON`, or it is made for your processor only, and with
  `LADYBIRD_ENABLE_UPDATE_CHECK=OFF`, or it looks for new versions of Ladybird,
- build everything for Linux on Ubuntu 22.04, in a container for example.

Before you publish a package, unpack it and run `Zendia/Tests/Engine/protected_media.py` and
`Zendia/Tests/Engine/frames.py` on its folder. The programs in it are not the ones the other checks ran.

`Zendia/Meta/zendia.py release-feed --dir <packages>` then writes the `update-feed.json` that Zendia's updater reads.

## Merging upstream

```sh
Zendia/Meta/merge-upstream.sh
```

It merges upstream's `master` and then runs `Meta/fork-surface.sh`, which fails if an upstream file we change is missing
from `FORK.md`, and `Meta/check_closure_captures.py`, which fails if a Rust closure lets go of something it still uses.
Then build, and run `Zendia/Meta/zendia.py check-engine --full`: it checks that pages still survive protected media and
extensions that read their style sheets.
