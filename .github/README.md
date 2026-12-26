<div align="center">

<img src="../Zendia/Base/res/brand/zendia-256.png" width="112" alt="Zendia's logo: a disc resting in a glass bowl">

# Zendia

**Browse with your mouse, your vim keys, or an AI agent beside you.**

A Liquid Glass browser for Linux and Windows, on
[Ladybird](https://github.com/LadybirdBrowser/ladybird)'s independent engine.

[![Latest release](https://img.shields.io/github/v/release/Planckify-Labs/zendia-desktop?style=flat-square&color=b99bff&label=release)](https://github.com/Planckify-Labs/zendia-desktop/releases/latest)
[![Linux and Windows](https://img.shields.io/badge/runs%20on-Linux%20%C2%B7%20Windows-ff9ad5?style=flat-square)](#get-zendia)
[![BSD 2-Clause](https://img.shields.io/badge/license-BSD%202--Clause-82aaff?style=flat-square)](#license)

**[Download](#get-zendia)** &nbsp;·&nbsp; [Memory](#all-that-glass-light-on-memory) &nbsp;·&nbsp;
[Profiles](#profiles-each-a-browser-of-its-own) &nbsp;·&nbsp;
[Vim mode](#zendia-vim-mode) &nbsp;·&nbsp; [Agents](#agents-that-work-beside-you) &nbsp;·&nbsp;
[Web chat](#no-ai-subscription-use-web-chat) &nbsp;·&nbsp;
[Downloads](#downloads-that-dont-need-another-app) &nbsp;·&nbsp; [Privacy](#privacy-and-extensions) &nbsp;·&nbsp;
[The code](#the-code)

<br>

<img src="../Zendia/Documentation/Images/hero.webp" alt="Four Zendia windows stacked over a valley at dawn. Each is a profile with its own colour: green for School, amber for Studio, blue for Work and violet for Personal, whose glass start page lets the others show through.">

<sub>Four profiles, four colours. The windows are glass, so whatever is behind them comes through.</sub>

</div>

<br>

> [!NOTE]
> Zendia is young, and so is its engine ([where it stands](#where-it-stands)). Some websites don't work yet, and it
> can crash. When that happens, Zendia can fill in a report for you, which you read before you post it.

## All that glass, light on memory

<table>
<tr>
<td align="center" width="33%"><h3>129.5 MB</h3><b>Zendia</b></td>
<td align="center" width="33%"><h3>1,012 MB</h3>Dia</td>
<td align="center" width="33%"><h3>1,201 MB</h3>Zen</td>
</tr>
<tr>
<td colspan="3"><img src="../Zendia/Documentation/Images/memory-youtube.webp" alt="YouTube open in Zendia on Windows, with Task Manager in front of it: zendia, 21 processes, 129.5 MB of memory and 0.2% of the processor"></td>
</tr>
</table>

<sub>From Windows Task Manager. Zendia with YouTube open, on 25 December 2026; Dia and Zen on 16 December, with other
tabs open. Your numbers will vary.</sub>

## Get Zendia

<div align="center">

<img src="../Zendia/Documentation/Images/setup.webp" alt="The Windows setup: a glass tile with a disc over a bowl. The disc is pressed, sinks into the bowl as the files are copied, and turns into Zendia's logo.">

<sub>The whole Windows setup. Press the disc and it sinks into the bowl as Zendia installs. Lift it out to stop.</sub>

</div>

There are no pages to click through and no Finish button. When the disc has settled, the tile grows into Zendia's
window.

| System | Download | Then |
| --- | --- | --- |
| **Windows** 10 and 11 | [`Zendia-…-setup.exe`][latest] | Open it. It isn't signed yet, so Windows may warn you: choose **More info**, then **Run anyway**. |
| **Linux**: Ubuntu 22.04, or any as new as that | [`Zendia-….AppImage`][latest] | Make it executable (`chmod +x`) and open it. |
| **Linux**, without AppImage | [`zendia-…-linux-x86_64.tar.gz`][latest] | Unpack it and run `zendia/zendia`. |

Zendia needs a 64-bit Intel or AMD processor with SSE4.2, which nearly all have since 2013. It looks for new versions by
itself.

[latest]: https://github.com/Planckify-Labs/zendia-desktop/releases/latest

### The first minute

You start with one drop of glass. Press it, name your first space, then drag the sun to choose its colours.

<table>
<tr>
<td width="33%"><img src="../Zendia/Documentation/Images/welcome-1.webp" alt="The welcome: a drop of glass in front of the rising sun"></td>
<td width="33%"><img src="../Zendia/Documentation/Images/welcome-2.webp" alt="Naming the first space"></td>
<td width="33%"><img src="../Zendia/Documentation/Images/welcome-3.webp" alt="Dragging the sun turns the valley blue"></td>
</tr>
</table>

### Bring your things, or sync them

Both are optional. Zendia works without an account.

- **Sign in with the Firefox account you already have.** Your bookmarks, history, passwords, open tabs, add-ons and
  settings then stay the same on your devices. They are encrypted on your computer before they leave it.
- **Import from another browser.** Zendia finds Firefox, Chrome, Edge, Brave, Opera, Vivaldi, Arc and Zen on your
  computer and brings over bookmarks, history and saved passwords. From Arc and Zen, your spaces come too. On
  Windows, some browsers lock their passwords; Zendia then tells you to export them to a file.

<img src="../Zendia/Documentation/Images/sync.webp" alt="Sync in Settings, with a button to sign in and what is kept the same on all your devices">

## Glass, in your colours

Panels, menus and the sidebar bend and frost what lies behind them, and their text stays readable over any wallpaper.
Every space has its own colours: put up to three on the wheel, then set their strength and add a texture. If you'd like
less glass, there are settings for transparency, contrast and motion.

<img src="../Zendia/Documentation/Images/colours.webp" alt="The colour wheel of a space, with two colours on it, presets, textures and a strength slider">

## Profiles, each a browser of its own

A profile has its own windows, tabs, history, logins, extensions and settings, and shares nothing until you ask for a
copy. Making one takes a name and Enter. Each gets a small pixel character and a colour, so you can tell whose window
you're in.

<table>
<tr>
<td width="50%"><img src="../Zendia/Documentation/Images/picker.webp" alt="Pick a profile: a glass tile over a valley at night, with five profiles in a row"></td>
<td width="50%"><img src="../Zendia/Documentation/Images/profiles.webp" alt="The Profiles panel over a page, with Personal, Work, Studio and School"></td>
</tr>
<tr>
<td align="center"><sub>Choose one before the first window, if you turn that on</sub></td>
<td align="center"><sub>Or switch from the sidebar</sub></td>
</tr>
</table>

## Zendia Vim Mode

> I really love vim. I used it for years and wrote a million lines of code in it. But in the age of AI, I started to
> feel there was no point in writing code by hand anymore, or in using vim for it. So I thought: how about bringing
> all the vim keymaps to the browser, and controlling all of it from the keyboard? That's where the idea for Zendia
> Vim Mode comes from.

<img src="../Zendia/Documentation/Images/vim.webp" alt="Vim mode at work: every link gets a label, two letters open one, Space shows the list of keys, and a second page opens beside the first and scrolls">

Turn it on in Settings. It drives tabs, panels, splits and the pages themselves. A few keys to start with:

<table>
<tr><td><kbd>j</kbd> <kbd>k</kbd>, <kbd>Ctrl</kbd> <kbd>d</kbd> <kbd>Ctrl</kbd> <kbd>u</kbd></td><td>Scroll a little, or half a page</td></tr>
<tr><td><kbd>g</kbd> <kbd>g</kbd> <kbd>G</kbd></td><td>Go to the top or the bottom</td></tr>
<tr><td><kbd>s</kbd></td><td>Label every link, button and field, then type a label to go there</td></tr>
<tr><td><kbd>J</kbd> <kbd>K</kbd></td><td>Next or previous tab</td></tr>
<tr><td><kbd>u</kbd></td><td>Reopen the tab you closed</td></tr>
<tr><td><kbd>/</kbd>, <kbd>n</kbd> <kbd>N</kbd></td><td>Find in the page, then the next or previous match</td></tr>
<tr><td><kbd>v</kbd>, <kbd>y</kbd></td><td>Select text and copy it</td></tr>
<tr><td><kbd>y</kbd> <kbd>y</kbd></td><td>Copy the page's address</td></tr>
<tr><td><kbd>Space</kbd> <kbd>&#124;</kbd> or <kbd>Space</kbd> <kbd>-</kbd></td><td>Split the window to the right or below</td></tr>
<tr><td><kbd>Ctrl</kbd> <kbd>h</kbd> <kbd>j</kbd> <kbd>k</kbd> <kbd>l</kbd></td><td>Move between the panes</td></tr>
</table>

You don't have to remember the rest: press <kbd>Space</kbd> and wait, and Zendia lists what can follow. Pip, in the
corner, shows which mode you're in.

## Agents that work beside you

Zendia works with the agents you already have: **Claude Code, Codex, Cursor, Antigravity, OpenCode** and **Kiro**. They
can read the page, click, type and move between pages, and they ask before anything you have to allow.

<img src="../Zendia/Documentation/Images/agent.webp" alt="An agent answers in a glass panel floating over a Wikipedia article, and a glow surrounds the page while it works. Beside it, the Agents panel lists one agent that needs permission, one working, one finished and one idle.">

- **See when one is at work.** A glow surrounds the page for as long as an agent is using it.
- **Point at tabs.** Type `@`, or drag tabs onto the panel, and the agent works on those.
- **Run several at once.** The Agents panel shows who needs you, who is working and who is done. Two agents never act in
  the same tab.
- **Make the answers yours.** Write instructions once, attach files if you like, and agents follow them from then on.

### No AI subscription? Use web chat

You don't have to pay for an AI to get help from one. Web chat opens ChatGPT, Claude, Gemini, Kimi, Grok, DeepSeek,
Perplexity or Copilot in a panel beside the page. Each site has its own limits, and some ask you to sign in.

It's made for reading. When an article has a word you don't know, or a language you don't speak, select it and ask.

<img src="../Zendia/Documentation/Images/webchat.webp" alt="A phrase about geology is selected in a Wikipedia article, and ChatGPT explains it in plain words in the panel beside it, without signing in">

<table>
<tr>
<td width="50%"><img src="../Zendia/Documentation/Images/webchat-ask.webp" alt="The menu on selected text: explain, summarize, translate, fact-check or ask something else, with a choice of chat sites"></td>
<td width="50%"><img src="../Zendia/Documentation/Images/webchat-drop.webp" alt="A picture dragged from the page over the panel, which offers to describe it, extract its text or translate it"></td>
</tr>
<tr>
<td align="center"><sub>Explain, summarize, translate or fact-check what you selected</sub></td>
<td align="center"><sub>Or drag a picture from the page onto the panel. Agents take them too.</sub></td>
</tr>
</table>

## Spaces, folders and split views

Tabs live in a sidebar, sorted into spaces and folders, with the sites you use most pinned at the top. Drag tabs
together to see pages side by side, stacked or in a grid. Links can go to the right space by rules you write, and Glance
opens one over the page you're on.

<img src="../Zendia/Documentation/Images/split.webp" alt="Two pages side by side in one window, with their tabs joined in the sidebar">

## Put the bars where you like

Three layouts, on the left or the right, and a compact mode for when you only want the page. Switch in Settings.

<table>
<tr>
<td width="50%"><img src="../Zendia/Documentation/Images/layout-single.webp" alt="Only Sidebar: the address bar, pinned sites and tabs all sit in one sidebar on the left"></td>
<td width="50%"><img src="../Zendia/Documentation/Images/layout-toolbar.webp" alt="Sidebar and Top Toolbar: the address bar runs along the top, with the tab sidebar on the right"></td>
</tr>
<tr>
<td align="center"><sub><b>Only sidebar:</b> everything in one column</sub></td>
<td align="center"><sub><b>Top toolbar:</b> the address bar on top, here with tabs on the right</sub></td>
</tr>
<tr>
<td width="50%"><img src="../Zendia/Documentation/Images/layout-collapsed.webp" alt="Collapsed Sidebar: a narrow strip of icons, with the address bar along the top"></td>
<td width="50%"><img src="../Zendia/Documentation/Images/layout-compact.webp" alt="Compact mode: the page fills the whole window, with no bars at all"></td>
</tr>
<tr>
<td align="center"><sub><b>Collapsed:</b> only the icons, more room for the page</sub></td>
<td align="center"><sub><b>Compact:</b> only the page, until you point at the edge</sub></td>
</tr>
</table>

## One bar for every command

The usual shortcuts work from the start, and <kbd>Ctrl</kbd> <kbd>K</kbd> opens a bar that finds everything else.

<img src="../Zendia/Documentation/Images/command-bar.webp" alt="The command bar on glass, showing the actions that match “sp”">

## Downloads that don't need another app

Large files arrive in several parts at once, and they pause, resume and queue. Point at a video on any site
[yt-dlp](https://github.com/yt-dlp/yt-dlp) knows, and a button offers it in the quality you want.

<img src="../Zendia/Documentation/Images/downloads.webp" alt="Downloads in the library, and the video sheet with qualities from 480p to 4K, subtitles, trimming and format">

- **Videos and sound**, with subtitles, chapters and trimming. Whole playlists too.
- **Torrents and magnet links**, down to single files.
- **Archives**, unpacked when they're done.
- **From elsewhere:** a [command line](../Zendia/Documentation/Automation.md), your agents, programs that speak aria2,
  and [debrid accounts](../Zendia/Documentation/Accounts.md).

## Privacy and extensions

**No telemetry, no analytics and no Zendia account.** Your history, tabs and passwords stay on your computer, unless you
turn on sync. [The privacy page](../Zendia/Documentation/Privacy.md) lists everything Zendia contacts and how to stop
it.

**Extensions** come from the Chrome Web Store and Firefox Add-ons, through
[cgx-webext](https://github.com/Planckify-Labs/cgx-webext). Zendia installs uBlock Origin on its first start, and you
choose [which sites each extension may run on](../Zendia/Documentation/ExtensionSites.md).

<table>
<tr>
<td width="50%"><img src="../Zendia/Documentation/Images/ublock.webp" alt="uBlock Origin's panel in Zendia, with 8 requests blocked on the page"></td>
<td width="50%"><img src="../Zendia/Documentation/Images/extension-sites.webp" alt="An extension's menu: always run on this website, only when clicked, never, or choose websites"></td>
</tr>
<tr>
<td align="center"><sub>uBlock Origin at work</sub></td>
<td align="center"><sub>Always, only when clicked, or never on this website</sub></td>
</tr>
</table>

## And the rest

<table>
<tr><td><b>Passwords</b></td><td>Saved and filled in, with passkeys, a password generator and alerts about breached sites</td></tr>
<tr><td><b>Safer connections</b></td><td>DNS over HTTPS, an HTTPS-only mode and Global Privacy Control</td></tr>
<tr><td><b>Media</b></td><td>Controls in the sidebar for whatever is playing, and Picture-in-Picture</td></tr>
<tr><td><b>Reading</b></td><td>Reader View, with your choice of type and colours, and read aloud</td></tr>
<tr><td><b>Capturing</b></td><td>Screenshots of a page or part of it, and printing</td></tr>
<tr><td><b>Library</b></td><td>Downloads, media, history, bookmarks, passwords and spaces in one place</td></tr>
<tr><td><b>Room for the page</b></td><td>Compact mode hides the sidebar until you need it</td></tr>
<tr><td><b>For developers</b></td><td>Inspector, console, debugger, network, storage and style editor</td></tr>
</table>

## Where it stands

Zendia is an early version. We opened these with 0.2.2 on 25 December 2026: Wikipedia, GitHub, Reddit, Google Maps,
MDN, BBC, and the home pages of YouTube, Discord and Figma. ChatGPT works in the web chat panel.

What to expect for now:

- **Heavy websites can be slow to open**, and some don't work.
- **Many open tabs use as much memory as in Chrome.** With 10 websites open, both needed about 1.3 GB, and Zen about
  1 GB.
- **Some websites ask you to prove you're human** before they let you in.
- **Reader View can take a while** on a long article, and may pick up a website's menu along with the text.
- **There is no page translation of its own yet.** Ask an agent or a web chat to translate instead.
- **There is no version for macOS, ARM processors or phones.**

## Reporting a problem

[Open an issue](https://github.com/Planckify-Labs/zendia-desktop/issues). Issues are public, so leave out anything
private. Please report problems here and not to Ladybird, even if a page looks wrong: Zendia changes parts of the
engine.

## The code

This repository is a fork of Ladybird. All of Zendia's own code is in [`Zendia/`](../Zendia), and its window is drawn
with [Freya](https://github.com/freya-rs/freya). Everything else is Ladybird's, which we merge regularly and change only
in the places [`Zendia/FORK.md`](../Zendia/FORK.md) lists. The `README.md` at the root is Ladybird's own, kept as it is
so that merges stay clean.

- [`Zendia/README.md`](../Zendia/README.md): what is where, and how to build and run Zendia.
- [`Zendia/Documentation/Architecture.md`](../Zendia/Documentation/Architecture.md): the design.
- [`Zendia/CONTRIBUTING.md`](../Zendia/CONTRIBUTING.md): how to contribute.

## License

Zendia's own code, in `Zendia/`, is under the BSD 2-Clause license in [`Zendia/LICENSE`](../Zendia/LICENSE). Ladybird
is under the same license, in [`LICENSE`](../LICENSE). Third-party code keeps its own license. Zendia is not
affiliated with or endorsed by the Ladybird project.
