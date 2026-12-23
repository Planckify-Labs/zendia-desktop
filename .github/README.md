# Zendia

Zendia is a web browser for Linux and Windows. It is built on [Ladybird](https://github.com/LadybirdBrowser/ladybird),
the independent browser engine, with a window of its own written in Rust with
[Freya](https://github.com/freya-rs/freya).

**[Download Zendia](https://github.com/Planckify-Labs/zendia-desktop/releases/latest)**

> [!NOTE]
> Zendia is young, and so is its engine. Some websites don't work yet, and it can crash. When that happens, Zendia can
> fill in a report for you, which you read before you post it.

## What it does

- **Spaces and split views.** Tabs live in a sidebar, sorted into spaces, and several pages fit side by side.
- **The keyboard.** The usual shortcuts work from the start. An optional vim mode drives tabs, panels and pages.
- **Extensions** from the Chrome Web Store and Firefox Add-ons, through
  [cgx-webext](https://github.com/Planckify-Labs/cgx-webext). Zendia installs uBlock Origin on its first start.
- **Downloads.** Large files in several parts at once, torrents, archives, and videos from the many sites
  [yt-dlp](https://github.com/yt-dlp/yt-dlp) knows.
- **Agents.** Claude Code, Codex and other agents you have installed can read pages and work in the browser with you.
- **Your things.** Import from the browser you use now, and sync with a Mozilla account.
- **Privacy.** No telemetry, no analytics and no Zendia account. [The privacy page](../Zendia/Documentation/Privacy.md)
  lists everything Zendia contacts.

## Installing

| System | File to download | Then |
| --- | --- | --- |
| Windows 10 and 11 | `Zendia-…-setup.exe` | Open it. |
| Linux: Ubuntu 22.04, or any as new as that | `Zendia-….AppImage` | Make it executable (`chmod +x`) and open it. |
| Linux, without AppImage | `zendia-…-linux-x86_64.tar.gz` | Unpack it and run `zendia/zendia`. |

Zendia needs a 64-bit Intel or AMD processor with SSE4.2, which nearly all have since 2013. It looks for new versions
by itself.

## Reporting a problem

[Open an issue](https://github.com/Planckify-Labs/zendia-desktop/issues). Issues are public, so leave out anything
private. Please report problems here and not to Ladybird, even if a page looks wrong: Zendia changes parts of the
engine.

## The code

This repository is a fork of Ladybird. All of Zendia's own code is in [`Zendia/`](../Zendia). Everything else is
Ladybird's, which we merge regularly and change only in the places [`Zendia/FORK.md`](../Zendia/FORK.md) lists. The
`README.md` at the root is Ladybird's own, kept as it is so that merges stay clean.

- [`Zendia/README.md`](../Zendia/README.md): what is where, and how to build and run Zendia.
- [`Zendia/Documentation/Architecture.md`](../Zendia/Documentation/Architecture.md): the design.
- [`Zendia/CONTRIBUTING.md`](../Zendia/CONTRIBUTING.md): how to contribute.

## License

Zendia's own code, in `Zendia/`, is under the BSD 2-Clause license in [`Zendia/LICENSE`](../Zendia/LICENSE). Ladybird
is under the same license, in [`LICENSE`](../LICENSE). Third-party code keeps its own license. Zendia is not
affiliated with or endorsed by the Ladybird project.
