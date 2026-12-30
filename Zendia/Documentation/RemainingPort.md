# What is left to port from the old Zendia

This is the list of everything the old Zendia (the Zen and Firefox fork in `~/zendia`) could do that this Zendia
cannot do yet. It also lists the Ladybird features that the Freya UI has not picked up. It was checked on 2026-12-06
against `dev` at `ae16c16ee34`. **Updated 2026-12-10 against `a3238b894df`:** almost all of it is ported. What is
still missing is in [What is left](#what-is-left); each section below opens with what was ported, and the rows of
its table describe the state on 2026-12-06.

**Compare functionality, not UI (user, 2026-12-06).** Zendia has its own Liquid Glass design and animation physics
(`LiquidGlassPort.md`, `LiquidGlassMotion.md`, `IconGuide.md`). The old Zendia is the reference for **what a feature
does**: what triggers it, what it acts on, its rules, limits, timings that change behaviour (a 1 s confirm, a 500 ms
reveal), defaults and texts. It is **not** the reference for how anything looks or moves: layout, sizes, colours,
icons, drag images and animations follow Zendia's design. Where this document quotes the old fork's visuals (an
arrow's size, cards sliding, notes floating), read them as a description of what was there, not as a spec to copy.
Every "check live" step means: run the old and new Zendia side by side and compare that the same actions give the
same results, not that they look alike.

**A port never costs an existing Zendia feature (user, 2026-12-09).** New entries go into Zendia's existing places
(submenus, the library, Settings), not where Firefox put them, and every surface a port touches keeps its toggles,
keys, hover and press feedback. The app menu stays short enough not to scroll (a unit test checks it: Vim mode and
Settings stay in view). Hand-built clickables take the kit's feedback: `ListRow`, `IconButton`, `KitChip`, or
`Pressable` around a custom control (hover wash, pressed tint, glass press lift).

**Match what the user gets, not how the old fork built it.** The old Zendia got most of these features from Firefox
and Zen, and their internal design does not fit this browser. Here the old fork is the specification: what a feature
does, what the user sees, its timings and its defaults. Each feature is then built the Zendia way
(`Architecture.md`): the engine exposes the web API, the Hub carries the request, the browser core owns the state and
the commands, Freya draws the surface, and choices persist in the profile. Each section says both: what the old
Zendia did, and what to build here.

Where the old fork's behaviour comes from: the Zendia and Zen sources in `~/zendia/src` (with their patches to
Firefox), and Firefox 160's own front end, read from the installed release
(`~/.local/opt/zendia/zendia/omni.ja` and `browser/omni.ja`: modules, default prefs and dialogs). The old fork's build
tree is gone, so the release is the reference for Firefox's part.

Other documents already track some areas in detail. This one points to them instead of repeating them:

| Area | Tracked in |
| --- | --- |
| Vim keys, modes, jump labels, text objects, yank, explorer, library keys | `VimParity.md` |
| Site panel (identity button) | `SitePanelParity.md` |
| Downloads, video grabbing, torrents | `Downloads.md`, `Video.md`, `DownloadsBriefs/` |
| UI surfaces of the first port (phases 0 to 13) | `FreyaUIPort.md` |

## How this was checked

- Every module of the old fork was matched against the new code: `src/zen/zendia/*` (actors, agent, captcha, config,
  core, plugins, ublock, ui, webchat) and Zen's own `src/zen/*` (boosts, common, compact-mode, downloads,
  drag-and-drop, folders, glance, kbs, library, live-folders, media, migration, mods, sessionstore, share,
  space-routing, spaces, split-view, sync, tabs, urlbar, welcome, window-drag).
- Every stub log in `Libraries/BrowserCore` (`zendia: stub ...`, "not connected yet", "not wired yet") was collected.
- Every command name used by the built-in menus (`menus.rs`) was checked against the command parser. A name that no
  parser knows becomes `Command::Custom`. The stub then logs "does not handle command" and nothing happens.
- Every Hub message was compared with `Libraries/HubProtocol/messages.txt`, the list of messages Freya sends and
  handles. A Hub request that Freya does not handle is silently dropped, so the page waits for an answer that never
  comes.
- Upstream's Qt UI (`UI/Qt/*`, its `ActionID` list and its debug menu) was used as the reference for Ladybird
  features. **Zendia builds only the Freya UI.** Qt comes with upstream Ladybird and is not built or used here;
  where this document names a Qt file, it is only to show how upstream answers the engine, and the work is always
  done in Freya.
- All 277 of the old fork's patches to Firefox (`~/zendia/src/**/*.patch`) and its pref files (`~/zendia/prefs/*`)
  were swept for behaviour, not only look.
- A probe page tested 50 web APIs in both browsers, headless on Linux: the old Zendia release (Firefox 160) and
  Ladybird's engine (`Build/release/bin/Ladybird --headless=manual`). The results are in
  [Web APIs](#web-apis).

## Excluded

- **Boosts** (user, 2026-12-06): Zen's site restyling (`~/zendia/src/zen/boosts/*`: colour filters, fonts, per-site CSS,
  zapping elements, sharing). `site.edit_style`, a stub that did nothing, was removed on 2026-12-11. The site panel already leaves the Boosts button out (`SitePanelParity.md`).

Deferred by the user, still listed: **UI translations**. English only for now (user, 2026-12-06); the old fork
shipped 45 locales (`~/zendia/locales`).

Everything else is in this document, including features the old fork had switched off (see
[Firefox's AI features](#firefoxs-ai-features)).

## What is left

As of 2026-12-11. Everything else in this document is ported on Linux. The live suites in `.rport/run-all-live.sh`
under `.rport/qa-ublock` (31) all pass. **30 older suites are gone**: they were untracked files in the `ladybird-rp-*`
worktrees removed on 2026-12-10 (import, notifications and location, developer tools, fullscreen, gestures, media
and PiP on quit, windows, web chat, translation, IME, accessibility, Reader View, profiles, the updater, packaging,
web chat drops, drag and drop, and their gallery click tests). The runner reports them as missing; their features
are unchanged since they last passed, but they have no live check until those suites are written again. Written again
so far (2026-12-11): windows and page fullscreen (`qa_windows_fullscreen.py`), Reader View (`qa_reader.py`), web
notifications (`qa_notifications.py`), the sidebar's media card (`qa_media_card.py`) and developer tools
(`qa_devtools.py`: the DevTools server greets a client, View Source, Task Manager).

**Upstream Ladybird merged on 2026-12-10** (`merge/upstream-2026-12-10`, about 3,300 commits): pointer lock is now
upstream's (Zendia's seam dropped, Zendia answers `view_pointer_lock_change` and sends `locked_pointer_movement`);
upstream added passkeys and security keys (`view_request_security_key_prompt`, `view_request_pin`,
`view_request_passkey_choice`, `view_show_passkey_message`) and a camera process with camera capture
(`capture_request_authorization`, `UsingCamera`). Zendia draws the passkey prompts (2026-12-10, below). Wheel events that scrolled nothing now say so (`NothingToScroll`). The Highlight All find option is gone
upstream (a find always shows every match). Helper processes are named `ladybird-*` (the Hub is `ladybird-hub`).

**Closed on 2026-12-11** (engine seams in `FORK.md`): per-tab media sessions (each card shows and controls its own
tab's Media Session), the Hub's teardown with picture-in-picture open (PiP's user activation was already done by the
`#activation` world), and popup windows (a page's `window.open` with features gets a popup window that its page can
move and resize). Live suites: `qa_media_sessions.py`, `qa_quit_with_pip.py`, `qa_popup_windows.py`. Also on that day,
from a user report: restored tabs no longer look unloaded. Only a tab the user unloads fades, and only its icon, as
Firefox's `fadeOutExplicitlyUnloadedTabs`; the session keeps each tab's favicon, so a restored tab shows its site's icon
before it loads (`qa_tab_restore_look.py`).

**Closed on 2026-12-12** (engine seams in `FORK.md`; live suites in `.rport/qa-ublock`):

- **Web APIs:** document picture-in-picture (`qa_document_pip.py`), keyboard lock (`qa_keyboard_lock.py`), screen
  sharing with the sidebar's Stop (`qa_screen_share.py`), service worker push and notifications (`qa_push.py`), and
  encrypted media with Clear Key through Media Source Extensions and plain playback (`qa_eme.py`, `TestCENC`).
  Widevine DRM was ported on 2026-12-14 (`Widevine.md`, `FORK.md`, `TestCdmHost`, `.rport/qa-harness/qa_widevine.py`).
- **Gamepads:** the Gamepad API from gilrs (`qa_gamepad.py`, a uinput pad).
- **Pages:** dragging selected text out of a page, with `dragstart` at the Text node (`qa_text_drag.py`), and
  `app_open_navigation_in_new_tab` / `_window`, POST bodies included (`qa_new_tab_navigations.py`).
- **Camera:** the device chosen in the camera and microphone prompt goes with the answer
  (`ViewDidChoosePermissionPromptDevice`). A real camera is not checked here.
- **Touchpad:** a wheel gesture the compositor leaves to the UI (`NothingToScroll`, upstream since the 2026-12-10
  merge) now settles a sideways swipe at once, with no wait for the page probe. Pinch on X11 comes from XInput 2.4
  gesture events (`ui/page/x11_pinch.rs`). Neither can be checked under Xvfb, which has no touchpad.
- **Containers:** a space's container ("Profile", shown again in the space form) is a persistent browsing session
  of its own in the engine, with its own cookies, storage, IndexedDB, HSTS, service workers and permissions. New,
  restored and navigation tabs open in their space's container; the session keeps each space's container
  (`qa_containers.py`, which checks isolation both ways, the stores on disk, and a restart).
- **Plugins (removed 2026-12-23, `Architecture.md`, "Open decisions"):** PluginHost ran each plugin's Luau script in its sandbox, with the capabilities its manifest declares
  (`qa_plugins.py`).

**Closed on 2026-12-15** (engine seams in `FORK.md`):

- **Engine Web APIs & network seams:** HTTP 407 proxy authentication (`LibFetch` + `BrowserCore/src/http_auth.rs` + Freya proxy-auth dialog), Screen Wake Lock JS API (`navigator.wakeLock.request('screen')` / `WakeLockSentinel` + automatic release on visibility change), Persistent Storage (`navigator.storage.persist()` / `persisted()` with permission prompt & persistence), `PasswordCredential` (`navigator.credentials.{create,get,store,preventSilentAccess}` wired to Zendia's password store), and Web Push gaps (`PushSubscriptionChangeEvent` + service worker notification icon fetch).
- **Mozilla XPI cryptographic signature verification:** `Services/ExtensionServer/src/xpi_verify.rs` verifies JAR `META-INF/manifest.mf` SHA-256/SHA-1 digests, `META-INF/mozilla.sf`, PKCS#7/CMS `SignedData` signatures (`META-INF/mozilla.rsa`), certificate chains, and Subject CN matching against the AMO add-on ID.
- **Native docked Developer Tools:** full 7-panel Liquid Glass docked DevTools pane (`ui/devtools/dock/`, `devtools_client.rs`) matching Firefox DevTools' workflow: Element Picker (`WalkerActor.pick`), Inspector (syntax-colored DOM tree, breadcrumbs, live Outer HTML/attribute/child/duplicate/delete editing, applied CSS + live `element.style` editor, searchable Computed styles, Box Model + Flexbox/Grid highlighters, Used Fonts), Console (severity/text filters, Persist Logs, expandable `ObjectActor` trees, stack traces, REPL with `Up`/`Down` history and `Tab` autocomplete, Split Console drawer on `Esc`), Debugger (`ThreadActor`, `SourceActor`, `BreakpointListActor`, pause/resume/step, Call Stack, Scopes), Network (category pills, waterfall bars, Headers/Request/Response/Timings, JSON pretty-print, Copy as cURL), Style Editor (`StyleSheetsActor`), Storage (Cookies/Local/Session/IndexedDB add/delete/clear/drill-down), and Accessibility (`AccessibilityActor` tree + DOM jump), dockable at Bottom, Right, or Left with resize handle; external Firefox DevTools attach remains available.
- **Multi-account Web Chat:** container-backed accounts (`webchat-*` Hub containers) with `WebChatAccountSelect/Add/Remove/SetSameAsBrowser` commands and "Same as regular browsing" toggle.
- **Site Panel parity (`SP-15`, `SP-21`, `SP-61`):** live in-use rows for camera, microphone, screen sharing, and geolocation, plus engine permission enforcement for camera and persistent storage.
- **Print improvements:** closed shadow root capture in `automation_world.js` and invisible searchable PDF text layer in `BrowserCore/src/print.rs`.
- **Liquid Glass settings:** Look & Feel settings UI (`glass.tinting`, `glass.adaptive`, `glass.reduce_transparency`, `glass.increase_contrast`, `glass.reduce_motion`) wired to every OS window via `use_browser_glass_appearance`, preserving the existing Liquid Glass rendering defaults unchanged.

**Zendia work, deferred / external dependencies:**

| Item | Section |
| --- | --- |
| Sync phase 2: pairing by QR code (protocol notes in `SyncPairing.md`; requires Mozilla OAuth client registration and a real phone/FxA account). Push is done (2026-12-12: `qa_sync_push.py`) | [Firefox account and sync](#firefox-account-and-sync) |
| UI translations (deferred by user: English only for now) | [Excluded](#excluded) |

- **Other platforms (2026-12-15):** macOS and Windows backends and cross-platform porting are implemented across the workspace:
  - **Cross-platform IPC & Hub transport** (`Libraries/Service`, `Libraries/HubProtocol`, all `Services/*`): `zendia_service::IpcStream` (Unix sockets on Unix; token-authenticated localhost TCP with `TCP_NODELAY` on Windows), `HubProtocol` over `libipc_rust::transport::Transport` (`TransportWindows` + `INHERITED_HANDLES=ipc:overlapped:<handle>` on Windows, `OwnedDescriptor` + `copy_payload_from_section`), and Windows `MapViewOfFile` frame/theme mapping in `UI/Freya`.
  - **DownloadEngine & DownloadHelpers on Windows:** `GetDiskFreeSpaceExW` disk preflight, `:Zone.Identifier` NTFS Mark-of-the-Web ADS, `ERROR_DISK_FULL` mapping, and `taskkill /F /T` process-tree cancellation.
  - **BrowserCore Windows OS backends:** Windows Credential Manager (`secrets.rs`), `SetThreadExecutionState` screen wake lock (`wake_lock.rs`), Windows Default Apps registry check + `ms-settings:defaultapps` (`default_browser.rs`), Win32 scheme association & launch (`external_apps.rs`), WinRT toast notifications + macOS `osascript` notifications (`notifications.rs`), and Windows/macOS power actions & completion sound (`desktop.rs`).
  - **C++ Widevine CdmServer (`Services/CdmServer/CdmHost.cpp`):** `#if defined(AK_OS_WINDOWS)` `LoadLibraryA`/`GetProcAddress`/`FreeLibrary` support alongside `SandboxStub.cpp`.
  - **Blurred window backdrop** (`Vendor/freya-winit/src/backdrop.rs`): macOS `NSVisualEffectView` (`UnderWindowBackground`) and Windows 11 DWM Mica with Acrylic fallback, enabled automatically for transparent glass windows.
  - **macOS Look Up** (`page.look_up`, `BrowserCore/src/desktop.rs`): typed command, context menu wiring, and macOS `dict://` lookup (`every_menu_row_runs_a_known_command` now has zero out-of-scope entries).
  - **Touchpad gestures** (`BrowserCore/src/gestures.rs`, `Vendor/freya-winit/src/macos_gestures.rs`, `UI/Freya/src/ui/page/gestures.rs`): two-finger double tap (`WindowEvent::DoubleTapGesture` → zoom reset) and three-finger vertical swipe up/down (scroll to top/bottom) with macOS `NSEvent` swipe classification and system-swipe override helper.
  - **Drag and drop** (`Vendor/freya-winit/src/macos_dnd.rs`, `windows_dnd.rs`): macOS `NSPasteboard`/`NSDraggingSession` and Windows OLE (`DoDragDrop` with COM `IDropSource`/`IDataObject` vtables, `CF_HDROP`/`CF_HTML`/`CF_UNICODETEXT`) outgoing drag backends wired into `freya-winit`.
  - **Packaging & updater** (`Meta/packaging/macos.py`, `Meta/packaging/windows.py`, `Meta/zendia.py`, `BrowserCore/src/updater.rs`): `package macos` (`.app` bundle, `Info.plist`, hardened-runtime entitlements, optional `codesign`/notarization/`.dmg`, `.tar.gz`), `package windows` (WiX Toolset v4 `.wxs` manifest + `.msi` installer with `MajorUpgrade` and Windows Default Apps registration, optional `signtool` signing), multi-platform `release-feed`, and in-place updater support for `MacOsApp` (atomic bundle swap) and `WindowsInstall` (silent `msiexec /i` upgrade).
  - **Linux Flatpak:** skipped by user decision (2026-12-15: not using Flatpak for now); AppImage + `.tar.gz` + GitHub Releases self-update are working.
  - **Next step on real Windows/macOS hardware:** compile and smoke-test on a native Windows host (MSVC + vcpkg + WiX v4) and macOS host; Windows SMTC media keys and Windows Graphics Capture screen-share hooks remain optional follow-ups behind their existing cross-platform traits.

**Live suites (2026-12-12):** the 30 suites lost with the `ladybird-rp-*` worktrees are rewritten in
`.rport/qa-ublock` (import, windows, web chat, web chat drops, profiles, accessibility over AT-SPI, tab drag and drop,
every gallery section clicked; the gallery sweep found and fixed a crash in the library's downloads section). Not
rewritable under Xvfb: touchpad gestures, IME and translation downloads (below). `run-all-live.sh` runs them all.

**Not checked here:** a real camera, a touchpad (swipes and X11 pinch), a real security key or phone for passkeys, Wayland drag and drop live (unit-checked only), translation model downloads from the network,
a real IBus or Fcitx session, and a real video call.

**Not ported, by decision:** live folders (user, 2026-12-07), Zen mods (user, 2026-12-10), Firefox's AI features (decision 6), Boosts ([Excluded](#excluded)).

## Open decisions

These are the user's to make; everything else in this document can start. Each links to where it is described.

| # | Decision | Recommendation in this document |
| --- | --- | --- |
| 1 | Native developer tools in Freya, beyond upstream's Firefox-client approach ([Developer tools](#developer-tools)) | Upstream's way first; native panels only if wanted later |
| 2 | Several accounts per web chat site ([Web chat Ask](#web-chat-ask), `FreyaUIPort.md`) | One account per site, the browser's own, until the engine has cookie partitions |
| 3 | A Zendia share server, or "Copy link" only ([Services](#services)) | **Decided (2026-12-11): no share server**; sharing copies the real address |
| 4 | Zen mods ([Zen features with no plan](#zen-features-with-no-plan), `FreyaUIPort.md`) | **Decided (user, 2026-12-10): not ported**, neither the mods nor the marketplace |
| 5 | Settings Ladybird's `about:settings` already has (search, privacy, DNS): link to it, or draw natively ([Settings](#settings)) | Draw natively |
| 6 | Firefox's AI features ([Firefox's AI features](#firefoxs-ai-features)) | Don't port; the agent and web chat cover them |
| 7 | Form history on or off by default ([Passwords and autofill](#passwords-and-autofill)) | On, with a switch in Settings → Privacy |

Status (2026-12-15): All open decisions are resolved and ported on Linux: native docked DevTools (`Inspector`, `Console`, `Network`, `Storage`) alongside external Firefox attach (1); multi-account Web Chat via Hub containers (2); no share server (3); Zen mods not ported (4); native Settings (5); no Firefox AI features (6); form history on with a switch (7).

Already decided (user, 2026-12-06): Boosts is excluded; UI translations wait (English
only); Firefox account sign-in reuses Firefox desktop's client first and registers Zendia's own with Mozilla later;
Linux first, Windows next once Linux is good, then macOS, all behind cross-platform interfaces; the user agent stays
as it is; must-have features come first; parity is judged on functionality, never on the old UI.

## Summary

Ordered by how much a user would notice. The gaps are as found on 2026-12-06; the last column says where each
stands on 2026-12-10.

| # | Gap | Where it shows | Section | Status (2026-12-10) |
| --- | --- | --- | --- | --- |
| 1 | Pages cannot show `alert`, `confirm`, `prompt` or "Leave page?" dialogs | Any site that uses them hangs or misbehaves | [Page requests](#page-requests-freya-ignores) | Ported, with the quit and window-close preflight |
| 2 | New Window opens a tab in the same window, and New Private Window does nothing | App menu, Ctrl+N, Ctrl+Shift+P, link menu | [Windows and private browsing](#windows-and-private-browsing) | Ported |
| 3 | File upload does not work (`<input type=file>`), and there are no colour or date pickers | Any upload form | [Page requests](#page-requests-freya-ignores) | Ported |
| 4 | Two-finger swipe left or right on a page doesn't go back or forward, and pinch doesn't zoom | Any page, on a touchpad | [Touchpad gestures](#touchpad-gestures) | Ported. Open: pinch on X11, macOS gestures |
| 5 | Visits are not recorded. History is the stub's sample list | Library History, address bar results | [Profile data](#profile-data) | Ported |
| 6 | No password manager: logins are never saved, filled or generated, and address and card autofill is missing (all on by default in the old Zendia) | Every login form | [Passwords and autofill](#passwords-and-autofill) | Ported, with the HTTP login prompt (2026-12-10) |
| 7 | Ask, Summarize, Explain, Translate and the rest only open the web chat panel. The prompt never reaches the site | Page, tab and selection context menus, vim `<leader>a…` | [Web chat Ask](#web-chat-ask) | Ported, on all 8 built-in sites |
| 8 | No developer tools. "Developer Tools" and "Task Manager" do nothing, and Inspect Element has nothing to open | App menu, context menu | [Developer tools](#developer-tools) | Ported, upstream's way |
| 9 | Print does nothing. Ladybird has no print pipeline | App menu, address bar actions, `Ctrl+P` | [Print and Save Page](#print-and-save-page) | Ported (2026-12-11), with Save Page |
| 10 | Save Page does nothing | App menu, `Ctrl+Shift+Alt+S` | [Print and Save Page](#print-and-save-page) | Ported |
| 11 | Fullscreen is only half there. F11 makes the window fullscreen but keeps the sidebar, toolbar and card. A video's fullscreen button does nothing to the window | Video sites, F11 | [Fullscreen](#fullscreen) | Ported, keyboard lock too (2026-12-12, `qa_keyboard_lock.py`) |
| 12 | No picture-in-picture. The context menu's "Picture in Picture" and the media card's PiP button do nothing | Video sites, sidebar media card | [Picture-in-picture](#picture-in-picture) | Ported |
| 13 | Drag and drop across boundaries is missing: page to agent, page to web chat, page to sidebar, files onto pages and into web chat, and downloads, media or history out to other apps | Agent, web chat, sidebar, library | [Drag and drop](#drag-and-drop) | Ported, plus drop actions, tab and video drops, answers out, image search and uploads to a tab (2026-12-18). Open: macOS and Windows |
| 14 | No Firefox account and no sync: bookmarks, history, passwords, extensions, open tabs, settings and spaces stay on one device. No Send Tab | Settings, sidebar, menus | [Firefox account and sync](#firefox-account-and-sync) | Phase 1 ported. Open: QR pairing, push, own OAuth client |
| 15 | No packaging (install, `.desktop`, Flatpak, AppImage, macOS app, Windows installer) and no updater; macOS and Windows get no blurred window backdrop | Installing, macOS, Windows | [macOS, Windows and packaging](#macos-windows-and-packaging) | Linux ported; release server: GitHub Releases with `update-feed.json` (2026-12-12). Open: macOS, Windows (after Linux, user decision) |
| 16 | Profiles: Zendia's own data ignores `--profile`, so profiles would share it, and there is no profile picker | Startup, `-P` | [Profiles](#profiles) | Ported |
| 17 | Notifications never show. The engine asks, and Freya ignores it | Any site with notifications (mail, chat, calendars) | [Notifications](#notifications) | Ported |
| 18 | The sidebar media card (the controls that appear when you leave a playing tab) never shows for real media. Media keys and the desktop's now-playing widget don't work. Wake lock is not handled | Sidebar, any tab playing audio or video | [Media controls](#media-controls) | Ported, with per-tab media sessions (2026-12-11) |
| 19 | Web APIs the old Zendia had are missing: screen sharing, passkeys, DRM (Netflix, Spotify), the HTTP login prompt, service workers and push, Web Share | Video calls, logins, streaming, web apps | [Web APIs](#web-apis) | Clipboard, wake lock, geolocation, passkeys done. The rest is engine work |
| 20 | No spell checking, page translation, geolocation, IME composition or screen reader support | Text fields, foreign sites | [Platform features](#platform-features) | Ported |
| 21 | Session restore is manual and keeps only URLs. "Continue where you left off" is never read | Startup | [Profile data](#profile-data) | Ported, on by default, with back and forward lists |
| 22 | uBlock is not bundled, and the Shield switch is a stub | Onboarding, settings | [Services](#services) | Ported, private windows too, with each extension's "Run in private windows" switch (2026-12-11) |
| 23 | PluginHost and InputServer are placeholders that exit at once. Sample plugins still show | Settings, Plugins | [Services](#services) | Sample plugins hidden; InputServer shows Running. PluginHost built 2026-12-12, removed 2026-12-23 |
| 24 | Main agent: region capture, the onboarding agent choice and full network capture are not connected | Agent panel, onboarding | [Main agent](#main-agent) | Ported |
| 25 | Ten menu entries have no command behind them | App menu, context menus | [Menu entries with no command](#menu-entries-with-no-command) | 9 of 10 ported. Open: Look Up (macOS) |
| 26 | Zen features with no port plan: live folders, spaces sync, the shortcuts editor, import, default browser, updates, the share service | Various | [Zen features with no plan](#zen-features-with-no-plan) | Import, default browser, shortcuts editor, updates, sync ported. Live folders and Zen mods not ported (decisions). Open: results learner, share service |
| 27 | `about:history`, `about:bookmarks`, `about:downloads` and `about:version` stay blank, because Freya does not answer web UI pages | Internal pages | [Ladybird internal pages](#ladybird-internal-pages) | Ported (they open the Library's sections) |
| 28 | Settings has no Privacy, Search, Passwords, Languages, Startup or Shortcuts groups | Settings window | [Settings](#settings) | Ported, with a home page (2026-12-11) |

## Main agent

> **Ported (2026-12-07):** region capture (with and without vim), the onboarding agent choice from real CLI detection,
> no fake replies when AgentServer is down, and a full network feed through Ladybird's DevTools server — used only while
> the user has DevTools on (it is an unauthenticated local port; the agent never turns it on). Otherwise the agent records
> the page's fetch and XHR from when it starts listening. Since 2026-12-08 the full engine feed works without DevTools
> too: an engine seam (`zendia_watch_network`) has the page report its network events to Zendia directly.

The main agent is mostly ported. `Services/AgentServer` (about 12,000 lines) has CLI detection, harnesses, the loopback
MCP server, the browser tools, the network recorder, the work list loop, CAPTCHA handoff to the user, instructions and
JSONL traces. `UI/Freya/src/agents.rs` spawns it, checks the handshake and answers its `host_call` requests. In the real
window the stub's sample agents and conversations are cleared (`enable_live_modules`), and every agent command goes to
the real service through `current_agent_source()`.

Every tool of the old main toolbox has a counterpart: `browser_action`, `network_fetch`, `network_list`,
`network_read`, `page_act`, `page_extract`, `page_navigate`, `page_observe`, `page_screenshot`, `page_wait`,
`tab_close`, `tab_open`, `tabs_list`, `tab_switch`. So does every vim agent action of the old
`plugins/ZendiaAgent.sys.mjs` (`agent.act`, `ask`, `extract`, `fetch`, `list`, `log`, `model`, `new`, `observe`,
`select`, `stop`, `toggle`, `version`).

What is left:

| Gap | Old fork | Now | What to do |
| --- | --- | --- | --- |
| Region capture | The region picker hands the box to the agent or web chat as a picture (`ZendiaRegionPicker`, `webchat.askRegion`) | `region.capture` stores the rect and logs "agent handoff not connected yet" (`stub/pickers.rs:246`). Freya only closes the picker on `RegionCaptured` | Crop the tab's frame to the rect (the screenshot path in `agents.rs` already encodes frames) and attach it to the agent composer or the web chat Ask |
| Agent choice in onboarding | The agents page sets the default agent | Logs "AgentServer CLI connector not wired yet" (`stub/onboarding.rs:182`) | Send the choice to AgentServer as the default agent and selection |
| Network capture | DevTools' `NetworkObserver` saw every request of the tab: documents, subresources, workers, iframes, with real headers and bodies (`ZendiaAgentNetwork.sys.mjs:298`) | `automation_world.js` wraps `fetch` and `XMLHttpRequest` in the page after `agent_network_start`. It misses navigations, subresources, requests made before the start, workers, service workers and cross-origin frames | Feed the recorder from the engine's own request events (RequestServer through the Hub), the same feed the developer tools' Network view needs |
| Stub replies when the service is gone | — | If AgentServer is not attached, `stub/agent.rs` still answers "Stub response for …, AgentServer is running in stub mode until step 9 lands" | In the real window, show "AgentServer is not running" with Restart instead of a fake answer |
| CAPTCHA summary | `ZendiaCaptchaWatch` and `core/ZendiaCaptcha` find challenges. The agent summarises them | Ported (`BrowserCore/src/captcha.rs`, `agent.summarize_captcha`, `handoff.rs`) | Pictures are drawn anew at up to twice the scale, as the fork's `drawSnapshot` did (`Tests/Captcha/run.py`). As in the fork, the browser ticks the checkbox that opens the challenge, once for a shot, and the user solves what opens. Beyond the fork: a challenge that can be heard has a player under its picture, one whose audio challenge is chosen later gets a card with it, and questions, pictures to click in and pictures to turn that a page draws itself are found too. A piece that is drawn in a canvas (hCaptcha's "Drag the letter") gets a label of its own, by which the keys hold and move it, and the picture's label is on what is drawn, never on the question |

## Web chat Ask

> **Ported (2026-12-07):** Ask works end to end on all 8 built-in sites (ChatGPT, Claude, Gemini, Kimi, Grok, DeepSeek,
> Perplexity, Copilot) and custom sites: the prompt is written into the site's own box, sent, the reply read (two
> identical polls 600 ms apart, the site's buttons and quotes stripped) and put back into the field it came from;
> attachments (region capture, image marks, files), new chat per page, "Ask Every Site" in parallel with unseen dots,
> multi-tab Ask, `send=false` drafts, custom prompts and recent languages. Checked live on local stand-ins for every
> site (23/23). Note: a real uBlock installed in the middle of the run disturbed the panel once; watch it on the real
> sites.

The menus are done: the "Ask ChatGPT" submenus in the page, link, image, selection and tab menus, the site logo
row, the per-target prompts (`menus.rs`), the vim actions (`yank_webchat_actions.rs`) and the panel with its
persistent Hub view per site. The work behind them is not done.

`webchat.ask` (`stub.rs:4792`) sets the active site, stores `webchat_pending_prompt`, opens the panel and shows a toast
"Opened {site}: {prompt}". It logs "Automation World not connected yet". Nothing is typed into the site, and nothing is
sent.

What the old fork did (`webchat/ZendiaWebChatAsk.sys.mjs`, `actors/ZendiaWebChatChild.sys.mjs`,
`webchat/ZendiaWebChatPrompts.sys.mjs`):

| Part | Old fork | Now |
| --- | --- | --- |
| Gather what is asked about | In the tab: the selection and the paragraph it is in, the page text as reader view reads it, an image or a video's current frame, the images on screen labelled for the keys, several tabs, and the field a selection came from | Nothing is gathered. The prompt is only the menu's text |
| Write into the site | Finds the site's message box (by the site's own markup first, then by what the control is called), fills it the way a paste does, attaches images, waits for uploads (send button disabled), sends with the site's own button or Enter | Not done |
| Wait and read the reply | Knows when the site is still writing. Reads the last reply as Markdown without button labels (Copy, Learn more) | Not done |
| Put the reply back | `webchat.putReply` writes the reply into the field the selection came from | Shows the toast "No Web Chat reply to insert" |
| Ask every site | `webchat.ask_all`, "Every Site" entries, `webchat.newChatAll` | `ask_all` and `new_chat_all` do not send anything |
| Ask about tabs, image, region | `webchat.askTabs`, `askImage`, `askRegion` | Only open the panel or the region picker |
| Signed-in sites | `ZendiaWebChatCookies.sys.mjs` copied the browser's cookies into the chat sites so they were signed in | Not needed: chat sites run as ordinary websites with the browser's own cookies, so they are signed in already (`FreyaUIPort.md`, web chat) |
| Accounts | Account menu with several accounts per site | Shows the panel only. Still an open decision in `FreyaUIPort.md` (one account per site until Hub cookie partitions exist) |

What to do: one Automation World module for chat sites, run in the web chat view. It needs four requests: fill the
box, attach files, send, and read the state or last reply. Port the per-site selectors from `ZendiaWebChatChild`. On the
tab side, the gather step uses the requests that already exist (selected text, page text, screenshots). The dictation
port (`UI/Freya/src/dictation.rs`) already drives chat sites through the Automation World with trusted Hub clicks, so
follow how it does that.

## Developer tools

> **Ported (2026-12-07), upstream's way:** DevTools toggle (F12, Ctrl+Shift+I) with the banner and Launch client,
> Ctrl+Shift+J console, Inspect Element from the context menu, the element picker messages, View Source, Task Manager
> window (Shift+Esc, Firefox's `about:processes` key) with End Process, tab performance monitor, compositor layers
> window, the Developer submenu (dumps, debug switches, crash testing, page behaviour switches). Ctrl+Shift+C stays
> Zen's Copy current URL, as in the old Zendia. Native panels (step 2) come later: upstream's way stays first (user,
> 2026-12-10). Code: `BrowserCore/src/devtools.rs`,
> `stub/devtools.rs`, `UI/Freya/src/hub_adapter/devtools.rs`, `ui/devtools/`.

The old fork had Firefox's built-in developer tools: Inspector, Console, Debugger, Network, Style Editor,
Performance, Memory, Storage, Accessibility, Application, Responsive Design Mode, the eyedropper, the Browser Toolbox and
`about:debugging` for extensions. They opened with `F12`, `Ctrl+Shift+I`, `Ctrl+Shift+J`, `Ctrl+Shift+C` and the
context menu's Inspect.

Ladybird has no developer tools UI of its own. It runs a DevTools server that speaks Firefox's remote protocol
(`Libraries/LibDevTools`), and a Firefox opened as the client draws the tools. Upstream's Qt UI (reference only) shows it like this, and Zendia
needs the same in Freya:

| Piece | Upstream | Zendia now |
| --- | --- | --- |
| Turn on | `toggle_devtools_enabled` to the Hub. The Hub answers `app_did_enable_devtools(port)` and `app_did_disable_devtools` | Not sent, not handled. The app menu's "Developer Tools" runs `devtools.toggle`, which no parser knows |
| Banner | `UI/Qt/DevToolsBanner.cpp`: "DevTools is enabled on port N", with "Launch client" and "Disable" | None |
| Open the client | `launch_devtools_client`, which starts Firefox as the client on the active tab (`DevTools::FirefoxClient`) | Not sent |
| Inspect Element | `view_inspect_context_menu_element`. It only reaches the tools when a client is attached (`listen_for_inspect_element_requests`) | Sent (`hub_adapter.rs:2192`), but tools are never on, so nothing happens |
| Element picker | `view_node_picker_hover`, `pick`, `preview`, `cancel`, `view_clear_node_picker` | Not sent |
| View Source | `view_get_source`. The engine opens the source in a new tab | Works through the Hub (new tab via `app_open_view_in_new_tab`). Check it live |
| Task Manager | `ProcessManagerWindow`: `process_snapshots`, `terminate_process` | "Task Manager" runs `task_manager.open`, which no parser knows |
| Tab performance monitor | `PerformanceMonitorWidget`, `view_performance_stats` | None |
| Compositor layers | `CompositorLayersWindow`: `view_compositor_layers_change`, `view_set_compositor_layer_hidden`, `view_set_selected_compositor_layers`, `view_set_hovered_compositor_layer`, `view_show_only_compositor_layers`, `view_show_all_compositor_layers`, `view_reset_compositor_layer_raster_counts` | None |
| Debug dumps | `view_request_page_dumps` and `view_page_dumps`: session history tree, DOM tree, layout tree, stacking context tree, site isolation process tree, display list, style sheets, all resolved styles, CSS errors, cookies, local storage, session storage. Also `view_dump_gc_graph` and `dump_cookies` | None |
| Debug switches | `set_shows_line_box_borders`, `set_shows_caret_hit_test_debug_overlay`, `set_shows_compositor_layers`, `view_debug_request` (collect garbage, report leaked documents) | None |
| Crash testing | `crash_compositor_process`, "Crash Current Page" | None |
| Page behaviour switches | `set_user_agent_string`, `set_navigator_compatibility_mode`, `set_scripting_enabled`, `set_blocks_pop_ups`, `set_preferred_contrast`, `set_preferred_motion` | None |
| Keys | Qt has Inspect in the menu | No `F12`, `Ctrl+Shift+I`, `Ctrl+Shift+J` or `Ctrl+Shift+C` in `standard.toml` |

What to do, in two steps:

1. **Upstream's way, first.** Add the DevTools messages to `messages.txt`. Make "Developer Tools" toggle them. Draw the
   banner in Freya under the toolbar, with "Launch client" and "Disable". Make Inspect Element turn the tools on, open
   the client and then inspect. Add the keys. Add a Task Manager window (a second Freya window, as Settings already is)
   on `process_snapshots` and `terminate_process`. Put the dumps, switches and crash items in a "Developer" submenu of
   the app menu. This brings Ladybird's tools back with little code, but it needs Firefox installed.
2. **Native tools, later and only if wanted.** Draw Elements, Console, Network and Storage in Freya as a docked side
   panel, using LibDevTools' data through the Hub. This is large. It would also give the agent's network recorder a real
   feed (see [Main agent](#main-agent)). This is a decision for the user.

## Print and Save Page

> **Ported (2026-12-07): Save Page As** (`page.save`, Ctrl+Shift+Alt+S as the old fork bound it): the save dialog
> named after the page, then "Web Page, complete" (the page serializes itself through the Automation World,
> `SerializePage`: images, stylesheets, scripts, icons and media point into `<name>_files`, Zendia's own helpers left
> out) or, for a `.txt` name, the page's text. The files are downloads, so the download manager fetches them into the
> folder (`UI/Freya/src/save_page.rs`). Save Link As and Save Image As checked live (download manager, save dialog).
> Fixed on the way: a download into a folder the download server had not admitted yet was started on the server that
> was restarting to admit it, leaving a dead `.zdl.part` and a "name (1)" copy; and the image menu showed "Download
> Image" twice. Files dropped from another application onto a page now reach it (`view_enqueue_drag_event` with
> the files, `Web_DragEvent`; checked live with an XDND drop under Xvfb). Resources inside stylesheets are saved too (2026-12-11), as Firefox saves them: a stylesheet the page can read
> (same site or CORS) is written as a file of its own whose `url()`s and `@import`s point at the saved copies beside
> it, and `<style>` elements and `style` attributes point into the folder (`qa_savepage.py`). A stylesheet of another
> site that does not allow reading is downloaded as it is, so its relative `url()`s do not resolve offline.
>
> **Ported (2026-12-11): Print** (`page.print`, Ctrl+P, the app menu, a page's `window.print()`, the PDF viewer's
> Print button), with no engine change. Ladybird has no paged layout, so Zendia prints a static copy of the page the
> way Firefox prints a static clone: the Automation World serializes it (`SerializeForPrint`: no scripts or event
> handlers, the current form values, canvases as pictures, open shadow roots as declarative shadow DOM with their
> adopted stylesheets, readable stylesheets inlined with absolute URLs), Zendia reads every media query as on paper
> (the media type `print` becomes `all` and `screen` becomes `print`, which the engine does not match:
> `print::media_for_print`), and a hidden view lays the copy out at the paper's printable width. Its backgrounds go
> unless "Print backgrounds" (light text on them is darkened, as Firefox does), it is pictured whole at 2× and cut
> into sheets between lines of text or at `break-before`/`break-after: page`, and the sheets make the preview and
> the PDF (written by Zendia: `print::write_pdf`, headers with the title and address, footers with "N of M" and the
> date). The dialog (`ui/page/print_dialog.rs`, Firefox's): destination (Save to PDF or a CUPS printer from `lpstat`),
> copies, orientation, pages (all, odd, even, current, custom ranges), colour or black and white, and under More
> settings paper size, scale, pages per sheet (laid out as Firefox does), margins (default, minimum, none, custom),
> two-sided (printers), headers and footers, backgrounds, Simplify page (Reader View's) and Print selection only.
> Settings are kept per destination in `<profile>/print.json`. Printers get the PDF through `lp` with the copies,
> paper, sides and colour mode. A PDF tab prints its own pages, a sheet to each (its own print path never reaches the native
> print here).
> Checked live: `qa_print.py` (Save with landscape, black and white, two per sheet and a range, checked with
> poppler; `window.print()`; a CUPS printer through a fake `lp`; a PDF tab). Not done: stylesheets of other sites
> that do not allow reading keep their links, so their `@media print` rules do not apply; closed shadow roots.
>
> **Ported (2026-12-22): pages as PDF and SVG** (`zendia_capture_page`, see "Pages captured as documents" in
> `FORK.md`). The engine writes the sheets of a printout itself, with their fonts, text that can be selected, shapes
> and links, and Zendia puts them on paper with the headers and footers (`BrowserCore/src/pdf_import.rs`,
> `print::write_pdf`). The copy is still pictured, a few sheets at a time, to find where to cut it and for the
> preview; where the engine cannot write the document the pictures print. This also fixed long printouts, which lost
> everything past 16,384 rows (some eight sheets) without a word: a capture that comes back short is an error now.
> Save Page As writes `.pdf` and `.svg` as well, by the name the file is given. The screenshot tool has a PNG/SVG
> choice, and its full-page shot goes to the end of the page. The inspector's "Save SVG" saves the selected element.
> SVG text is outlines, so that it looks the same without the fonts of the page, under unseen text to select and
> search. A PDF tab prints its document: pdf.js draws the pages for the preview and writes the document, with what the
> user filled in, and its pages go onto the sheets with their text, annotations and links, both to web addresses and to
> pages that print too
> (`pdfjs-zendia-print.mjs`, `BrowserCore/src/pdf_tab.rs`). It prints pictures of the pages where only pdf.js can say
> how they look: XFA forms, annotations without an appearance, changed forms in an encrypted file, and layers whose
> names do not tell them apart. Windows printers take no PDF: `BrowserCore/src/windows_printing.rs`
> has Windows' own PDF renderer draw the finished one at the printer's resolution (up to 600 dpi), with the job's
> paper, orientation, sides, colour and copies, and draws pictures in the same places where that renderer fails.
> The pictures were printed under Wine; the renderer still has to be tried on a real Windows. Headers and footers in
> scripts that a PDF's own fonts lack (Japanese, Arabic and so on) are drawn as the shapes of the system's letters, in a
> font of the PDF's own, so that they can be selected and searched (`UI/Freya/src/print/text.rs`).

| Gap | Now | What it needs |
| --- | --- | --- |
| Print | **Done (2026-12-11)**, see above | Later: macOS and Windows print dialogs |
| Print dialog (old fork) | **Done (2026-12-11)**: every option of Firefox's dialog but "selection only" being per page range and the link to the system dialog | — |
| Save Page | **Done (2026-12-07; PDF and SVG 2026-12-22)**, see above | Later: a single-file archive |
| Save Link As, Save Image | Parsed (`commands.rs:3307`) | Check them live |

## Fullscreen

> **Ported (2026-12-07):** F11 hides the chrome with compact mode's edge reveal (`browser.fullscreen.autohide`),
> "Exit Full Screen" in the app menu, and Esc goes to the page first. Page fullscreen answers
> `view_fullscreen_window`/`view_exit_fullscreen_window` with `view_set_is_fullscreen`, draws only that page edge to
> edge (from a split pane or Glance too), returns to F11 if it was on, and exits on Esc, tab switch, tab close or
> window blur. The glass notice keeps Firefox's 500 ms / 3 s timings and texts and shows again at the top edge.
> A fullscreen playing video keeps the screen awake (`fullscreen.rs`, `stub/fullscreen.rs`, `ui/page/fullscreen_notice.rs`).
> In several windows, the request goes to the window showing the page. **Pointer lock (2026-12-08):** implemented in
> the engine (it was a stub) and wired through: the page takes it on a user gesture, Zendia hides and holds the pointer
> (locked on Wayland, confined with re-centring on X11), the page gets `movementX`/`movementY` with `clientX`/`clientY`
> fixed, Escape releases it, with Firefox's notice. Keyboard lock (`navigator.keyboard.lock`) is done (2026-12-12): a fullscreen page gets the keys it locked, Escape included, and a held Escape still leaves.
>
> **Fixed (2026-12-11):** a page's `fullscreenchange` fired while its viewport still had the old size (it read
> 1033×844 on entering and 1280×860 on leaving). Zendia told the engine the view was fullscreen as soon as it chose
> to, before the page area took its new size; upstream sends the state with the new viewport size. The state now
> waits for the view's next viewport size (or 400 ms), so the page sees 1280×860 on entering and 1033×844 on leaving,
> as in Firefox and Chrome (`hub_adapter.rs`, `qa_windows_fullscreen.py`, which also checks new, private and closed
> windows).

| Kind | Old fork | Now | What to do |
| --- | --- | --- | --- |
| Browser fullscreen (F11) | The window fills the screen. The sidebar and the top bar hide, and come back when the pointer reaches the edge (`fullscreentoolbar`, like compact mode) | `window.toggle_fullscreen` (F11, `standard.toml:147`) makes the window borderless fullscreen (`browser.rs:1493`). The sidebar, toolbar, card margins and rounded corners all stay. Only the vim statusline and the download notification hold react to it | Hide the chrome in fullscreen and reveal it at the edge, reusing compact mode's reveal. Add an "Exit Full Screen" entry to the app menu, and make Esc leave it when no page wants Esc |
| Page fullscreen (a video's fullscreen button, `requestFullscreen`) | The page fills the whole screen: no sidebar, top bar, card margin or rounded corners (`:root[inDOMFullscreen]` in `zen-browser-container.css`, `zen-toolbar.css`, `zen-tabs.css`, `zen-compact-mode.css`). A notice says the site is fullscreen and Esc leaves | The engine asks with `view_fullscreen_window` and `view_exit_fullscreen_window`. Freya ignores both. It never sends `view_set_is_fullscreen`, `view_exit_fullscreen` or `view_deny_fullscreen_window`. So YouTube's fullscreen button and the context menu's "Full Screen" (`media.toggle_fullscreen`) do not fill the screen | Handle both requests: make the window fullscreen, draw only that page edge to edge with no chrome, tell the engine with `view_set_is_fullscreen`, show the Esc notice, and exit on Esc or tab switch (not on window blur: the user may be working on another monitor). If the window was already fullscreen (F11), return to that state on exit, not to a normal window |
| Split view and Glance | Fullscreen takes the page out of the split or Glance card | Not handled | The fullscreen page covers the whole window, whichever pane it came from |
| Timings and keys (old fork, Firefox's `browser-fullScreenAndPointerLock.js`) | The "site is now full screen, press Esc" notice shows after 500 ms and stays 3 s (`full-screen-api.warning.delay`, `.timeout`). It shows again when the pointer reaches the top. In F11 the toolbars auto-hide (`browser.fullscreen.autohide`). Pointer lock shows its own notice. Keyboard lock warns for 4 s | — | Keep the same timings and texts, drawn as a Zendia toast at the top. Pointer lock (the engine has `requestPointerLock`) needs the same notice and Esc to leave |
| Keeping the screen on | A playing fullscreen video keeps the display awake | `view_screen_wake_lock_state_changed` is ignored | See [Platform features](#platform-features) |

## Picture-in-picture

> **Ported (2026-12-07):** the engine's PiP view in a frameless always-on-top Freya window with glass controls
> (play/pause, seek, volume, speed, captions, fullscreen, back to tab with space switch, close), keyboard in the window,
> 1 s auto-close, the hover toggle on videos of 45 s or more (respects `disablePictureInPicture`), the address bar
> button, Ctrl+Shift+], the media card button, and auto-PiP on tab switch (off by default, skips muted). Quit closes
> PiP first. Engine items done: Zendia's own PiP controls give the page user activation through the `#activation`
> world (no synthetic click), and the Hub's teardown no longer fails with a PiP window open (2026-12-11, tabs' views
> go first; `qa_quit_with_pip.py` quits with the workaround off and on). Code: `BrowserCore/src/pip.rs`, `UI/Freya/src/ui/pip/`,
> `hub_adapter/media.rs`. The seek and volume sliders are the full-size glass slider (as in the gallery); in a window
> under about 390 px the ±5 s buttons give way so the volume slider keeps its room (2026-12-09).

| Part | Old fork | Now |
| --- | --- | --- |
| Entry points | Firefox's PiP toggle on every video on hover (`media.videocontrols.picture-in-picture.video-toggle.enabled`, `prefs/firefox/pip.yaml`), the PiP button in the address bar (`urlbar-button.enabled`), the video context menu, the PiP button on Zen's sidebar media card (`ZenMediaController.onPip`), and the page's own `requestPictureInPicture()`. Auto-PiP on tab switch was off | The video context menu has "Picture in Picture" and "Exit Picture in Picture" (`media.toggle_pip`, sent to the engine as a media context action). The media card's PiP control (`media.session.pip`) logs "stub backend has no media engine" (`stub/page_layouts.rs:653`). There is no hover toggle and no address bar button |
| The engine's side | — | Ladybird supports PiP. The engine opens a separate view for the video and asks the UI to show it: `pip_open(view_id, owner_view_id, video_size)`, `pip_set_video_size`, `pip_hide`, `pip_close`. The UI answers `pip_did_resize` and `pip_did_close`, and the window's controls come back as `view_picture_in_picture_control_activated`. Freya tells the Hub it cannot do PiP (`supports_picture_in_picture: false`, `UI/Freya/src/main.rs:29`) and handles none of these messages |
| The window | Firefox's PiP window: frameless, always on top, in a screen corner, keeps the video's shape, resizable, controls on hover (play and pause, seek, volume, captions, close, back to tab), stays after the tab is switched | None |

How the old fork behaved, in detail (Firefox 160's PiP with Zendia's patches,
`~/zendia/src/toolkit/components/pictureinpicture/*.patch`, `toolkit/actors/PictureInPictureChild-sys-mjs.patch`):

- **Player controls** (`player.xhtml`): title, play and pause, seek back and forward, the scrubber with time, mute
  and the volume scrubber, playback speed (a slider with presets), captions on or off with a font size (small,
  medium, large), fullscreen for the PiP window, back to tab, and close. Zendia added **Minimize**, which closes the
  PiP window like close (`player-js.patch`). The keyboard works in the window (space, arrows, M, F).
- **Hover toggle** on videos at least 45 s long, on the right edge, shown when the video is fully visible.
  `disablePictureInPicture` on a video is respected.
- **Auto-PiP on tab switch**: off by default. When on, Zendia skips muted videos and muted tabs (both patches), and a
  window the user closed by hand is not reopened for that tab.
- **Back to tab** focuses the tab's window and switches to the tab's **space** first (`gZenWorkspaces.switchIfNeeded`),
  not only the tab.
- The window closes on its own 1 s after the video goes away (`auto-close.timeoutMs`).
- Captions from the page's text tracks are drawn in the PiP window.

Build it the Zendia way: the engine already plays the video in its own PiP view, so the window only draws that view;
the controls are Freya's (glass, the icon set), sent back as `view_picture_in_picture_control_activated`; the
settings (auto-PiP on tab switch, the hover toggle) are core settings in the Look and Feel or Media group. If the
engine's PiP view has no captions or speed control, ask for them upstream rather than drawing the video in Freya.

What to do in Freya, using upstream's `UI/Qt/PictureInPictureWindow.cpp` (364 lines) only as a reference for how the
engine expects the window to behave:

1. Set `supports_picture_in_picture: true` and add the `pip_*`, `view_picture_in_picture_control_activated` and
   `view_enable_picture_in_picture_controls` messages to `messages.txt`.
2. On `pip_open`, open a frameless, always-on-top Freya window in the bottom-right corner of the screen of the browser
   window, sized to `video_size`, and draw the PiP view's frames in it the way page views are drawn. Follow
   `pip_set_video_size` (keep the video's shape, and keep the window in the corner it is nearest). Close it on
   `pip_close`, hide it on `pip_hide`.
3. Move by dragging anywhere unless the page claims the press (the media controls do, to scrub), resize from the edges,
   rounded corners, controls on hover even while Zendia is in the background.
4. "Back to tab" brings the owner tab and its window forward, as upstream's window does. Closing the window sends `pip_did_close`, and
   resizing sends `pip_did_resize`.
5. Wire the entry points: the media card's PiP button and `media.session.pip` to the engine, a PiP button in the
   address bar or site panel while a video plays, and the hover toggle over videos (an Automation World overlay, or the
   engine's own media controls if it draws one).
6. Wayland has no aspect-ratio hint for windows, so there the window takes the video's shape only when it opens, as in
   upstream's window.

## Windows and private browsing

> **Ported (2026-12-07):** real OS windows on one core (`windows.rs`, `stub/windows.rs`, `UI/Freya/src/runtime.rs`
> keeps Hub IPC and services alive past window 1). New Window (Ctrl+N) shares spaces, pinned tabs, essentials and
> folders (ZenWindowSync) while each window keeps its own tabs and active space; New Blank Window (Ctrl+Shift+N) and
> New Private Window (Ctrl+Shift+P) are unsynced. Private views use `WebView_IsPrivate::Yes` and skip history,
> session, closed tabs, logins, autofill, form history, persisted downloads and permissions; closing the last one
> calls `reset_private_browsing_session`. Close Window (Ctrl+Shift+W), `browser.tabs.closeWindowWithLastTab` (off),
> `browser.tabs.warnOnClose` (off), `browser.warnOnQuitShortcut` (on: Ctrl+Q asks even with one tab, as Firefox
> does), `beforeunload` before closing a window or quitting, Recently Closed Windows (`max_windows_undo` 2) and
> Reopen All Windows, session v3 with every window and each tab's back/forward history. Open Link in New Window and
> in New Private Window. Import dialog and default browser prompt show in the focused window only.

| Gap | Old Zendia | Now |
| --- | --- | --- |
| New Window | Opens a new browser window (Ctrl+N), with the spaces shared across windows (Zen's window sync) | `window.new` and `window.new_blank` open a **tab in the same window** (`stub/tab_actions.rs`: `TabAction::WindowNew \| TabAction::WindowNewBlank => TabNew`). Settings already opens as a second Freya window sharing the core, so the window machinery exists |
| New Private Window | A private window (Ctrl+Shift+P): no history, cookies or cache kept after it closes, its own look, downloads kept only in the session | `window.new_private` returns `Ok(())` and **does nothing** (same branch as Print and Save Page). Pages can't be opened in a private window from the link menu either (`page.open_link_in_private_window`) |
| Window list | Each window has its own active space and tabs, closing the last tab closes the window (`browser.tabs.closeWindowWithLastTab`) | One browser window only |

What to build: `window.new` makes a second Freya browser window on the same core (every view request is already
stamped with its window, `BrowserCore::invoke_in`). `window.new_private` makes one whose Hub views are created
with `WebView::IsPrivate::Yes` (the Hub already takes it for downloads), whose tabs never reach history, sessions or
sync, and which the theme marks as private. Closing the last private window calls the Hub's
`reset_private_browsing_session`.

## Touchpad gestures

> **Ported (2026-12-07):** wheel events carry gesture phases (`Ongoing`/`Momentum`/`Ended`); a two-finger sideways
> swipe goes back or forward with Firefox's `widget.swipe.*` thresholds and a glass edge arrow, and is held by
> pages or elements that scroll sideways (`gestures.rs`, `ui/page/gestures.rs`); pinch zoom with threshold 25 and
> Shift to reset, through `view_enqueue_pinch_event` (macOS winit and Wayland `zwp_pointer_gestures_v1` in the
> vendored `freya-winit`); settings in Look and Feel. **Still open:** pinch on X11 (winit has no XInput 2.4
> gestures), the macOS three-finger and double-tap gestures, and an engine fix: Ladybird's compositor reports
> "handled" for wheel events that scrolled nothing, so Zendia asks the page whether it can scroll sideways.

| Gesture | Old Zendia (Firefox 160 and Zen) | Now |
| --- | --- | --- |
| **Two-finger swipe left or right on a page: back and forward** | Swiping sideways when the page can't scroll further that way goes back or forward (`browser.gesture.swipe.left` = Back, `.right` = Forward). An arrow in a circle slides in from the page's edge and grows with the swipe (from -40 px to 60 px in, radius 12 to 20 px, `browser.swipe.navigation-icon-*`). Lifting past the threshold, or flicking fast enough, navigates (`widget.swipe.*`: page size, success velocity, twitch tolerance); otherwise the arrow slides back. A page or element that scrolls sideways keeps the swipe until it reaches its edge. On Linux it uses the touchpad's pan gestures (`apz.gtk.pangesture.enabled`) | **Not ported.** Freya sends every touchpad scroll to the page as a plain wheel event with no gesture phase (`input.rs`: `scroll_gesture_phase: None`), and nothing turns a sideways swipe into back or forward |
| Two-finger swipe over the sidebar: switch space | Zen's space swipe, with its own threshold (Zen's `SwipeTracker-cpp.patch` lets a consumer set it) | Ported (`ui/spaces/swipe.rs`, made less sensitive in `79922ed3fe8`) |
| Pinch: zoom | Pinch in and out zooms the page (`browser.gesture.pinch.*`: zoom out, zoom in, Shift resets), threshold 25 | Not ported: `view_enqueue_pinch_event` is never sent |
| Swipe up and down: top and bottom | `browser.gesture.swipe.up`/`.down` scroll to the top or bottom (three-finger on macOS) | Not ported |
| Two-finger double tap: reset zoom | `browser.gesture.tap` (macOS) | Not ported |
| Momentum | Kinetic scrolling continues after lifting the fingers | Freya passes no phase, so the engine can't tell momentum from new input (`Web::ScrollGesturePhase`: `Ongoing`, `Momentum`, `Ended`) |

What to build, all in Freya and the core:

1. **Phases.** Read the touchpad's phase from the platform (winit's `TouchPhase` on pixel deltas; Freya may need to
   pass it through) and send it as `scroll_gesture_phase` (`Ongoing`, `Momentum`, `Ended`).
2. **Swipe navigation in Freya's page area.** At the start of a mostly horizontal swipe, send it to the page as usual.
   While the engine answers `Accepted` (not `Handled`) in `view_finish_handling_mouse_event`, the page did not
   scroll, so the swipe belongs to navigation: track it, show an indicator at the page edge in Zendia's own
   glass and motion (the `back` and `forward` icons) that tells the user a release will navigate, and on `Ended` past the threshold or fast enough run the core's
   `navigation.back` or `navigation.forward`. Skip it when there is no history that way and inside Glance. Under
   split view it acts on the pane under the pointer.
3. **Pinch.** Send `view_enqueue_pinch_event` with the scale and the pointer position, with Firefox's threshold.
   macOS and Wayland deliver pinch gestures; X11 needs XInput 2.4 gesture events.
4. **Settings.** "Swipe to go back and forward" and "Pinch to zoom" switches in Look and Feel, both on by default, as
   in the old Zendia.
5. **Check live** against the old Zendia on the same touchpad, for behaviour: the distance that commits, a flick,
   pages that scroll sideways (maps, carousels) keeping the swipe, no history that way, and Reduce Motion.

## Page requests Freya ignores

> **Ported (2026-12-07):** every request below is answered except `app_open_navigation_in_new_tab`/`_window` (see
> [What is left](#what-is-left)). Popup windows (2026-12-11): `window.open` with features (the spec's popup check, as
> Firefox's `browser.link.open_newwindow.restriction` 2) opens a popup window (`WindowKind::Popup`,
> `ui/chrome/popup_window.rs`): one page, a slim bar with its address read only (host first, a warning lock on http)
> and the window's controls, at the page's asked size and place; no sidebar. Its page moves and resizes it
> (`moveTo`, `moveBy`, `resizeTo`, `resizeBy`, an engine seam) and reads it back (`screenX`, `outerWidth`); a link or
> Ctrl+T from it opens in the browser window it came from; `window.close()` and closing its tab close it; it is not kept
> in the session; extensions see it as type "popup". `view_resize_window` and friends apply to popup windows only.
> Also answered: dialog cards for `alert`, `confirm` and `prompt`,
> "Leave page?" (also on window close and quit), the XDG file chooser, colour and date pickers anchored at the field,
> validation bubbles, `title` tooltips, external URL confirmation and launch, engine errors as toasts, and Report
> Website Issue. Code: `BrowserCore/src/page_dialog.rs`, `date_picker.rs`, `external_apps.rs`, `stub/page_dialogs.rs`.
> "Always allow <site> to open <scheme> links" is kept per site and scheme, as in Firefox (2026-12-11): in
> `site-settings.json` as `open_protocol_handler^<scheme>`, shown in the site panel as "Open applications: Allowed",
> forgotten when that row or the site settings are cleared. A site-wide Allow from before still covers every scheme.

These are Hub requests that the engine sends to the UI. Freya's `messages.txt` does not list them, so they are
dropped. A page that waits for an answer stays stuck.

| Request | Effect today | Answer it needs |
| --- | --- | --- |
| `view_request_alert`, `view_request_confirm`, `view_request_prompt`, `view_request_set_prompt_text`, `view_request_accept_dialog`, `view_request_dismiss_dialog` | No JavaScript dialogs | A native dialog card over the page. Answer with `view_alert_closed`, `view_confirm_closed`, `view_prompt_closed` (upstream reference: `JavaScriptDialog.cpp`) |
| `view_request_before_unload`, `view_close_preflight_finished` | No "Leave page?" prompt. Closing a tab with unsaved work loses it | `view_needs_beforeunload_check`, `view_request_close_preflight`, and the prompt |
| `view_request_file_picker` | `<input type=file>` and uploads do nothing | XDG file chooser (or Freya's own), then `view_file_picker_closed` |
| `view_request_color_picker`, `view_request_date_picker` | Colour and date inputs do nothing | Native pickers, then `view_color_picker_update`, `view_date_picker_closed` |
| `view_show_validation_message` | No form validation bubble | A tooltip-style bubble at the field |
| `view_enter_tooltip_area`, `view_leave_tooltip_area` | No `title` tooltips | A tooltip at the pointer |
| `view_request_external_url_confirmation`, `external_url_resolve_handler`, `external_url_launch`, `external_url_release_handler` | `mailto:`, `tel:` and app links do nothing | Ask, then open the system handler (upstream reference: `ExternalURLHandler.cpp`) |
| `app_open_navigation_in_new_tab`, `app_open_navigation_in_new_window`, `app_open_urls_in_new_tabs`, `app_activate_or_open_tab_with_url` | **Done 2026-12-12.** The prepared navigation (a form posted to `_blank`, with its body) opens in a new tab or window as is | `qa_new_tab_navigations.py` |
| `view_resize_window`, `view_reposition_window`, `view_minimize_window`, `view_maximize_window`, `view_restore_window` | `window.resizeTo` and friends do nothing (fine for tabs, needed for popups) | Done (2026-12-11): applied to popup windows only |
| `app_display_error_dialog` | Engine errors are not shown | A toast or dialog |
| `view_request_website_issue_report` | — | See "Report Website Issue" below |

## Platform features

> **Page translation, IME and screen readers ported (2026-12-08):** Firefox Translations' address bar button and panel
> (translate from/to, "Always translate" and "Never translate" for languages and sites, show original, Settings →
> Languages), on the engine's own translator (`translator_*`, `view_translate_to`, `view_show_original`); IME
> composition for page fields through winit (preedit and commit to the engine, the candidate window at the page's
> caret; checked with Japanese, Chinese and Korean compositions through a test hook); the page's accessibility tree
> joined to Freya's AccessKit tree, so screen readers (AT-SPI on Linux) read pages with Zendia's own UI, follow focus
> and act on page controls. Not checked here: translation model downloads from the network, and a real IBus/Fcitx
> input method.

> **Reader view ported (2026-12-08):** Mozilla's Readability (vendored unmodified, in About → Licenses) decides when a
> page is readable and extracts the article; the address bar's reader button, Zendia's own reader page with Firefox's
> typography and colour schemes, reading time, scroll kept on return, RTL, and Read Aloud with Firefox's Narrate
> controls. Read Aloud speaks through speech-dispatcher (SSIP) on Linux behind one interface, because the engine's
> `speechSynthesis` is still a stub. "Simplify page" is in the print dialog (2026-12-11). Keys: F9 and vim's
> `<leader>uz`; Firefox's Ctrl+Alt+R stays Zendia's region pick (2026-12-09). The app menu offers it under More Tools.

> **Ported (2026-12-07):** screen wake lock, geolocation, crash reports and the crash overlay, Undo and Redo in the
> page context menu (and Ctrl+Z, Ctrl+Shift+Z; not the app menu), Copy Link to Highlight, search suggestions (Firefox's rules: 2 characters, not for addresses, off in private
> tabs), content blocking state in the site panel and shield. The other rows below are still open.
>
> **Ported (2026-12-07): spell checking.** System Hunspell (`libhunspell-1.7.so.0` via `libloading`) behind
> `SpellCheckBackend`, answering all six `spell_checker_*` Hub messages on one ordered worker; several dictionaries,
> `persdict.dat`, the editable-field menu (guesses, Ignore, Add to Dictionary, Check Spelling, Languages) and
> Settings → General (`layout.spellcheckDefault`). macOS and Windows checkers plug into the same trait.

| Feature | Old fork | Now | What to do |
| --- | --- | --- | --- |
| Screen wake lock | Video keeps the screen on | `view_screen_wake_lock_state_changed` is ignored | Inhibit the screensaver (XDG portal) |
| Geolocation | Location with a permission | `geolocation_*` requests are ignored | GeoClue on Linux, from Freya's adapter (upstream's reference: `GeolocationProviderQt.cpp`) |
| Spell checking | Red underlines and suggestions | The context menu has the spelling entries, but `spell_checker_check`, `spell_checker_suggest`, `spell_checker_guesses`, `spell_checker_learn`, `spell_checker_ignore` and `spell_checker_close_document` are ignored, so nothing is underlined | Hunspell or the platform checker, then the `spell_checker_*ed` answers |
| Page translation | Firefox Translations | `translator_*` requests are ignored, and `view_translate_to`, `view_show_original`, `view_download_translation_languages` and `view_prefer_higher_quality_translation` are not sent | A translate button in the address bar and a language menu, on Ladybird's translator |
| IME (Chinese, Japanese, Korean input) | Works | `view_input_method_state_change` is not in the list, and `view_set_marked_text_from_input_method` and `view_commit_text_from_input_method` are not sent | Connect Freya's IME events to these |
| Screen readers | Firefox accessibility | `view_accessibility_tree_*`, `view_accessibility_focus_changed` and `view_perform_accessibility_action` are not used | AccessKit (Freya already uses it for its own UI) fed from the page's tree |
| Search suggestions | Address bar shows the engine's suggestions | `fetch_search_suggestions` is not sent | Add them to the address bar results |
| Gamepads | Gamepad API | `gamepad_*` is ignored | Low priority |
| Crash reports | Firefox crash reporter | `crash_reports_changed`, `view_crash_report_saved` and `view_crash_overlay_state_change` are ignored. `view_web_content_crashed` is handled | Show the crash overlay and the report review (upstream reference: `CrashReportReviewWidget.cpp`) |
| Undo and Redo from the menu | Edit menu | `view_undo` and `view_redo` are not sent. Keys still reach the page | Add to the context and app menus |
| Copy Link to Highlight | Firefox text fragments | Menu entry runs `page.copy_link_to_highlight`, which no parser knows. `view_did_make_link_to_highlight` is ignored | Wire it |
| Look Up | macOS dictionary | `page.look_up` is unknown. `view_look_up_selected_text_at` is not sent | macOS only |
| Content blocking state | Shield icon state | `view_content_blocking_change` is ignored | Feed the site panel and shield |
| Reader view | Firefox's Reader View (Readability): an address bar button when a page is readable, a clean layout with font, size, width, line spacing and colour themes, reading time, read aloud (Narrate) | A rough overlay in the Automation World (`toggleReaderMode`: takes `article`, `main` or the largest text block). No address bar button, no settings, no read aloud | Run Readability (Apache-2.0) in the Automation World, show the result as Zendia's own reader page, add the address bar button (`reader-mode` icon exists) and the typography and voice controls |

| Containers | Each space could use a Firefox container, so cookies and logins are kept apart per space | **Done 2026-12-12.** The space form's "Profile" picker sets the space's container; its tabs open in that container's own browsing session in the engine (cookies, storage, IndexedDB, HSTS, service workers, permissions), kept with the profile (`FORK.md`, "Containers", `qa_containers.py`) | — |
| PDF viewer | Firefox's pdf.js with highlighting and annotation on, scripting off (`prefs/firefox/pdf.yaml`) | Ladybird ships pdf.js with the same editors (highlight, free text, ink, stamp, signature) and Download. Its Print button needs [Print](#print-and-save-page) | Check that annotations save, and that PDF scripting is off |
| Clear browsing data | Firefox dialog | `app_did_clear_history_since` is ignored. History clear is a stub (see below) | A real "Clear browsing data" dialog |

## Drag and drop

> **Ported (2026-12-07):** a core drag model (`DragPayload`, `DropTarget`, `dnd.drop`, `split.open_url`); drops from
> other applications (files, links in `text/x-moz-url` and `text/uri-list`, text) onto the tab list, tabs, essentials,
> folders, space icons (500 ms dwell), split edges, the address bar and pages, on X11 (XDND) and Wayland
> (`wl_data_device`) in the vendored `freya-winit`; live hover feedback to pages (`view_enqueue_drag_event` start, move,
> end, drop); drags out of Zendia to other applications from downloads, media items, the media preview, history rows,
> bookmarks and the address bar. Checked live on X11 (11/11); Wayland is unit-tested only. **Still open:** drags that
> start inside a page (done since, see below), macOS and Windows backends.
>
> **Drags out of pages ported (2026-12-08):** links, images and draggable elements dragged out of a page go onto the
> tab list, tabs, spaces, split edges, the address bar and the web chat panel, or out of the window to other
> applications (`text/x-moz-url` with the title, `text/uri-list`, text, HTML), with an engine seam (`view_did_start_drag`,
> FORK.md); drags inside the page stay the page's. Still open: dragging **selected text** (Ladybird doesn't start
> selection drags at all yet).
>
> **Page drags onto the agent, and on Wayland (2026-12-10):** the agent panel takes a page's image (fetched with the
> page's credentials, saved with the agent's attachments, staged like any file), and a link's address or dropped text
> into the message. On Wayland a drag Zendia starts belongs to the compositor at once, so the window gets no pointer
> motion or release: Zendia follows its own drag from the compositor's drag events, drops it itself, ends the page's
> drag (the page froze before), forwards the motion and release to the page the drag started in (drags inside a page),
> and the vendored `freya-winit` doesn't also deliver it as files from outside. The Wayland path is unit-checked only:
> no compositor runs headless here.
>
> **Web chat drops ported (2026-12-08):** files, links and text dropped from other apps over the web chat panel go into
> the site's own message box on every built-in site and custom sites (10 files, 50 MB each, the old notices, the
> "Drop to attach to {site}" hint fading 400 ms after the pointer stops); images dragged from Zendia's library media
> and media preview are fetched and attached. Images dragged out of a page attach too (2026-12-18), `data:` and `blob:`
> images included.

> **Drag and drop for productivity (2026-12-18, beyond the old Zendia, user's request):**
>
> - **Every page image** goes to the agent and web chat: `http(s)` fetched with the page's cookies, `data:` carried as
>   its bytes (`payload_from_page_drag`; never as a URL, so it cannot open in a tab), `blob:` and images a server
>   refuses to an outside fetch drawn by the page itself (`webChatImage`), cross-origin ones cut from the painted page.
> - **Drop actions card:** while anything is dragged over the agent or web chat panel, a glass card
>   (`ui/drop_actions.rs`) says what a plain drop does and lists the web chat prompts that fit what is dragged
>   (`dnd::drop_quick_actions`): text Explain, Summarize, Translate; an image or frame Describe, Extract Text,
>   Translate, Explain; a page Summarize, Key Points, Translate; several tabs Summarize Each, Compare; a link
>   Summarize Linked Page. Dropping on a row sends that prompt at once. On the agent the prompt goes with only what
>   was dropped (`agent.send_with_files`), so a half-written draft stays. Web chat adds "Add to every site" when it
>   has several sites. The card's rows are drop targets measured where they are drawn (`DropRects::drop_actions`).
> - **One command:** `dnd.ask` (`Command::DndAsk { payload, target: Agent | WebChat { site_id, all }, prompt_id }`,
>   `ViewRequest::DndAsk`) carries every such drop, so keys can do the same. The core refuses a prompt
>   that does not fit the payload and unknown sites. Web chat reads the drop with the Ask controller's gatherers
>   (`WebChatController::ask_dropped`); the agent gets text and files (`agent_drop`, `AgentDropReady`).
> - **Pages and links:** a sidebar tab (or several selected) dropped on the agent attaches its page's readable text as
>   `<title>.md` and puts its title and address in the message; on web chat the page goes in the box (the "Ask…"
>   template). An unloaded tab is read by fetching its address. A link dropped on either now brings the linked page's
>   text (`fetch_link_text`), not only its address. The sidebar's drag pill says where it goes ("Add the page to
>   ChatGPT", "Summarize Page with the agent"), and its insertion bars hide meanwhile.
> - **Site icons:** dropping on a web chat site's icon (it lights up) adds the drop to that site's box.
> - **Video frames:** the sidebar media card, dragged by its title, carries the playing video at that moment
>   (`DragPayload::Video`): the agent and web chat get the frame (`webChatImage` with the playing-video hint) and a
>   link at that time (YouTube `t=`, Vimeo `#t=`, `dnd::timestamped_url`); the tab list and other applications get the
>   link. Audio has no frame: a plain drop gives the link, a prompt says "No video frame to ask about."
> - **Answers out:** a finished agent answer drags out as its text, a code block in it as its code
>   (`ui::dnd::use_text_drag_source`): into a page's text field, web chat, the address bar or other applications.
> - **Text into pages:** text dropped on a page goes to the page's drop handler or the field under the pointer
>   (`webChatDropData` at the point), as Firefox does; the page's 44 px rim still opens a split view, as for files.
>   Before, text anywhere on a page only split.
> - **Image search:** a web image dropped on the address bar searches the web with it (Google Lens, or Bing's and
>   Yandex's own image search when they are the search engine, `reverse_image_search_url`). Dropped on the tab list
>   it still opens the image.
> - **Files on a sidebar tab** go to that page's upload area: the tab is shown, and once its page has loaded the files
>   are dropped where the page takes drops, else set on its file input (`page_upload_files`). A page with neither
>   opens them in the tab, as before.
>
> - **Pictures in the agent's messages** (2026-12-18, user's request): images sent to the agent show as thumbnails in
>   the sent message (the agent server keeps the files' paths on the step; the bubble shows names), and an image saved
>   from an address without an extension is named after its type and recognised by its bytes, so the composer shows
>   it as a picture too (`file_is_image`, `with_image_extension`).
> - **Sidebar tab drags** (2026-12-18, user's request): once a tab dragged out of the floating (compact) sidebar leaves
>   it, the sidebar slides away, so the panels and page it covered take the drop; touching the screen edge brings it
>   back to drop into the list. Its preview is drawn by the window meanwhile (`SidebarTabDragGhost`). Away from the
>   list nothing holds a place, so releasing over nothing cancels, and the preview says so ("Release to cancel · Esc");
>   Escape and a right click cancel anywhere.
>
> Checked live under Xvfb (`.rport/qa-harness/qa_dnd_ideas.py`, phases agent, video, webchat, page, search, sidebar;
> a fake `claude` CLI for the agent with `ZENDIA_RESOLVING_ENVIRONMENT=1` so the login shell's real one is not found,
> `ZENDIA_WEBCHAT_SITE_OVERRIDES` for local chat sites, a GTK window as the other application, and
> `ZENDIA_TEST_DROP_LOG=<file>`, which logs where action rows, site icons and drag sources are drawn) and with unit tests
> (core `dnd`, `stub::dnd`, `ui::dnd`, `ui::drop_actions`). Text dropped on a space icon or a page's split rim
> searches there (already built, checked again). Not checked here: Wayland, macOS, Windows.

Drags inside Zendia's own UI are ported. **Drags that cross a boundary are not:** from a web page to Zendia's panels,
from Zendia to a web page, and between Zendia and other apps. The reason is in the engine. Ladybird only takes files
dropped **into** a page (`view_enqueue_drag_event`, `Web::DragEvent` with `SelectedFile`s, which Freya does not send
yet). It never tells the UI that a drag **started** in a page, so a link, image or text dragged from a page cannot
reach the sidebar, the agent, web chat or another app. Freya can receive files from the OS (`on_file_drop`) but cannot
start a drag that leaves the window.

| Drag | Old Zendia | Now |
| --- | --- | --- |
| **Files from the OS → agent panel** | Dropped anywhere on the panel, attached to the composer. At most 10 files, 25 MB each (`ATTACH_MAX_FILES`, `ATTACH_MAX_BYTES`), with a notice past that. The panel shows a drag state while hovering | Done (`ui/agent/panel.rs` `on_file_drop`, `stage_attachment_paths`). Check the limits match |
| **Files from the OS → an instruction card** | Dropped on a card, they become its file. Dropped beside the cards, they go nowhere (the browser does not open them) | Done (`ui/agent/instructions.rs`) |
| **Image or file from a page → agent panel** | Firefox offers a dragged page image as a file, so it attached like any file | Done: images attach as files, links and text go into the message (`ui/dnd.rs` `drop_on_agent`). Every image kind: `http(s)` fetched with the page's cookies, `data:` carried as its bytes, `blob:` (or a server that refuses an outside fetch) drawn by the page itself, or cut from the painted page when a cross-origin image taints the canvas (2026-12-18, `qa_page_drops.py`) |
| **Files from the OS → web chat panel** | Dropped over the chat site, they are attached **to the site's own message box** as files (at most 10, 50 MB each), with the hint "Drop to attach to {site}" that fades 400 ms after the pointer stops. Text and plain links fall through to the site's page as usual. Too large or refused: a toast (`zendia-webchat-no-file-toast`) (`ZendiaWebChatDock.sys.mjs` `#dropped`, `#attachDropped`) | Not working: the panel draws a "Drop to attach to {site}" overlay, but its `drag_over` state is never set and the panel has no drop handler. Attaching into the site also needs [Web chat Ask](#web-chat-ask)'s "attach files" request |
| **Image from a tab → web chat panel** | The image is fetched with the source page's credentials and attached to the site as a file named after the image's URL. Hint: "Drop to attach the image to {site}". If the site refuses it: `zendia-webchat-no-attach-toast` | Done (2026-12-18): the same image kinds as the agent, attached through the site's own box; selected text goes into the box (`webchat_ask.rs` `resolve_dropped_image_bytes`, `qa_page_drops.py`) |
| **Link, image or text from a page → sidebar** | Firefox's own: a link dropped on the tab list opens a new tab at that place, dropped on a tab loads it there, dropped on a space icon opens it in that space; text dropped on the address bar or new tab searches it | Not possible (engine) |
| **Link from a page → split view** | A link (or tab) dropped at a page edge opens split left, right, above or below (`ZenViewSplitter`: "What a tab dropped at each edge of the page does") | Tabs: done (`split::DropZone`, `ui/page/page_area.rs`). Links from pages: not possible (engine) |
| **Files from the OS → a page** | Upload areas (Gmail, Drive, any `drop` handler) take the files | Not working: `view_enqueue_drag_event` is never sent |
| **Tabs in the sidebar** | Reorder, pin and unpin, to and from essentials, into folders, onto a space icon (switches space after a delay, `zen.tabs.dnd-switch-space-delay`), out of the window into a new window, several tabs at once with a count dot, a drag image in the space's colours (`ZenDragAndDrop.js`, `drag-and-drop-js.patch`) | Ported (`ui/chrome/sidebar/*`: move targets, essentials, folders, 1000 ms space switch, detach out of bounds). Check the behaviour against the old Zendia live, especially dragging several tabs at once (the drag image follows Zendia's design) |
| **Library: spaces** | Drag tabs between space cards; the drag image wears the target space's theme; empty cards take the drop at their start; rows slide to their new places (`ZenLibraryDragAndDrop.mjs`) | Ported (`ui/library/sections/spaces.rs`: cross-card tab drag, card reorder). Check moving tabs between spaces live (the drag image follows Zendia's design) |
| **Library: bookmarks** | — (Firefox's own library window) | Done (`ui/library/sections/bookmarks.rs`) |
| **Library: history row → tab list, page or another app** | A row drags as a link (`text/x-moz-url`, `text/uri-list`, `text/plain`, copy or link) (`ZenLibraryHistorySection.mjs:651`) | Not possible: Freya cannot start a drag that leaves the window, and inside the window history rows don't drag |
| **Library: downloads, media, preview → another app or a page** | A finished download, a media item or the open preview drags **as the file itself** to the desktop, a file manager, a chat app or a page's upload area (`application/x-moz-file` plus its file URL, copy or move) (`ZenLibraryDownloadsSection.mjs:548`, `ZenLibraryMediaSection.mjs:297`, `ZenLibraryMediaPreview.mjs:477`, `ZenLibraryWidget.sys.mjs:350`) | Not possible (Freya cannot drag out) |
| **Files or links from the OS → downloads library** | — | Done (`ui/library/sections/downloads.rs` `on_file_drop`) |
| **Toolbar customization** | Drag buttons between the toolbar and the palette (`ZenCustomizableUI`) | Ported as Customize Toolbar (2026-12-11): show, hide and order each place's buttons; buttons do not move between places |

What to build:

1. **Drops into pages.** Send `view_enqueue_drag_event` for OS file drags over a page view (enter, move, leave,
   drop), and handle `view_finish_handling_drag_event` to show whether the page accepts it.
2. **Drags out of pages (engine seam).** When a drag starts in a page, the engine must hand the UI what is dragged
   (a link with its title, an image with its URL and bytes, selected text, a file) and let the UI run the drag. Add
   this as a Hub message and record it in `FORK.md`; it is what every page-to-UI row above needs. Until it exists,
   don't fake it with the Automation World, which can't see drags the page cancels or handles itself.
3. **A drag model in the core.** One `DragPayload` (tabs, link, image, text, files, a download, a history entry, a
   bookmark) and drop targets that say what they accept: the tab list, tabs, space icons, folders, essentials, split
   edges, the address bar, the agent composer, the web chat site, the downloads library, a page. Each drop is a
   command (`tab.new`, `split.open_url`, `agent.attach`, `webchat.attach`, ...), so keys and menus can do the same.
4. **Web chat drops.** Set the overlay's hover state, take files and images, and attach them through the Ask
   request that writes into the site's box (step 1 of [Web chat Ask](#web-chat-ask)). Keep the old limits, hint texts,
   timings and toasts.
5. **Drags out of the window (platform).** Freya needs to start OS drags: XDND or the Wayland data-device on Linux,
   `NSDraggingSession` on macOS, OLE `DoDragDrop` on Windows. With it, downloads, media items, history rows, links
   and images can leave Zendia as files or URLs. This may be an upstream contribution to Freya or winit.

## Media controls

> **Ported (2026-12-07):** the card is fed by real playback (tab audio indicator, the global media session, and the
> Automation World reading `<video>`/`<audio>` and `navigator.mediaSession` once a second while media plays), with the 1 s
> confirm, hide on its own tab, 500 ms reveal, focus with space switch, close pauses, live streams, Reduce Motion;
> MPRIS on Linux (`org.mpris.MediaPlayer2.zendia.instance<pid>`); wake lock through the XDG Inhibit portal. The
> camera and microphone card is ported with Notifications. Per-view media sessions done (2026-12-11): the Hub sends
> each view's own session (`zendia_view_media_session_update`) and takes the card's buttons for it
> (`zendia_view_media_session_action`); a page with no Media Session falls back to its media elements, as before.

This is Zen's media card at the foot of the sidebar: it appears when you switch away from a tab that plays audio or
video. Collapsed, it shows the site's icon (with a small note animation while playing), previous, play or pause, next
and mute. Hovered, it grows upward over the tab list, without shifting it, and adds the title and artist (scrolling
when too long), the time, a seek bar, picture-in-picture and close.

**Now:** the card is drawn (`UI/Freya/src/ui/chrome/sidebar/media_controls.rs`: stacking up to 3, hover expansion,
the 500 ms reveal delay) but only the gallery and `debug.sample_media` ever fill it. In the real window
`media_sessions` stays empty, because nothing feeds it from real playback (`BrowserCore/src/media.rs`: "The Hub sends no
media or audio messages yet").

How the old Zendia behaved (`~/zendia/src/zen/media/ZenMediaController.sys.mjs`, `zen-media-controls.css`,
`zen-media-controls.inc.xhtml`, and Zendia's `dom/media/mediacontrol/MediaController-cpp.patch`). Port all of it as
the specification:

| Behaviour | Old Zendia |
| --- | --- |
| When a card appears | A tab starts playing sound. The card is made at once but shown only if the media still plays **1 s** later, so notification pings never reveal it. One card per tab, however many sounds the site plays |
| When it shows and hides | Hidden while its own tab is selected, or while the video is in picture-in-picture or fullscreen. Hides **at once** when you switch to its tab; reappears **500 ms** after you switch away |
| Several tabs | Up to **3** cards stack, newest in front, with 2 peek levels behind it. Demoted cards slide up from behind the front card. A removed card sinks and fades while the others re-slot |
| Icon | The tab's favicon. Clicking it focuses the media: switches to the tab and its **space** |
| Title and artist | From the page's Media Session metadata. On hover, a label wider than the card scrolls back and forth over 10 s |
| Time and seek | Position, duration and a seek bar while hovered. Dragging seeks. Hidden for live streams (very long durations) |
| Buttons | Previous and next enabled only when the page supports them (`supportedKeys`: play/pause, previous track, next track). Play or pause. Mute toggles the **tab's** mute. PiP shows only when the video can go to PiP (respects `disablePictureInPicture`). Close pauses the media and removes the card |
| Camera and microphone | A separate "sharing" card shows while a tab uses the camera or microphone, always visible, with buttons to mute the microphone and turn off the camera, and close to stop |
| Tab closed or discarded | Its card goes away |
| Sidebar collapsed | The card is not shown at all |
| Notes animation | Musical notes float up from the icon while playing. Hidden on hover and with Reduce Motion |
| Media keys | Firefox's own: the keyboard's play, pause, next and previous keys, and the desktop's now-playing widget (MPRIS on Linux), act on the playing tab |

What the engine gives today:

- `view_tab_indicator_change` (handled): which tab is playing audio, and muted. Enough for "a card appears, a card
  hides", not for metadata or controls.
- `media_session_update(Optional<MediaSessionState>)` (ignored): title, artist, album, artwork, playback state,
  position and supported actions. **It is one global "now playing" state with no tab id**, made for the system media
  keys and the desktop widget (`LibWebView/MediaSessionCoordinator.h`). `media_session_action` sends play, pause,
  seek, next and previous back to it.

What to build:

1. **Per-tab media sessions (Hub seam).** Add a per-view variant of the update, carrying the view id, alongside the
   global one, and route `media_session_action` per view. Record it in `FORK.md`. Pages with no Media Session metadata
   still need a card: fall back to the tab title and favicon, and to the media element's own play state and position
   (Automation World can read `<video>`/`<audio>` when the engine sends nothing).
2. **Core.** The core turns these into `MediaSession`s in `media_sessions`, applies the 1 s confirm rule, removes the
   card when the tab closes or is discarded, and handles `media.session.*` commands by sending
   `media_session_action` to that tab. PiP goes through [Picture-in-picture](#picture-in-picture), mute through the
   tab's mute.
3. **Freya.** The card already exists, in Zendia's design. Check its behaviour against the table above live, side by
   side with the old Zendia (`old-zendia-live-compare`), especially: the 1 s confirm, the hide-at-once and the 500 ms reveal, the space switch
   on focus, labels scrolling, live streams.
4. **Camera and microphone card.** Fed by the "in use" state from [Web APIs](#web-apis).
5. **Media keys and the desktop widget.** Feed the global `media_session_update` to MPRIS on Linux (D-Bus
   `org.mpris.MediaPlayer2`), `MPNowPlayingInfoCenter` on macOS and the system media controls on Windows, and route
   their buttons to `media_session_action`.
6. **Wake lock.** While a video plays fullscreen or visible, keep the screen on (`view_screen_wake_lock_state_changed`,
   through the XDG Inhibit portal on Linux).

## Notifications

> **Ported (2026-12-07):** core queue held in fullscreen and Do Not Disturb, freedesktop notifications over D-Bus with
> a glass toast fallback, click activates the tab and its space, Firefox's permission prompt rules (quiet address bar
> icon without user interaction, no "remember" in private tabs), Settings → Privacy & Permissions with per-site lists,
> GeoClue geolocation, the camera/microphone/screen sharing card and "in use" indicators. Open (engine): camera and
> screen capture, device id in the permission answer, the Hub's geolocation start-up order (worked around in
> `hub_adapter/notifications_geo.rs`). Push and service workers stay under Web APIs.

| Part | Old Zendia (Firefox 160) | Now |
| --- | --- | --- |
| Permission | Asked through Firefox's permission prompt, anchored to the address bar (`PermissionUI.sys.mjs`, `DesktopNotificationPermissionPrompt`). It is only shown after the user interacted with the page. Otherwise a small icon waits in the address bar. Choices: Allow, Block, and "remember" | The engine has the `Notification` API and asks for the permission (`view_request_permission`, which Freya does handle). The site panel lists "Send notifications" |
| Showing | Through the desktop's notification service (libnotify on Linux, Notification Center on macOS, toasts on Windows). The site's name, icon, title and body | The engine sends `notification_show` and `notification_close`. Freya ignores both, so nothing appears |
| Clicking | Brings the tab forward, switches to its space, and fires `click` in the page. `requireInteraction` notifications stay up | Not handled (`app_focus_view_from_notification`, `app_open_url_in_new_tab_from_notification` are ignored) |
| Do not disturb | Firefox follows the system's setting | — |
| Push and service workers | Web push delivered notifications while the site was closed | The engine has no `PushManager` and no service workers (see [Web APIs](#web-apis)) |

Build: a `notifications` module in the core holds the queue and per-site settings. Freya's adapter sends it to the
platform (freedesktop `org.freedesktop.Notifications` over D-Bus, `UNUserNotificationCenter`, Windows toasts), and
falls back to a Zendia toast when the platform has none. The click goes through a core command that activates the tab
and its space. Answer `notification_shown`, `notification_clicked`, `notification_closed` and `notification_failed`.
Settings → Privacy gets a per-site notification list, and the site panel's switch already exists. Focus mode or
fullscreen holds notifications, as downloads already do (`hold_notifications_in_fullscreen`).

## Web APIs

> **2026-12-10:** clipboard, notifications, geolocation (GeoClue), wake lock (XDG Inhibit portal), picture-in-picture,
> fullscreen and pointer lock, and the camera and microphone prompt with its device card and "in use" indicators are
> answered. Every other row the engine lacks; they are listed in [What is left](#what-is-left).

Probe results on Linux, 2026-12-06. "Old" is the old Zendia release (Firefox 160). "Engine" is Ladybird's engine as
built here. "UI" is whether Freya answers what the engine asks.

| API | Old | Engine | UI | Old Zendia's behaviour, and what to build |
| --- | --- | --- | --- | --- |
| Web Share (`navigator.share`, `canShare`) | No | Yes | Yes | **Done (2026-12-12).** The old Zendia had no Web Share on Linux (Firefox only turns it on for Windows and macOS). The engine (seam, `FORK.md`: the embedder request of kind `share`) has `navigator.share()` and `canShare()` with HTML's checks (secure context, the `web-share` permissions policy, which an iframe of another site needs `allow="web-share"` for, a gesture, one share at a time, the URL parsed against the page and only `http(s)`), and up to 10 files of 50 MB. Zendia shows a share sheet over the page (`web_share.rs`, `PageDialogLayer`): what is shared (title, text, link, files) and where it goes: Copy (the text, then the link), Email (a new mail in the system's mail application, when there is one), each web chat site (the files attached, the text in its message box), and the link's QR code (with Done). Escape and Cancel reject with `AbortError`; files are saved under safe names for the targets. Checked live: `qa_web_share.py` (18 checks) |
| Notifications | Yes | Yes | No | See [Notifications](#notifications) |
| Push (`PushManager`), service workers | Yes | **Yes** | `qa_push.py` | **Done 2026-12-12.** Service workers work since the 2026-12-10 upstream merge. Push: `PushManager`, `PushSubscription` (`getKey`, `toJSON`, `unsubscribe`), `PushEvent` and `PushMessageData`, with Mozilla's autopush as Firefox uses it (no registration needed; `ZENDIA_PUSH_SERVICE` overrides it), messages decrypted as RFC 8291 has them (`aes128gcm`), subscriptions in the profile's `push.json`. The permission is the one to show notifications, asked from a click as in Firefox; private windows have no push; a site's subscriptions end when its data is cleared or its notifications blocked. The worker's `showNotification()`, `getNotifications()`, `notificationclick` and `notificationclose`, `clients.openWindow()` and `WindowClient.focus()` (for ten seconds after the user clicked a notification) came with it. Not yet: `pushsubscriptionchange`, and the icons of a worker's notifications
| Camera and microphone (`getUserMedia`, `enumerateDevices`) | Yes | Yes | Partly | Old: Firefox's prompt with a device picker (which camera, which microphone), and a sharing indicator in the address bar and in a floating window while in use (`webrtcUI.sys.mjs`, `browser-webrtc.js`). Here the permission prompt has the device picker, and the device chosen goes with the answer (2026-12-12, `ViewDidChoosePermissionPromptDevice`); the camera indicator shows while in use. A real camera is not checked here |
| Screen sharing (`getDisplayMedia`) | Yes | **Yes** | `qa_screen_share.py` | **Done 2026-12-12.** From a click, Zendia's prompt asks; Allow opens the desktop's ScreenCast portal picker (screen or window, on Linux), and the shared PipeWire stream reaches the page as a video track through the tab's CameraServer. The tab and the sidebar show the sharing, whose Stop ends the track. Never remembered as allowed; a site the user blocked is refused. Not yet: tab sharing, system audio, macOS and Windows capture
| Video calls (`RTCPeerConnection`) | Yes | Yes | — | Check a real call live (Meet, Jitsi) once camera, microphone and screen sharing are in |
| Passkeys and security keys (`PublicKeyCredential`, WebAuthn) | Yes | Yes | Yes | **Done (2026-12-10).** The engine (upstream) runs the ceremonies and keeps passkeys in the Secret Service keyring behind a PIN of their own. Zendia draws every step it asks for in one prompt per tab that grows out of a passkey button in the address bar (`passkeys.rs`, `passkey_prompt.rs`): choose a passkey or where to keep one (the security key set apart), touch a security key (rings while it waits) or scan a QR code with a phone (with the phone's progress and Bluetooth state in its place), the PIN (a new one typed twice; the error after a wrong one), and the messages when a ceremony cannot go on. Texts and rules follow upstream's Qt prompt (`UI/Qt/PasskeyPopover.cpp`). Escape or Cancel ends a step, a press outside folds the prompt into its button, Return picks; the list offered in a login field (conditional mediation) leaves the keyboard to the page. Settings → Passwords lists the kept passkeys with Remove (a Hub seam, `FORK.md`). A view that is no tab (a web chat panel) gets no prompt: the engine is told the user gave no answer. Checked live against a real gnome-keyring: `qa_passkey.py` (create with a new PIN, sign in, wrong PIN then Try again, in-field sign-in, fold and reopen, cancel, remove in Settings). Not checked here: a real security key or phone |
| Password credentials (`PasswordCredential`) | No | Yes | — | Wire to the password store once it exists ([Profile data](#profile-data)) |
| HTTP login prompt (Basic and Digest auth) | Yes | Yes | Yes | **Done (2026-12-10).** The engine (seam, `FORK.md`) asks the embedder where it used to abort ("Username/password prompt is not implemented"), with the challenge, method and URL, and fetches again with the `Authorization` value Zendia answers. Zendia (`http_auth.rs`) answers Basic and Digest (MD5, SHA-256 and their `-sess`, `qop=auth`; Digest is preferred, as in Firefox), asks in a tab-modal card over the page ("This site is asking you to sign in", the site's realm, a warning over `http:`, Show password, "Use Password Manager to remember this password"), fills it from logins kept for the realm, asks once however many of a page's requests wait on the realm, answers the rest of the session's requests of the realm without asking (images too), asks again with the username kept after a refused login, and shows the server's 401 page on Cancel. Another site's subresource never asks, as Firefox's `network.auth.subresource-http-auth-allow` has it. Checked live against a Basic and a verifying Digest server: `qa_http_auth.py`. Not done: proxy logins (407) |
| DRM (`requestMediaKeySystemAccess`) | Yes | **Clear Key** | `qa_eme.py`, `TestCENC` | **Clear Key done 2026-12-12.** `MediaKeys`, `MediaKeySession` (keyids, cenc and webm initialization data, JSON Web Key licenses), `encrypted` and `waitingforkey`; the media process decrypts CENC (`cenc` AES-CTR and `cbcs`) samples of MP4, plain or through Media Source Extensions (`DecryptingDemuxer`). Widevine is next (option 2, decided 2026-12-12): plan in `Widevine.md`. Old: Firefox downloaded Widevine on first use and shipped ClearKey |
| Geolocation | Yes | Yes | No | Old: the permission prompt, then GeoClue on Linux or Google's location service. Here the permission exists, but `geolocation_*` requests are ignored. Use GeoClue on Linux, Core Location on macOS, Windows Location |
| Picture-in-picture (`requestPictureInPicture`) | Yes | Yes | No | See [Picture-in-picture](#picture-in-picture) |
| Document picture-in-picture | Yes | **Yes** | `qa_document_pip.py` | **Done 2026-12-12.** `documentPictureInPicture.requestWindow()` from a click opens Zendia's picture-in-picture window with a page of the opener's origin, which the opener scripts; `enter`, `window`, and the page's `pagehide` when the window closes. The window takes input, and its pill goes back to the tab or closes it
| Fullscreen and pointer lock | Yes | Yes | No | See [Fullscreen](#fullscreen) |
| Screen wake lock (`navigator.wakeLock`) | Yes | No | No | The engine has no `navigator.wakeLock`, but sends `view_screen_wake_lock_state_changed` for playing video. Inhibit the screensaver through the portal, and add the API upstream |
| Protocol handlers (`registerProtocolHandler`) | Yes | Yes | Yes | **Done (2026-12-12).** The engine (seam, `FORK.md`) has `registerProtocolHandler()` and `unregisterProtocolHandler()` with HTML's checks (safelisted or `web+` schemes, `%s`, the page's own origin). A site asks in the permission prompt ("Add {site} as an application for {scheme} links?", Add Application or Not Now; never in private windows), as Firefox's notification bar did. A link of a scheme sites handle asks what to open it with (the system's application and each site) with "Always use this for {scheme} links"; the chosen site's page opens in the tab for the link, and once a site is always used, the engine opens it at once (even for `mailto:`). Settings → General → Applications lists the schemes with Always ask, the system's application or a site, and removes sites (`protocol-handlers.json`). Checked live: `qa_protocol_handlers.py` (14 checks) |
| Clipboard (`clipboard.read`, `writeText`) | Yes | Yes | Yes | Done (`app_read_clipboard_*`) |
| Storage access (`requestStorageAccess`) | Yes | Yes | Yes | **Done (2026-12-12).** Ladybird partitions third-party cookies by top-level site, as Firefox's Total Cookie Protection does, so this matters. The engine (seam) has `document.hasStorageAccess()` and `requestStorageAccess()` with the `storage-access` permissions policy; asking needs a gesture in the embedded document. The permission prompt asks "Allow {embedded} to use its cookies on {site}?"; Allow and Block are kept per embedded site under the top-level site (`site-settings.json`), private windows' grants for the session only. As Firefox's grants, a grant applies to every later load of the embedded site there: the cookie jar gives it its own unpartitioned cookies (SameSite rules still apply). Checked live: `qa_storage_access.py` (9 checks) |
| Origin private file system (`storage.getDirectory`) | Yes | Yes | — | **Works since the 2026-12-10 upstream merge** (checked 2026-12-11: a file created, written with `createWritable()` and read back) |
| Persistent storage (`storage.persist`) | Yes | Yes | — | The site panel already lists the permission. Check it asks |
| MIDI (`requestMIDIAccess`) | Yes | No | — | Engine work. Low priority |
| Serial (`navigator.serial`) | Yes | No | — | Engine work. Low priority |
| Gamepads | Yes | **Yes** | `qa_gamepad.py` | **Done 2026-12-12.** The UI reads pads with gilrs and answers `gamepad_*` |
| Speech (`speechSynthesis`, `SpeechRecognition`) | Yes | Yes | — | Check that both speak and listen; Zendia's dictation uses chat sites, not this API |
| Screen orientation lock | Yes | Yes | — | Desktop only needs the fullscreen case |
| Print (`window.print`) | Yes | Events only | No | See [Print and Save Page](#print-and-save-page) |
| Not in either | — | — | — | File System Access pickers, Payment Request, Bluetooth, USB, HID, `setAppBadge`, `vibrate`, EyeDropper, Idle Detection, Window Management, WebGPU, WebXR, Contact Picker, Barcode Detector, Translator, Window Controls Overlay, FedCM. The old Zendia lacked them too, so they are not needed to match it, but they are candidates later, especially WebGPU and FedCM. **User agent:** Zendia means to present itself as Chrome **only on the Chrome Web Store**, so its "Add to Chrome" works (user, 2026-12-06); cgx-webext's `Shim/store-chrome.js` adds `chrome.webstorePrivate`, `chrome.management` and `navigator.userAgentData` on that site only. But Zendia sets no user agent of its own, so every site gets upstream Ladybird's default, which already ends in `Chrome/153.0.0.0 Safari/537.36` (`Mozilla/5.0 (X11; Linux x86_64) Ladybird/0.1.0 AppleWebKit/537.36 (KHTML, like Gecko) Chrome/153.0.0.0 Safari/537.36`; upstream's `SAD_COMPATIBILITY_HACK` in `LibWebCommon/Loader/UserAgent.h`, added because some servers serve broken pages otherwise). So sites may still assume Chrome-only APIs (File System Access, WebUSB, FedCM sign-in) and break where Firefox gets a fallback. This works well today (user, 2026-12-06), so nothing changes. Revisit it only if a site breaks because of a Chrome-only API; then a per-site user agent from the core is the tool, through a seam listed in `FORK.md` |

Rules for building them, so they stay one system:

- **One permission flow.** Every API that needs consent goes through the core's site permissions (the one the site
  panel and `view_request_permission` already use), with the same prompt, the same "remember" choice and the same
  Slash icon when blocked.
- **One "in use" indicator.** Camera, microphone, screen sharing, location and wake lock show on the tab row and in
  the address bar while active, with a click to stop.
- **Engine first.** Where the engine lacks an API, add it upstream or as a small seam listed in `FORK.md`. Don't fake
  it in the Automation World.

## Profile data

> **Ported (2026-12-07):** history is recorded from `view_visited_page` into the profile (`history_store.rs`,
> `history.jsonl`) and read by the Library and the address bar. The session (`session_store.rs`, `session.json`:
> spaces, folders, splits, windows, closed tabs and windows, each tab's back and forward list) is saved and restored at
> every start ("Continue where you left off", on by default), with restored tabs loaded when selected; "Restore
> Previous Session" is in the History submenu. Passwords and autofill: see below.

| Data | Old Zendia | Now | What to do |
| --- | --- | --- | --- |
| History | Every visit recorded and kept (Firefox's Places), shown in the Library and in address bar results | The real window starts from `sample_model`, and its `history` is a fixed sample list (ladybird.org, freyaui.dev, Nov 2025). `view_visited_page` and `view_visited_page_title_change` are ignored, so visits are never recorded. `history.clear`, `history.clear_day` and `history.forget_site` change only the in-memory sample and log "persistent history store not connected yet" | A history store in the profile, fed by `view_visited_page`, read by the Library and the address bar |
| Session restore | The previous session restored at every start (`browser.startup.page = 3`), pinned tabs left unloaded until clicked | `session.rs` saves the open spaces and tabs (URL, title, custom title, space, kind) to `session.conf`. Restore runs only on `<leader>qs` (vim). The "Continue where you left off" setting (`spaces.continue_where_left_off`) is saved but never read at startup | **The old Zendia restored the previous session at every start by default** (`browser.startup.page = 3`), with pinned tabs left unloaded until clicked (`browser.sessionstore.restore_pinned_tabs_on_demand`). Match that: "Continue where you left off" on by default and honoured at startup, pinned and background tabs unloaded until selected. Give non-vim users a way in too (app menu, "Restore previous session"). Save folders, split groups, several windows, and each tab's back and forward list (`view_session_history_snapshot`, `view_restore_session_history_from_snapshot`) and discarded state, as Zen's `ZenSessionManager` did |
| Closed windows | Zen reopens closed windows | Only closed tabs are kept | Add closed windows |
| Window sync | Zen's `ZenWindowSync` keeps spaces and pinned tabs the same in every window | Each window shows the core's spaces, but nothing persists across restarts beyond `session.conf` | Check it against the fork once sessions save windows |
| Passwords | Firefox's password manager, on by default | `passwords.open` ("Passwords" in the app menu) is unknown to every parser. No store, no save prompt, no filling, no manager | See [Passwords and autofill](#passwords-and-autofill) |
| Form autofill | Address and payment card autofill, on by default | None | See [Passwords and autofill](#passwords-and-autofill) |
| Bookmarks | Done (commit `2062be465f1`) | — | — |

## Passwords and autofill

> **Ported (2026-12-07):** an AES-GCM logins store with its key in the OS keyring and an optional primary password
> (`passwords.rs`); save, update and never-save prompts from the address bar; fill on load and from a list under the
> field; the generator with `passwordrules`; the manager in Library → Passwords (with CSV import and export, breach
> alerts); addresses, cards and form history (`autofill.rs`, on by default with a switch in Settings → Passwords and
> Autofill). Open: the HTTP login prompt, which needs the engine.
> Which fields are an address or a card is decided as in Firefox 160 (2026-12-24, `autofill/fields.rs` and
> `autofill/field_rules.rs`, both MPL-2.0): a guessed address needs three different kinds of fields in one form, so a
> search box never lists addresses. Not ported: Fathom (a stricter rule for card numbers stands in for it), the ML model
> and passports.

**Must-have (user, 2026-12-06):** people need these every day, so they come first in the
[suggested order](#suggested-order).

Measured in the old Zendia release with automation's overrides off (`remote.prefs.recommended = false`): **saving
passwords was on**, as in Firefox and Zen. Neither Zen's nor Zendia's pref files or sources change any
`signon.*` setting. (A first measurement showed it off; that was the automation mode, which turns password saving,
translations and the AI engine off for itself.)

What Firefox's password manager did in the old Zendia (Firefox 160, `LoginManager*.sys.mjs`, `about:logins`):

| Part | Behaviour (setting, value in the old Zendia) |
| --- | --- |
| Save | After a login form is sent, a prompt from the address bar: "Save login for {site}?" with the username and password editable, **Save**, **Not now**, and **Never save** for that site (`signon.rememberSignons`, on). It also catches logins without a `<form>` (`signon.formlessCapture.enabled`, on), username-only first steps (`signon.usernameOnlyForm.enabled`, on), fields marked `autocomplete=off` (`signon.storeWhenAutocompleteOff`, on), and offers it in private windows (`signon.privateBrowsingCapture.enabled`, on) |
| Update | A changed password asks "Update login for {site}?" (`signon.passwordEditCapture.enabled`, on) |
| Fill | Saved logins fill on page load when there is one match (`signon.autofillForms`, on), also in `autocomplete=off` fields (`.autocompleteOff`, on), never on plain `http` pages (`.http`, off). Focusing the username field shows a list of saved logins, with a footer "Manage passwords" (`signon.showAutoCompleteFooter`, on) and "Import from another browser" when empty (`signon.showAutoCompleteImport`). Logins of other subdomains are offered too (`signon.includeOtherSubdomainsInLookup`, on). HTTP login prompts are filled and saved the same way |
| Generate | New-password fields offer a strong generated password, saved when used (`signon.generation.enabled`, on) |
| Email masks | Firefox Relay masks offered in email fields for signed-in users (`signon.firefoxRelay.feature`, "available") |
| Manager | `about:logins`: search, sort by name, view, copy username or password, edit, delete, add by hand; **breach alerts** for sites that leaked passwords after the login was saved and **vulnerable password** warnings (`signon.management.page.breach-alerts.enabled`, `.vulnerable-passwords.enabled`, on); import from a CSV or another browser, export to CSV. No OS password before revealing one on Linux (`os-auth.locked.enabled`, off) |
| Never-save list | Sites set to Never save, managed in Settings → Passwords → Exceptions |
| Security | Stored encrypted (`logins.json`, with the key in `key4.db`), with a backup file (`signon.backup.enabled`, on). An optional primary password locks them |
| Sync | The passwords engine, on (`services.sync.engine.passwords`) |
| Addresses and cards | Address and payment card autofill on (`extensions.formautofill.addresses.enabled`, `.creditCards.enabled`): offers to save an address or card after a form is sent, fills them from a dropdown, a manager in Settings, cards need the OS password before filling on some systems |
| Form history | Off (`browser.formfill.enable: false`, `prefs/firefox/urlbar.yaml`): fields did not suggest what was typed before |

**Now:** none of it. There is no password store, no save or update prompt, no filling, no generator and no manager;
`passwords.open` is unknown to every parser.

Build it the Zendia way:

1. **A logins store in the core**, encrypted at rest, with its key in the OS keyring (Secret Service, Keychain,
   Credential Manager) and an optional primary password. Use the `logins` crate from Mozilla's
   `application-services` (MPL-2.0), the same store Firefox for Android and iOS use, so [sync](#firefox-account-and-sync)
   works on it directly.
2. **Capture and fill in the page** through the Automation World: find login forms (with and without `<form>`,
   username-only steps), report a submitted login to the core, fill on load and from a dropdown under the field.
   The prompts (save, update, never) are Freya surfaces anchored to the address bar, using the one permission and
   prompt style of [Web APIs](#web-apis). HTTP login prompts use the same store ([Web APIs](#web-apis)).
3. **Generator** for new-password fields, with Firefox's rules.
4. **Manager** in the Library or Settings: search, view, copy, edit, delete, add, never-save list, import from CSV and
   other browsers, export, breach alerts (Have I Been Pwned's breach list, as Firefox uses) and weak or reused
   password warnings.
5. **Addresses and cards** with the `autofill` crate, the same way.
6. **Form history**: fields suggest what was typed in them before (search boxes, names, emails), with a dropdown,
   delete-an-entry, and clearing with browsing data. The old Zendia had it off (`browser.formfill.enable: false`);
   Firefox and Chrome have it on and users expect it. Include it with a switch in Settings → Privacy, on by
   default unless the user decides otherwise. It syncs through Firefox's forms engine.
7. Match the old defaults: saving and filling on, `http` filling off, private-window capture on.

## Firefox account and sync

> **Ported (2026-12-09), phase 1:** a sandboxed `zendia-sync-server` (`Services/SyncServer`, protocol in
> `Libraries/SyncProtocol`) signs in as Firefox desktop over the WebChannel on the account page (`fxaccounts:fxa_status`,
> `can_link_account`, `login`, then `oauth_login` with PKCE and `keys_jwk`, as `FxAccountsWebChannel.sys.mjs` does),
> revokes the refresh token at once, keeps the session and keys only in the OS keyring, and syncs bookmarks, history,
> passwords, form history, addresses, cards, add-ons, prefs, open tabs, clients, `extension-storage`, Zen's `spaces`
> (record format v3) and Zendia's `zendia-prefs` and `zendia-extensions`. Devices register with Send Tab and Close
> Tab (Firefox's CryptoWrapper key bundles, Web Push `aes128gcm`); incoming commands are polled on each sync. UI:
> the account button (compact and multiple-toolbar top bars), one account row in the app menu beside Settings,
> Settings → Sync, Synced Tabs in the library and under History, synced tabs in address bar results, Send to Device
> in the tab menu, onboarding's sign-in. It is our own Rust, not application-services. Not done: pairing by QR code,
> push (autopush), phase 2's own OAuth client. Tests: 11 service tests (a loopback account/token/storage server) and
> the live suite `.rport/qa-ublock/qa_sync.py` against `fake_sync_servers.py` (sign-in, first sync, Send Tab both
> ways, sign-out; never Mozilla's servers).

**Goal (user, 2026-12-06):** people sign in with their Firefox (Mozilla) account and all their data syncs:
bookmarks, history, passwords, extensions, open tabs, settings, spaces, and the rest. **Now:** Zendia has no account,
no sync and no device features. Only the `account` and `cloud` icons exist.

### What the old Zendia did

It used Firefox 160's own account and sync (from the release's `omni.ja`: `FxAccounts*.sys.mjs`, `services-sync/*`),
plus Zen's Spaces engine (`~/zendia/src/zen/sync/*`) and Zendia's patches to the sync settings.

| Part | Old Zendia |
| --- | --- |
| Sign in | From the account button in the toolbar (kept in Zen's layout, `navigator-toolbox-js.patch`), the app menu, or Settings → Sync. It opens `accounts.firefox.com` in a tab with `context=oauth_webchannel_v1`. The page talks to the browser through Firefox's **WebChannel** (`FxAccountsWebChannel.sys.mjs`): `fxaccounts:can_link_account`, `fxaccounts:oauth_login`, `fxaccounts:fxa_status`, `fxaccounts:logout`, `fxaccounts:delete`, `fxaccounts:change_password`, `fxaccounts:sync_preferences`. It signs in as Firefox desktop's OAuth client (`5882386c6d801776`, `FxAccountsCommon.sys.mjs`). Pairing: sign in by scanning a QR code with Firefox on a phone (`FxAccountsPairing.sys.mjs`, `fxaccounts:pair_*`) |
| Account | Avatar, name and email (`FxAccountsProfile`), the device registered with a name (`FxAccountsDevice`), keys derived after sign-in (`FxAccountsKeys`), a "needs to sign in again" state |
| Push | Mozilla's push service (autopush) wakes the browser for incoming changes and device commands (`FxAccountsPush`) |
| Devices | Device list. **Send Tab** to another device (`https://identity.mozilla.com/cmd/open-uri`) from the tab and link context menus and the share menu; **Close Tab** on another device (`close-uri/v1`). A received tab opens with a notification |
| What syncs (defaults) | Bookmarks on, history on, passwords on, add-ons on, settings on, open tabs on, form history on (`services.sync.engine.*`). Addresses and payment cards did not sync by default (their autofill itself was on). Extensions' `storage.sync` data (`extension-storage`). The device list (`clients`). Open tabs skip `about:`, `resource:`, `chrome:`, `file:`, `blob:`, `moz-extension:` and `data:` URLs |
| Add-ons | The add-ons engine syncs which **addons.mozilla.org** add-ons are installed and enabled; another device installs them from AMO |
| Settings | Only prefs marked `services.sync.prefs.sync.*`. The old fork added Zen's: new tab placement, Ctrl+Tab rules, address bar behaviour and quick actions, space wrap-around, separate essentials, Glance rules, scroll to the selected tab, window drag from the page, the clear-tabs button, the loading indicator, the share display name (`prefs/zen/sync.yaml`, `share.yaml`) |
| Spaces (Zen) | A Sync engine "Spaces" (collection `spaces`, version 3, priority 8) with record kinds `container`, `space`, `tab`, `folder`, `split` and `layout`. Pinned tabs and essentials sync; normal tabs only with "Sync normal tabs" (`zen.spaces-sync.normal-tabs`, off). Records are canonical JSON compared by digest against the last upload (`zen-spaces-sync.json`). Built-in containers map to fixed ids. Deleting a space remotely asks the user first. The first sync plays an animation. It was on only in Twilight builds, off in releases (`services.sync.engine.spaces: "@cond"`) |
| When it syncs | 90 s after a change, every 10 min while active, every hour when idle (after 5 min) or with one device (`services.sync.scheduler.*`), and at once on a push |
| Settings UI | Settings → Sync: the account, device name, "Choose what to sync" (Zendia added **Spaces** and **Sync normal tabs**, `account-sync-mjs.patch`, `syncChooseWhatToSync-*.patch`), Sync now, last synced, Disconnect with "keep or delete this device's data" (`SyncDisconnect`) |
| Other surfaces | Tabs from other devices (Firefox View, the app menu), "Send to device" in menus, sync errors in the account menu |

### Build it the Zendia way

1. **A sync service.** A sandboxed Rust process, like AgentServer, holds the account, the keys and the network,
   launched and supervised by the UI process (`Architecture.md`, "Processes"). The browser core owns the account
   state and the commands (`account.sign_in`, `account.sign_out`, `sync.now`, `sync.set_engines`,
   `tab.send_to_device`, `tab.close_on_device`), and Freya draws them.
2. **Reuse Mozilla's Rust components.** `mozilla/application-services` is what Firefox for Android and iOS use:
   `fxa-client` (sign-in, profile, devices, Send Tab and Close Tab), `sync15` and `sync_manager` (the protocol, keys,
   scheduling), `places` (bookmarks and history), `logins` (passwords, encrypted at rest), `tabs` (open tabs on other
   devices), `autofill` (addresses and cards), `webext-storage` (extensions' `storage.sync`) and `push` (autopush).
   They are MPL-2.0. Used as unmodified crates they fit Zendia's BSD-2-Clause code, with their notices in the
   About → Licenses page. Engines they lack (add-ons, prefs, Zen's Spaces) are written in Rust on `sync15`'s engine
   interface.
3. **Sign-in, in two phases (user, 2026-12-06): reuse Firefox's client now, register Zendia's own with Mozilla
   later.** Mozilla's account server only accepts OAuth clients it knows.
   - **How the old Zendia and Zen do it.** They run no servers and registered nothing. They are Firefox underneath,
     so they sign in **as Firefox desktop** (client id `5882386c6d801776`) to Mozilla's servers
     (`accounts.firefox.com`, the token server and Sync storage), with Firefox's own code unchanged. The flow
     (`FxAccountsOAuth.sys.mjs`): open `accounts.firefox.com` in a tab with `context=oauth_webchannel_v1`, that
     client id, PKCE (`code_challenge`, S256), `access_type=offline`, the scopes `profile` and
     `https://identity.mozilla.com/apps/oldsync`, and a `keys_jwk` public key. The user signs in on Mozilla's page. The
     page sends `fxaccounts:oauth_login` with the code and state over the WebChannel. The browser trades the code for
     tokens, decrypts the Sync key that came wrapped for `keys_jwk`, and syncs. Zen only added its Spaces collection
     to the same storage.
   - **Phase 1: the same, in Rust.** `fxa-client` runs this flow (PKCE, `keys_jwk`, scoped keys) with Firefox
     desktop's client id as configuration. Firefox's id only takes its WebChannel redirect, so Zendia must answer the
     WebChannel on `accounts.firefox.com` only: listen for the page's `WebChannelMessageToChrome` events and reply
     with `WebChannelMessageToContent`, from the Automation World or a small engine seam (verify that the page reads
     replies made in another world). Also verify that Mozilla's page accepts Ladybird's user agent in this context;
     if not, send a Firefox user agent to `accounts.firefox.com` only. The data is the same as in Firefox, Zen and the
     old Zendia, so it all appears at once. Risk: this signs in as another product, which Mozilla tolerates for
     Gecko forks but can block.
   - **Phase 2: Zendia's own client.** Ask Mozilla's accounts team for an OAuth client for Zendia with the `oldsync`
     scope and scoped keys (there is no self-serve form for Sync access that we know of). Then only configuration
     changes: the client id, its redirect (an `oauth/success` page Zendia catches in the tab, or Zendia's own
     WebChannel), and the device type. Users sign in once more, because tokens belong to a client id. Their data stays
     on the account. Pairing by QR code with Firefox on a phone comes with it.
   - **Later, optional:** self-hosted `syncstorage-rs` and an account server for people who don't want Mozilla's.
4. **Local stores first.** Sync can only merge what exists locally. History and passwords have no store yet
   ([Profile data](#profile-data)). Bookmarks map Zendia's folders to Places' roots (toolbar, menu, other, mobile) by
   GUID. Each record keeps its sync GUID and change counter.
5. **Extensions.** Firefox add-ons sync by their AMO id, and cgx-webext installs them from AMO on the other device.
   **Chrome Web Store extensions are not in AMO**, so Firefox's add-ons engine can't carry them. Add a Zendia
   collection (for example `zendia-extensions`) for those, and keep both lists in one "Extensions" switch. Extension
   settings sync through `storage.sync` (`webext-storage`).
6. **Spaces, the same format as Zen.** Write the Spaces engine to Zen's record format (collection `spaces`, version 3,
   the six record kinds). Then one account shows the same spaces, pinned tabs, essentials, folders and splits in
   Zendia, the old Zendia and Zen Browser. Keep the remote-delete confirmation and "Sync normal tabs" (off).
   Containers: a space's container syncs as Zen's `container` record (name); Zendia's containers are by name.
7. **Settings.** Map each Zendia setting that matches one of the synced Zen prefs to the same pref name. Put
   Zendia-only settings in a Zendia collection, never in Firefox's prefs records, so other browsers aren't touched.
8. **Devices and tabs.** Register the device with a name (editable in Settings). Show tabs from other devices in the
   Library and in address bar results. Add "Send to device" to the tab and link menus and the share sheet. A received
   tab opens in the right space with a notification ([Notifications](#notifications)). Without push, check for
   commands on each sync.
9. **Keys and safety.** Account tokens and sync keys live in the OS keyring (Secret Service on Linux, Keychain,
   Credential Manager). Passwords stay encrypted at rest. Disconnect offers "keep or delete this device's data".
   Private windows never sync.
10. **UI.**
    - An account button: sidebar foot, compact top bar and app menu, with the avatar.
    - Settings → Sync: account, device name, choose what to sync (bookmarks, history, passwords, extensions, settings,
      open tabs, spaces with normal tabs, addresses, payment cards), Sync now with last synced, devices, disconnect.
    - Onboarding's "Move in" page gets "Sign in with your Firefox account" next to Import.
    - Errors (signed out, needs reauth, server down) show on the account button.

## Services

> **Ported (2026-12-07): uBlock and the Shield.** uBlock Origin is installed from addons.mozilla.org on first run
> while the Shield is on (`BrowserCore/src/ublock.rs`, `UI/Freya/src/ublock.rs`): one attempt per start, a failed
> one waits for the next start, a package that is not uBlock is not kept. The Shield switch (onboarding, and now
> Settings → Extensions) removes it without a prompt when off and installs it when on; removing uBlock by hand turns
> the Shield off and saves it, so it stays removed. The sample plugins no longer show in the real window.
>
> **Done (2026-12-11): uBlock in private windows.** Extensions are told about every window, each with its own tabs
> and active tab, private ones incognito (`extensions.rs`; it used to report one window with every tab as normal),
> and the Hub marks a private window's requests `incognito` for webRequest (`FORK.md`). A real uBlock Origin blocks in
> private windows as in normal ones, and hides ad boxes there (`qa_ublock_private.py`; on `127.0.0.2`, because
> EasyList turns generic element hiding off on `127.0.0.1` and `localhost`).
>
> **Done (2026-12-11): "Run in private windows".** As in Firefox, an extension runs in private windows only when
> allowed: a switch in its card (Settings → Extensions), off for new extensions and on for uBlock (as the old Zendia
> allowed it), disabled when the manifest says `"incognito": "not_allowed"`. Without it, cgx-webext hides private
> windows and tabs from `tabs.*`/`windows.*` (calls naming a private tab fail with "Invalid tab ID"), their events
> (focus moving to one reads as `WINDOW_ID_NONE`), their requests (webRequest, declarativeNetRequest, webNavigation),
> its toolbar clicks, commands and menu items there; the extension server runs none of its content scripts in a private
> document (the Hub says which are, `FORK.md`), and the window hides its toolbar button and site panel tile. The choice
> is kept with the extension's other data. Checked live with a probe extension (`qa_ext_private.py`).

| Service | Now | What to do |
| --- | --- | --- |
| PluginHost | **Removed 2026-12-23** (user decision). Built 2026-12-12: one `zendia-plugin-host` per plugin ran its Luau script in Luau's sandbox; the UI process (`plugins.rs`) started and stopped them, checked each request against the manifest's capabilities, and fed the core their commands, keys and declared panels | — |
| InputServer | Placeholder, exits at once. The vim engine runs in the UI process | Tracked in `VimParity.md` and `Architecture.md` |
| Extension compatibility (from the old fork's patches) | The old fork made extensions see a normal Firefox: `runtime.getBrowserInfo` answered "Firefox" with the Firefox version (`ext-runtime-js.patch`), AMO compatibility and the blocklist checked the Firefox version (`AddonManager-sys-mjs.patch`, `Blocklist-sys-mjs.patch`), `tabs.query` saw the tabs of **every space**, not only the open one, and skipped Zen's empty tabs (`ext-browser-js.patch`, `ext-tabs-base-js.patch`), and only signed add-ons installed (`xpinstall.signatures.required`) | Checked 2026-12-11. `runtime.getBrowserInfo` now tells a Firefox extension it runs in Firefox 140 (vendor Mozilla; it said "Ladybird 0.1", which extensions read as a Firefox too old for anything). Extensions see the tabs of every space of a window. Zendia has no placeholder tabs (a new tab opens the address bar first). Open: Mozilla signatures are not verified (the server reads the add-on id from the signing certificate only); store installs come from addons.mozilla.org over HTTPS |
| ExtensionServer and uBlock | Ported 2026-12-07 (see above) | — |
| Share | **Decided 2026-12-11: no share server.** `share.open` copied a made-up `share.zendia.app` link that led nowhere; now it copies what there is to share at once: a page's address, or a folder's or space's pages as a Markdown list, with a "Link copied" or "Links copied" toast (`share::shared_text`). A Zen share link opened in a tab no longer gets a preview card over it: the card showed a made-up sample space; the link's own page loads | — |

## Menu entries with no command

> **2026-12-10:** every entry below now has a command except Look Up (macOS only); Customize Toolbar followed on
> 2026-12-11. A unit test (`every_menu_row_runs_a_known_command`) keeps it that way.

Each of these is in a built-in menu, but no parser knows its command name. Clicking it logs "stub backend does not
handle command".

| Entry | Command | Menu | What it should do |
| --- | --- | --- | --- |
| Developer Tools | `devtools.toggle` | App menu | See [Developer tools](#developer-tools) |
| Task Manager | `task_manager.open` | App menu | See [Developer tools](#developer-tools) |
| Passwords | `passwords.open` | App menu | See [Profile data](#profile-data) |
| Keyboard Shortcuts | `help.shortcuts` | App menu | Open the shortcuts list (which-key "all keys" for vim, a shortcuts page for standard keys) |
| Release Notes | `help.release_notes` | App menu | Open Zendia's release notes page |
| Report Website Issue… | `page.report_issue` | App menu, page context menu | Upstream's report review (`WebCompatReportReview.cpp`, `view_report_website_issue`, `post_report`) or a Zendia issue form |
| Customize Toolbar... | `toolbar.customize` | App menu | **Done (2026-12-11)**: a panel (`ui/chrome/toolbar_customizer.rs`) lists the current layout's buttons by place, each with a switch and up/down; Restore Defaults. Kept in `settings.json` (`toolbar_hidden`, `toolbar_order`); the address bar and the menu cannot be taken off (`qa_toolbar_customize.py`). Zen drags buttons to a palette instead |
| Take Screenshot... | `page.take_screenshot` | Page context menu | Open the screenshot tool. It exists as `site.screenshot` (`ViewRequest::ScreenshotOpen`), so the menu only needs to use that command |
| Look Up | `page.look_up` | Selection context menu | macOS dictionary |
| Copy Link to Highlight | `page.copy_link_to_highlight` | Selection context menu | See [Platform features](#platform-features) |

## Zen features with no plan

These were in the old fork but are not in `FreyaUIPort.md`'s inventory.

> **Ported (2026-12-07): import and default browser.** Import from Zen (spaces, essentials, folders, pinned tabs),
> Firefox, Chrome, Chromium, Brave, Edge, Opera, Vivaldi, Arc (sidebar spaces), Dia and, since 2026-12-26, Ardia (spaces and tiles), per profile or "All
> profiles", plus bookmark HTML/JSON and password CSV files; bookmarks as collapsed pinned folders (250 tabs, depth
> 5); Chromium v10/v11 and Firefox `key4.db` passwords decrypted in Rust into Zendia's encrypted store (`import/`,
> `stub/import.rs`, `ui/import/`). Other browsers are scanned only when the import dialog or onboarding shows them.
> Default browser: `xdg-settings` + `mimeapps.list` behind `DefaultBrowserBackend`, Firefox's startup check
> (`DefaultBrowserCheck.sys.mjs`: skipped on first run, "Always check"), the glass prompt, Settings → General and
> the command palette. Cookies (2026-12-08) come from Firefox-family profiles (Firefox, Zen), default context only, into
> the engine's cookie jar through a seam (`zendia_import_cookies`); Chromium browsers' cookies are not imported, as in
> Firefox.

| Zen module | What it did | Now | Suggestion |
| --- | --- | --- | --- |
| `live-folders` (2,069 lines: `ZenLiveFoldersManager`, `RssLiveFolder`, `GithubLiveFolder`) | Folders in the sidebar that fill themselves from an RSS feed or GitHub (issues, PRs) and refresh | Nothing | **Not ported (user decision, 2026-12-07).** |
| `sync` (2,027 lines: `ZenSpacesSync*`) | Synced spaces, pinned tabs and essentials through Firefox Sync | Nothing. There is no sync at all | See [Firefox account and sync](#firefox-account-and-sync) |
| `kbs` (`ZenKeyboardShortcuts`) | Settings page to see and change every shortcut | Nothing. The keymaps are files (`Base/res/keyboard/*.toml`) | A "Keyboard Shortcuts" settings group that edits the user's standard keymap. It also gives `help.shortcuts` a target |
| `migration` (`ZenProfileMigrators`) and Firefox's importers | Import bookmarks, history, passwords and cookies from other browsers | The onboarding "Move in" page calls `import.start`, which logs "browser migrator not connected yet" | Importers for Firefox, Chrome, Chromium, Brave, Edge, Opera, Vivaldi, Arc and Dia (the old fork added Dia, `ChromeMigrationUtils-sys-mjs.patch`) and Zen profiles **with their spaces** (`ZenMigrationUtils`, `ZEN_SPACES`), picking which profile, plus bookmark HTML and password CSV files. The old fork imported bookmarks as pinned folders, up to 250 tabs (`zen.migration.bookmarks-as-pinned-folders`) |
| Default browser | Firefox's default browser check and setting | `import.set_default_browser` logs "OS default browser integration not connected yet". `default_browser_*` Hub messages are ignored | `xdg-settings` on Linux (upstream reference: `DefaultBrowserLinux.cpp`), plus the platform calls |
| `common/ZenUpdates.mjs` | **The old Zendia had no updater**: it was built with `--disable-updater` (`configs/common/mozconfig`: "Zendia has no update server yet"). Zen's module only showed a sidebar notification after the version changed, linking to the release notes (`zen.updates.last-version`, `zen.updates.show-update-notification`) | `about_update_status` is fixed to "Up to date"; the sidebar notification is drawn but only the gallery fills it | Match the old: the "updated to {version}" notification with release notes after an upgrade. A real updater is new work that users need: packages update themselves (Flatpak, distribution packages), and macOS and Windows need an updater with signed updates; see [macOS, Windows and packaging](#macos-windows-and-packaging) |
| `mods` | Zen mods (CSS for the browser UI) and their marketplace | Nothing | **Not ported (user decision, 2026-12-10).** |
| `urlbar/ZenUBResultsLearner` | Address bar learns which result you pick | **Done (2026-12-11)**: `BrowserCore/src/results_learner.rs`, Zen's rules (a picked action +1 up to 5, each action shown and passed over −1 down to −5; a learned action is what Enter runs, unless an address was typed; others sit right after the first result, lower by their score), kept in `address-bar-learner.json` (`qa_results_learner.py`). Actions also keep their place when search suggestions fill the list, as Zen's suggested indexes do (they used to fall below them, out of sight) | — |
| `library/ZenLibraryDragAndDrop` | Drag between Library sections | Check against the fork | Add to the Library parity checks |
| Window drag (`window-drag/nsZenWindowDragUtils`) | Native window moving from Zen's chrome | Freya's own window drag | No gap known. Check on macOS and Windows |

## Ladybird internal pages

> **Ported (2026-12-07):** going to `about:history`, `about:downloads` or `about:bookmarks` (address bar, URL commands)
> opens that Library section instead of an empty page (`address_bar::internal_page_library_section`). `about:version`
> stays the engine's page (the About dialog's "Your rights" links to it). Also answered now:
> `app_open_urls_in_new_tabs` (background tabs) and `app_activate_or_open_tab_with_url` (select an open non-private tab
> with that URL, else open it); nothing in the engine sends them yet. Still open from "Page requests":
> `app_open_navigation_in_new_tab`/`_window` (they carry `PreparedNavigationDescriptor`, which needs LibWeb's whole
> navigation wire format in Rust). Popup windows and their `view_resize_window` and friends are done (2026-12-11, see
> [Page requests](#page-requests-freya-ignores)).
>
> **Added (2026-12-30):** `about:extensions` opens Settings → Extensions & Services from the address bars and
> `navigation.load_url` (`address_bar::is_about_extensions`). Ladybird's page lists the engine's own registry, where
> Zendia's extensions are not. Paths that open a tab directly (`Command::TabNew`, URLs given at launch, links inside a
> page) still load the engine's pages.

`FreyaUIPort.md` keeps Ladybird's internal pages as upstream ships them. Some of them only work when the UI answers
them as web UI pages. Upstream's Qt registers `history`, `downloads`, `bookmarks` and `version` (`register_page` in
`UI/Qt/Application.cpp` and `Bookmarks.cpp`), and serves them through `web_ui_opened`, `web_ui_message`, `web_ui_closed`,
`add_web_ui_page`, `send_web_ui_message` and `web_ui_consume_user_activation`. Freya handles none of these, so those
pages load without data.

`about:settings`, `about:newtab`, `about:certificate`, `about:crashes` and `about:support` are served inside the Hub
(`Libraries/LibWebView/WebUI`) and should work. Check them live.

What to do: redirect `about:history`, `about:downloads` and `about:bookmarks` to the matching Library section, or answer
them as web UI pages from the core. `about:version` can point to the About dialog.

## Settings

> **Ported (2026-12-07): the Search group** (`SettingsGroupId::Search`, `ui/settings/search.rs`): the default search
> engine (every built-in engine, through `settings.set_search_engine`) and Firefox's "Search engine suggestions" options
> (moved out of Look and Feel), with Reset defaults. Still open in Search: search shortcuts (keywords, add/remove
> engines, restore defaults) — done too: every engine has a keyword (built-in ones `@name`), `<keyword> <terms>` in the
> address bar searches it, engines can be added (name, URL with `%s`, keyword) and removed, "Restore Default Search
> Engines", Firefox's "Duplicate Keyword" refusal (`search_engines.rs`, `stub/search_engines.rs`).
>
> **Ported (2026-12-07): Keyboard Shortcuts** (`SettingsGroupId::Shortcuts`, `BrowserCore/src/shortcuts.rs`,
> `ui/settings/shortcuts.rs`), Firefox's `about:keyboard` that the old Zendia used: every standard shortcut by
> category, search, Edit ("Press new key:", "Invalid" by Firefox's rules), Clear, Restore, Restore defaults with its
> question, and "Remove another shortcut?" when the key is taken. Saved to `<profile>/shortcuts.json`, applied at
> once to the key table and to menu hints; Help → Keyboard Shortcuts opens it in standard mode (vim keeps which-key).
> Escape alone cancels recording (Firefox would record it). General → Startup now has "Open previous windows and
> tabs". **Privacy & Security (2026-12-08):** Firefox 160's page in Zendia's style: Enhanced Tracking Protection (the
> engine's content blocker beside the Shield, with exceptions), Global Privacy Control (on, as the old Zendia had it),
> cookies and site data with sizes, "Delete cookies and site data when Zendia is closed" with exceptions, history
> modes, the Clear Recent History dialog (Ctrl+Shift+Delete: time ranges, history, cookies and site data, cache, form
> data, site settings, with the engine's size estimates), HTTPS-Only Mode (applied where Zendia controls navigation),
> DNS over HTTPS (Firefox's protection levels and providers, onto the engine's DNS settings), per-site permission lists
> and certificates; engine side through the seam in `FORK.md`. A home page (2026-12-11, Settings → General → Startup):
> new windows and Alt+Home open it, and "New tabs open" can choose it over the address bar; empty, the address bar
> opens as in Zen. Private windows never open it (`qa_home_page.py`).

Zendia's settings window has these groups: Look and Feel, Tab Management, Spaces, Glance, Vim, Agents, Web Chat,
Downloads, Extensions. Compared with the old fork, none of these exist yet:

- **General and startup.** Restore the previous session (the key exists but is unused), home page, new tab page,
  language, fonts and default zoom.
- **Search.** Default engine, the engine list, suggestions on or off. `search_engine` exists in the model with no
  settings page.
- **Privacy and security.** Cookies and site data, clear on exit, tracking protection (Ladybird's content blocker),
  HTTPS-only, DNS over HTTPS, permissions per site (the site panel covers only the current site), certificates.
- **Passwords and autofill.** See [Profile data](#profile-data).
- **Keyboard shortcuts.** See [Zen features with no plan](#zen-features-with-no-plan).
- **Updates and default browser.** See above.
- **Sync.** The Firefox account, what to sync and devices. See [Firefox account and sync](#firefox-account-and-sync).

Ladybird's `about:settings` has some of these (search engine, autoplay, DNS, privacy). Decide whether Zendia links to it
for now or draws them natively. The native-UI rule in `FreyaUIPort.md` suggests drawing them natively.

## Icons

Many of these features are new surfaces (dialogs, windows, panels, prompts) and need icons the set does not have yet.
They follow `IconGuide.md`: name the meanings before UI work (section 9, rule 1), never borrow an icon that means
something else (rule 2), use a text label where no picture is clear, and keep menus to section 5. The More Tools and
Help groups of the app menu have no icons, so "Developer Tools", "Task Manager" and "Keyboard Shortcuts" stay text
there. Their windows, panels and settings headers need icons. Brand marks (uBlock, GitHub, chat sites, other browsers
in Import) are logos, never redrawn. Opposites mirror each other; blocked or off states use the Slash variant.

The set has 169 meanings (2026-12-06, `Meta/icons/interface.py`). "Reuse" means the meaning already exists and is the
same meaning. "New" is to be drawn.

| Feature | Reuse | New meanings | Notes |
| --- | --- | --- | --- |
| Developer tools | `code` (View Source: "Source code"), `storage`, `cookies`, `eyedropper`, `screenshot`, `close`, `settings` | `developer-tools` (the tools: banner, panel tab, settings header), `inspect` (pick an element: pointer over a dashed box; `pointer` is the Vim pointer and must not be borrowed), `console`, `network` (requests), `performance` (a pulse line; must differ in shape from `speed-limit`), `compositor-layers` (stacked sheets; the space icon `layers` must not be borrowed), `task-manager`, `system-process` (a browser process that isn't a page, in the Task Manager list) | `network` animates while recording, and is shared with the agent's network tool steps. Debug dumps live in a menu and need none |
| Print and Save Page | `print`, `save`, `document`, `chevron-left`, `chevron-right` | `orientation-portrait`, `orientation-landscape` (a mirrored pair), `pdf` (the Save to PDF destination; also an attachment kind beside `document` and `archive`) | Paper size, margins, scale, copies, two-sided: text controls |
| Fullscreen | `fullscreen`, `fullscreen-exit` | — | The "press Esc" notice uses the site's favicon and text |
| Picture-in-picture | `picture-in-picture`, `play`, `pause`, `previous`, `next`, `sound`, `sound-off`, `close`, `fullscreen` | `picture-in-picture-exit` (mirrors `picture-in-picture`, for "Exit Picture in Picture" and the media card while in PiP), `back-to-tab` (the PiP window's "back to tab"; not `pop-out`, which is its opposite), `captions` (with Slash when off; no "CC" letters), `seek-back`, `seek-forward` (a mirrored pair; no digits), `playback-speed`, `minimize-pip` only if the PiP window's Minimize must differ from close (otherwise reuse `minimize`) | The hover toggle over videos uses `picture-in-picture` as a glass icon |
| Media controls | `play`, `pause`, `previous`, `next`, `sound`, `sound-off`, `picture-in-picture`, `close`, `camera`, `microphone` and their Slash variants | `now-playing` (the musical notes rising from the card's icon), drawn as an animated icon with Reduce Motion support | The card's icon is the tab's favicon |
| Notifications | `notifications`, `notifications-blocked`, `settings` | `do-not-disturb` (holding notifications in focus mode or fullscreen) | The notification itself shows the site's own icon |
| Web APIs and permissions | `camera`, `microphone`, `screen-share`, `location`, `notifications`, `storage`, `midi`, `serial-port`, `open-app`, `key` and their Slash variants | `in-use` indicator states are the same icons, animated (a soft pulse) while active; `passkey` (WebAuthn: a key with a person), `security-key` (a USB key, for "touch your key"), `share-sheet` is **not** needed: Web Share uses `share`; `drm` (protected content: a play mark with a lock; not the plain `lock`), `wake-lock` only if it gets a visible indicator, `gamepad` (the permission row), `protocol-handler` (a site handles links of a kind, e.g. mailto) | Every permission prompt and the site panel use the same icon per permission |
| Page dialogs and pickers | `info`, `warning`, `error`, `success`, `eyedropper`, `folder`, `document`, `image` | `calendar` (date and time inputs), `clock` only if time inputs need one apart from `schedule` ("Scheduled for later") | JavaScript dialogs show the site's favicon and no extra icon. Tooltips and validation bubbles use none, or `warning` |
| HTTP login prompt and passwords | `key`, `copy`, `account`, `lock` | `show-password` (an eye; its Slash variant hides), `generate-password`, `autofill` (fill a form), `address-card`, `payment-card` | Sparkles stay for AI only, so `generate-password` is not sparkles |
| History, sessions, clearing data | `history`, `delete`, `cookies`, `storage`, `downloads`, `key` | `restore-session` (not `restore`, which is the window's size, nor `reload`), `reopen-closed` (one meaning for a closed tab or window), `cache` (cached files, in "Clear browsing data") | — |
| Main agent | `capture-full-page`, `capture-visible`, `tool`, `restart`, `error` | `capture-region` (completes the capture family), `network` (shared with developer tools) | AgentServer down: `error` with Restart |
| Web chat Ask | `web-chat`, `put-back`, `account`, `attach`, `image`, `send` | `tabs` (several tabs, for "Ask about tabs"; `tab` is one tab). A replying state for each site in the strip: an animation of `web-chat`, not a new drawing | The Ask submenus use the chat sites' logos |
| Spell checking, translation, languages | `translate` | `spelling` (settings), `languages` (the settings header; `translate` means translating a page) | The address bar's translate button uses `translate` with an active state |
| Crashes | `reload`, `retry`, `error` | `page-crashed` (the crash overlay and the crash reports list) | — |
| Services | `extension`, `tracking-protection` (Slash when the shield is off), `share`, `link`, `copy` | — | uBlock shows its own logo |
| Zen features | `feed`, `folder`, `keyboard`, `import`, `update`, `restart`, `whats-new`, `cloud`, `account`, `reset`, `warning` | `live-folder` (a folder that fills itself: a folder with a feed wave cut out), `refresh-feed` (fetch new items now; `reload` is for the page only), `sync` (two arrows in a circle, turning while syncing; Slash or `warning` on errors), `send-to-device`, `device-desktop`, `device-phone`, `device-tablet` (the device list and Send Tab), `synced-tabs` (tabs from other devices), `record-shortcut` (the shortcuts editor's "press keys"), `default-browser` | GitHub and other browsers are brand logos |
| Settings headers | `search`, `key`, `keyboard`, `update`, `home` | `general`, `startup`, `privacy` (distinct from `tracking-protection` and `lock`), `languages`, `accessibility`, `sync`, `developer-tools` | IconGuide section 9 already asks for "each settings page's header" |

About 45 new meanings in all. Add them to `IconGuide.md`'s "Meanings to create" table when each feature's plan
starts, draw them in `interface.py`, and check them in the gallery's Icons section (metaphor test with labels hidden,
on glass, at 12 to 32 px).

## macOS, Windows and packaging

> **Ported for Linux (2026-12-08):** `Meta/zendia.py package local|appimage|flatpak|tarball` (local install into
> `~/.local/opt/zendia` with the `.desktop` file for `http`, `https` and HTML, hicolor icons from Zendia's own emblem,
> AppDir, Flatpak manifest, tarball with `.sha256`); the updater behind one `UpdateBackend` interface (local install and
> AppImage: download, SHA-256 check, atomic swap with rollback, relaunch restoring the session; Flatpak and distro
> packages: "Updates are managed by your operating system"; `DisableAppUpdate` policy), Firefox's 12-hour cadence and
> texts. The feed URL comes from `ZENDIA_UPDATE_FEED_URL` or the install's `share/Lagom/update-feed-url`.
>
> **Release server (2026-12-12): GitHub Releases** of `Planckify-Labs/zendia-desktop`. Each release carries its
> packages and `update-feed.json` (`Meta/zendia.py release-feed --dir <packages>`, which writes the URLs, SHA-256 and
> sizes); AppImages and local installs read
> `https://github.com/Planckify-Labs/zendia-desktop/releases/latest/download/update-feed.json` by default
> (`DEFAULT_UPDATE_FEED_URL`; a build can set another with `ZENDIA_UPDATE_FEED_URL_DEFAULT`). Publishing a release
> there is the user's step. The `.AppImage` is built and checked here (`appimagetool` from AppImage's releases):
> `qa_appimage.py` (it runs on its own engine and services from inside the image) and `qa_appimage_update.py` (it finds
> a newer release in a feed, downloads and checks it, replaces its file and restarts with the session). Not built
> here: a `.flatpak` bundle (`flatpak-builder` and its runtimes are not installed; the manifest is generated and
> checked); macOS and Windows backends wait for the Linux-first decision below.

**Decision (user, 2026-12-06): build and release for Linux only for now; Windows likely comes next, once the features
are good on Linux; macOS after that. Design every platform-facing feature for all three, as the old Zendia had them.** Each feature that talks to the OS goes through one interface in the core or
the UI adapter, with the Linux backend built now and the macOS and Windows backends added later without changing
the feature. The interfaces this document calls for:

| Interface | Linux backend now | macOS and Windows later (as in the old Zendia) |
| --- | --- | --- |
| Window backdrop | Compositor blur behind a transparent window, opaque fallback | `NSVisualEffectView` material; Mica or Acrylic |
| Notifications | freedesktop `org.freedesktop.Notifications` (D-Bus), Zendia toast fallback | `UNUserNotificationCenter`; Windows toasts |
| Media keys and Now Playing | MPRIS (`org.mpris.MediaPlayer2`) | `MPNowPlayingInfoCenter` and remote commands; System Media Transport Controls |
| Keyring (sync tokens, password key) | Secret Service | Keychain; Credential Manager |
| Default browser and URL handlers | `xdg-settings`, `.desktop` `MimeType`, `xdg-open` for external links | Launch Services; Windows default apps and registry |
| Screen sharing picker | XDG ScreenCast portal (PipeWire) | ScreenCaptureKit; Windows Graphics Capture |
| Geolocation | GeoClue | Core Location; Windows Location |
| Screen wake lock | XDG Inhibit portal | IOPMAssertion; `SetThreadExecutionState` |
| Spell checker | Hunspell or Enchant | `NSSpellChecker`; Windows spell checking API |
| Dictionary Look Up | — (no system service) | macOS dictionary panel |
| File and save pickers | XDG FileChooser portal | `NSOpenPanel`/`NSSavePanel`; `IFileDialog` |
| Print | CUPS or the XDG Print portal, Save to PDF | `NSPrintOperation`; Windows print dialog |
| Drag out of the window | XDND and the Wayland data-device | `NSDraggingSession`; OLE `DoDragDrop` |
| Touchpad gestures | libinput pan and pinch (Wayland pointer gestures, XInput 2.4 on X11) | native swipe and magnify events, with Zen's override of the system's swipe; Precision Touchpad |
| Web Share sheet | Zendia's own sheet (Linux has no share portal) | `NSSharingServicePicker`; Windows Share |
| Packaging and updates | Install with `.desktop` and icons, Flatpak, AppImage | Signed and notarised app; installer with signing; signed updates |

Everything above was measured on Linux. The old Zendia also shipped for macOS and Windows (`~/zendia/configs/{linux,macos,windows}`),
with these platform parts:

| Part | Old Zendia | Now |
| --- | --- | --- |
| Window backdrop | macOS: the window is an `NSVisualEffectView` with a chosen material (`zen.widget.macos.window-vibrancy` on, `window-material` 1, Zendia's `nsCocoaWindow-mm.patch`, `VibrancyManager-mm.patch`). Windows: Mica behind the window (`widget.windows.mica` on, `toplevel-backdrop` 2) | Zendia's window glass shows the desktop through a transparent window and relies on the compositor's blur (tested on Hyprland, `LiquidGlassPort.md`). Nothing asks macOS or Windows for a blurred backdrop, so there the desktop would show through sharp. Ask the platform for it (macOS `NSVisualEffectView`, Windows Mica or Acrylic; the `window-vibrancy` crate does both), or fall back to the opaque window (`ZENDIA_WINDOW_GLASS=0`) |
| macOS swipe gestures | Zen took the two-finger swipe from the system so the browser's own back and forward and space swipes win (`zen.widget.macos.override-system-swipe-gestures` on) | See [Touchpad gestures](#touchpad-gestures); macOS needs the same override |
| macOS native popovers | Panels drawn as native popovers (`widget.macos.native-popovers` on) | Zendia draws its own menus and panels in Freya by design; no change |
| Platform services | Notifications, media keys and Now Playing, keychain, default browser, dictionary Look Up, spell checker, screen capture picker on each platform | Covered in their sections; each needs its macOS and Windows backend as well as Linux's |
| Windows accessibility | A patch to Firefox's IAccessible2 layer (`ia2AccessibleComponent-cpp.patch`) | See screen readers in [Platform features](#platform-features) |
| Packaging | Linux: a local install into `~/.local/opt/zendia` with a `.desktop` file registered for `http`, `https` and HTML (`scripts/release-local.sh`), Flatpak (`build/flatpak`, `scripts/prepare-flatpak-release.py`) and AppImage (`build/AppDir`). macOS: a signed app with the hardened runtime (`security/mac/hardenedruntime/*.patch`, `tools/signing/macos`). Windows: an NSIS installer and uninstaller with signing (`browser/installer/windows/nsis/*.patch`, `build/windows`, `build/signing`). Update files (MAR) signed (`scripts/mar_sign.sh`), though the updater itself was off | `Meta/zendia.py` only builds, runs, opens the gallery and checks. No install, no `.desktop` file, no Flatpak, AppImage, macOS app or Windows installer, no signing |
| Upstream Ladybird on macOS and Windows | — | Not checked here: whether upstream's engine and Hub, and Zendia's services, build and run on macOS and Windows today. Check before planning those releases |

What to build: now, a `package` command in `Meta/zendia.py` for Linux (install with `.desktop` and icons, Flatpak,
AppImage) and the updater for it. Next, Windows (installer with default-browser registration, signing, updates), behind the
interfaces above; then macOS (app bundle, signing, notarisation). Before the Windows work starts, check that upstream's
engine, Hub and Zendia's services build and run on Windows.

## Firefox's AI features

**The old Zendia used none of them.** It switched every one off (`~/zendia/prefs/firefox/ai.yaml`:
`browser.ml.enable`, `browser.ml.chat.enabled`, `.sidebar`, `.menu`, `.shortcuts`, `.shortcuts.custom`,
`browser.ml.linkPreview.enabled` and the AI settings page `browser.preferences.aiControls`, all false). Its own agent
and web chat panel did that work instead. Here is what Firefox 160 offers, for the record:

| Firefox feature | What it does | In the old Zendia | Zendia's own equivalent |
| --- | --- | --- | --- |
| AI chatbot sidebar (`browser.ml.chat`) | A chat site (ChatGPT, Claude, Gemini, Copilot, Le Chat) in the sidebar, an "Ask AI" button on selected text, and "Ask an AI chatbot" in the context menu (summarize, explain, simplify, quiz) | Off | The web chat panel and the Ask menus (see [Web chat Ask](#web-chat-ask)) |
| Link previews (`browser.ml.linkPreview`) | Long-press or Shift+Alt over a link shows a card with the page's title, picture and three key points written by an on-device model | Off | Glance previews the page itself, without AI key points |
| Smart tab groups (`browser.tabs.groups.smart`) | Suggests a name for a tab group and which tabs belong in it, with an on-device model | Off: Firefox's tab groups were off (`browser.tabs.groups.enabled`) because Zen has spaces and folders | Spaces, folders, space routing |
| Smart Window (`browser.smartwindow`) | A newer AI window: chat beside the page, memories from history, automatic tab groups, smart form filling, answers in search | Off (off in Firefox too) | The agent |
| Page Assist (`browser.ml.pageAssist`) | Asks questions about the current page | Off | The agent and web chat Ask |
| PDF alt text (`pdfjs.enableAltText`) | Writes alt text for images added to a PDF, with an on-device model | The editor's option was on, but the AI engine it needs was off | — |
| ML API for extensions (`extensions.ml.enabled`) | Lets extensions run Firefox's on-device models | No effect without the AI engine | — |

**Recommendation:** don't port these. Every one was off in the old Zendia, and its agent and web chat cover the
same ground. Link previews with key points are the one idea Zendia lacks; if wanted, it would be a new agent
feature on top of Glance, not a port. Translation is a separate engine and stays in
[Platform features](#platform-features).

## Profiles

> **Ported (2026-12-08):** every Zendia store and the engine's data live in the active profile
> (`$XDG_DATA_HOME/zendia/profiles/<id>`), chosen by `--profile`, `--profile-path`, `-P`/`--ProfileManager` or the
> Liquid Glass picker (shown when two profiles exist and "use without asking" is off); `about:profiles` and Settings →
> General → Manage Profiles (create, rename, delete with or without files, default, launch); a second copy on the same
> profile hands its URLs to the running one. The first profile, "Default (release)", copies the old Zendia files and
> the engine's earlier data (cookies, site storage, permissions; the `developer` or `default` engine profile, whichever
> was used last) once, so nobody is signed out by the update.
>
> **Redesigned (2026-12-23):** what people see of profiles is new, and described in [Profiles.md](Profiles.md). The first
> profile is "Personal" now, and the default is opened without asking unless "Ask at startup" is on.

| Part | Old Zendia | Now |
| --- | --- | --- |
| Profiles | Firefox's classic profiles: `-P` or `--ProfileManager` opens the profile picker (create, rename, delete, pick at start, "use without asking"), `-profile <dir>` runs a given folder, and `about:profiles`. The old fork named the first profile "Default (release)" (`nsToolkitProfileService-cpp.patch`) | The engine takes `--profile <name>` and `--profile-path <dir>` (Freya passes the Hub its arguments). **But Zendia's own data does not follow the profile:** the layout, session, bookmarks, onboarding, yank ring, downloads and settings files all live in one fixed `$XDG_CONFIG_HOME/zendia/` (`session.rs`, `shell_layout.rs`, `yank_webchat_actions.rs`, ...). Two profiles would share them. There is no profile picker |
| Firefox's newer profile switcher | Off in the old fork (`browser.profiles.enabled: false`): profiles in the app menu with avatars and colours (`SelectableProfileService`) | — |

What to build: one profile directory in the core that every store takes its path from (engine data, Zendia's
files, the sync service's state), set by `--profile`/`--profile-path` or the picker. A small Freya profile picker
for `-P` and when a second profile exists (create, rename, delete, pick, "use without asking"). Running a second
copy on the same profile hands the URLs to the running one, as the Hub already does.

## Already ported

Every other module of the old fork has a counterpart. Differences in look and behaviour are tracked in the documents
named at the top, not here.

| Old fork | Now |
| --- | --- |
| `ui/` (dock frame, agent panel, follow, motion, model card, instructions, agent tables and pages, agents panel, buttons, web chat panel and menu, statusline, mascot, which-key, explorer, toolbar focus, region picker, window mode, picker, hints, markdown, theme, tab motion, library keys) | `UI/Freya/src/ui/*`, phases 0 to 13 of `FreyaUIPort.md` |
| `agent/` (detect, harness, tools, server, network, loop, work, handoff, instructions, log, roster, UI pages) | `Services/AgentServer`, `UI/Freya/src/agents.rs`, `ui/agent/*`. Gaps in [Main agent](#main-agent) |
| `webchat/ZendiaWebChats`, `Icons`, `Dictation`, `actors/ZendiaDictation*` | `BrowserCore/src/webchat.rs`, `UI/Freya/src/dictation.rs`, `ui/agent/dictation_ui.rs` |
| `webchat/ZendiaWebChatAsk`, `Prompts`, `actors/ZendiaWebChatChild` | Menus and prompts only. See [Web chat Ask](#web-chat-ask) |
| `captcha/ZendiaCaptchaWatch*`, `core/ZendiaCaptcha` | `BrowserCore/src/captcha.rs`, `automation_world.js` |
| `core/*`, `config/*`, `plugins/*`, `actors/ZendiaKeys*`, `actors/ZendiaPopup*`, `Zendia.sys.mjs` (vim engine, keymaps, jump labels, text objects, yank, panes, windows, scroll, visual) | `Libraries/Keymap`, `BrowserCore/src/*_actions.rs`, `vim_keys.rs`, `automation_world.js`. Gaps in `VimParity.md` |
| `actors/ZendiaUiChild` (bridge for agent HTML pages) | `AgentHtmlPageCard` and `ui_bridge_prompt` in `agents.rs` |
| `ublock/ZendiaUblock` | Not ported. See [Services](#services) |
| Zen `common` (UI manager, toolbars, sidebar, menubar, toasts, sidebar notification) | `ui/chrome/*`, `toasts.rs`. The sidebar's update notification is drawn, but only the gallery fills it, because there is no update check (see [Zen features with no plan](#zen-features-with-no-plan)) |
| Zen `tabs`, `folders`, `spaces`, `split-view`, `glance`, `compact-mode`, `space-routing`, `library`, `media` (UI), `downloads` (arc), `urlbar`, `welcome`, `about` | `ui/chrome/sidebar`, `ui/spaces`, `ui/page`, `ui/library`, `ui/chrome/address_bar`, `ui/onboarding`, `ui/chrome/about.rs` |
| Zen `drag-and-drop` (tab dragging) and `window-drag` | Freya sidebar and window drag. Dropping into pages is in [Platform features](#platform-features) |
| Zen `sessionstore` | Partly. See [Profile data](#profile-data) |
| Zen `share` (confirm popup) | UI done. The service is a stub (see [Services](#services)) |

## Suggested order

**Must-have** comes first (user, 2026-12-06): what people need every day to use Zendia as their only browser.

Must-have:

1. Page dialogs (`alert`, `confirm`, `prompt`, "Leave page?"), the file picker for uploads, colour and date pickers.
2. Passwords: save, update, fill, generate, the manager, import. Address and card autofill. Form history. The HTTP
   login prompt.
3. History recording, and session restore at startup (on by default, as in the old Zendia).
4. New Window and New Private Window.
5. Notifications, and camera, microphone and location with a device picker and the in-use indicator.
6. Fullscreen: page fullscreen, and the chrome hidden in F11 fullscreen.
7. Touchpad gestures: two-finger swipe back and forward, pinch zoom, scroll phases.
8. Media controls on real playback, media keys, wake lock. Picture-in-picture.
9. Import from other browsers (bookmarks, history, passwords, Zen spaces), and default browser.
10. Firefox account and sync: sign in as Firefox first (phase 1), every engine including passwords and Spaces in Zen's
    format, devices and Send Tab.
11. Spell checking, external URL handlers (`mailto:`), tooltips, validation bubbles, drops of files onto pages.
12. Print and Save Page.
13. Engine work, upstream or as seams: screen sharing, passkeys, DRM, service workers and push, Web Share, protocol
    handlers, storage access, wake lock.
14. Linux packaging and updates (Windows next once Linux is good, then macOS, behind cross-platform interfaces), the missing settings groups (privacy, search, passwords, startup, shortcuts), profiles.
15. IME (Chinese, Japanese, Korean input), screen reader support, page translation (on by default in the old Zendia).

Zendia's own features:

16. Web chat Ask, end to end (fill, send, read, put the reply back, every site).
17. The rest of the main agent: region capture, the onboarding choice, a real network feed.
18. Drag and drop across boundaries: page to agent, web chat and sidebar; out to other apps.
19. uBlock on first run, and the Shield switch.
20. The menu entries with no command, and the sample plugins hidden.
21. Live folders, the shortcuts editor.

Developers and the rest:

22. Developer tools, upstream's way (toggle, banner, client, Inspect Element, Task Manager, Developer submenu, keys).
23. Reader view (Firefox's reader with its typography and read aloud), containers (done 2026-12-12).

## Smooth scrolling and frame rate

> **Done (2026-12-10).** The old Zendia's vim scrolls were Firefox's smooth `scrollBy`, which glides a step over about
> 150 ms. Ladybird times a script's smooth scroll by distance (1000 px/s), so a 60 px `j` was over in about four frames
> and a held key restarted it with an ease-in at every repeat. Vim scrolls now glide in the Automation World instead
> (`automation_world.js` `glideBy` / `glideTo`, as Vimium does): each step moves the destination and the box eases
> there every animation frame, so a held key scrolls on without stutter; instant scrolls still jump. Pages drew at 60
> frames a second whatever the display: Zendia created every view at 60 and never sent `view_set_display_metadata`.
> Views now follow the display's refresh rate (`freya_winit::display_refresh_rate`, checked again every half second
> for windows moved to another display), and Settings → Look and Feel → Motion → "Limit to 60 frames per second"
> (`display.limit_60fps`) caps pages and Zendia's own drawing and input at 60 (`freya_winit::set_frame_rate_cap`).
> Zendia's own scroll views already ease (Freya's damped scrolling) at the display's rate. Checked live:
> `qa_smoothscroll.py`, and requestAnimationFrame at 100 frames a second on a 100 Hz display, 60 with the limit.

> **Visual mode speed (2026-12-10).** Every visual-mode key read the whole page's text again (`PageText`: every element,
> a `getComputedStyle` each), half a second a key on a page of 25,000 elements (YouTube, Google). The text is now kept
> between keys (`automation_world.js` `cachedPageText`) and read again only when a mutation observer sees the page's
> text change, when visual mode starts, or after 20 seconds; the word labels skip lines whose element is off screen
> before measuring them. A key now shows in 40–80 ms on that page (`qa_visual_perf.py`). Labels were also not drawn at
> all in a restored session (the overlay looked them up under the view's id, not the tab's): fixed in `surface.rs`.
