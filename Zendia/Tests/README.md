# Tests

Tests that span processes: for example a key typed in the UI process reaching a page through InputServer, or an agent
command running end to end. Tests of a single crate stay in that crate. The cgx-webext conformance runner goes here too.

## Engine

`Engine/run.py` loads an extension that reads and edits every style sheet the moment it appears, as Dark Reader does, into
Ladybird's own test pages, and fails if a page crashes. `Zendia/Meta/zendia.py build` runs it after each engine build, in
a few seconds. After a merge with upstream, or a change to style sheets, fonts or the event loop in LibWeb, run
`Zendia/Meta/zendia.py check-engine --full`, which goes through every crash page and the CSS text tests.

`Engine/frames.py PREFIX` opens and removes 60 frames in an installed Zendia on a hidden desktop, and fails if their
documents stay in memory. Run it after changing `PageClient`'s embedder worlds or `ExtensionWorld`, and after a merge.

`Engine/run.py` also plays protected media (`Engine/pages/Crash/encrypted-media.html`), and
`Engine/protected_media.py PREFIX` does so in an installed Zendia. Run the second one on every package before it is
published: 0.2.0 went out with a crash that hit music players.

`Meta/check_closure_captures.py` finds the mistake behind that crash in the text of all Rust code: a closure that copies a
field out of its owner, which then frees what the closure still uses. The merge script, `zendia.py build`, `check` and
`check-engine`, and the release builds run it. Its own tests ask the Rust compiler who is right.

`Engine/popups.py PREFIX` opens windows from a page while an extension runs scripts in them, and signs in with another
site as "Sign in with ..." buttons do. `zendia.py check-engine` runs it on the last build. `zendia.py build` does not, to
stay quick. Run it on every package too before it is published: 0.2.4 went out with a crash there. It needs the whole
browser, because `run.py`'s test runner has Ladybird's extension system instead of Zendia's, so it cannot see a crash in
ours.

`Engine/extension_delays.py PREFIX` checks that a page opens although an extension never answers for it, and that rules
with thousands of custom properties, which Dark Reader inserts, do not take the engine seconds. It takes about fifteen
seconds, ten of which the page waits for the extension. `check-engine` runs it too, and `build` does not. Run it on every
package as well.

`Engine/color_scheme.py PREFIX` changes a hidden desktop between light and dark, and checks that pages, and with them
Zendia's interface, follow while the browser runs, unless the user chose a theme. It also changes what websites are asked for, which the
engine keeps, and checks that it is applied and saved. `check-engine` runs it too.

`Engine/private_window.py PREFIX` opens a private window with several addresses, as `zendia --new-window --private` does
when Zendia runs already, and fails if one of its tabs has the cookies of the normal windows. It takes a few seconds, and
`check-engine` runs it too. Run it after changing how tabs are made in `hub_adapter.rs` or `runtime.rs`. Up to 0.3.1 only
the first tab was private.

`Engine/big_site_data.py PREFIX` fills the IndexedDB of a site with 400,000 records, takes them out of memory as a
restart of the computer does, and fails if another site has to wait for the Hub while they are read. It takes about a
minute, and `check-engine` runs it too. Up to 0.3.0 the whole browser froze meanwhile. Run it after changing what the Hub
reads from its database.

## Extensions

- `Extensions/tab-primitives/run.py`: a test extension checks `tabs.create`, `tabs.duplicate`, `windows.create`,
  `tabs.update` and `tabs.reload` against the built browser, on a fresh start and on tabs the session restored without
  views. It guards the `host.*` answers the UI gives cgx-webext (the table at the top of its `browser_api.rs`): when
  they drifted, every `tabs.create` failed and AdGuard stayed on "Loading extension..." for good. Run it after changing
  `UI/Freya/src/extensions.rs`, tab views in `hub_adapter.rs`, or cgx-webext. Build every binary first
  (`cargo build --release --workspace --bins`): `zendia` runs the `zendia-extension-server` beside it.

- `Extensions/browser-events/run.py`: a test extension reads and changes the user's bookmarks, shows notifications and
  presses their buttons, opens an offscreen page, and waits for cookie changes, a bookmark the user adds and idle time.
  It plays the user through XTEST and takes about a minute. Run it after changing `extension_bookmarks.rs`,
  `extension_notifications.rs`, `idle.rs` in BrowserCore, or the cookie and offscreen parts of LibWebView's
  `EmbedderExtensionBridge.cpp`.

- `Extensions/workers/run.py`: a test extension's page starts workers from the extension's own files, with imports,
  `fetch()` and WebAssembly in them, and a website's worker asks for a public and a private file of that extension. It
  takes a few seconds. Run it after a merge from upstream and after changing how extensions' files are served.

- `Extensions/externally-connectable/run.py`: a webpage on a matching origin calls `chrome.runtime.sendMessage` and
  `chrome.runtime.connect` to an extension that declares `externally_connectable.matches` (as Chrome MV3 Proton Pass
  does for `account.proton.me`), while an unmatched origin must not see `chrome.runtime.sendMessage`. Run it after
  changing `externally_connectable` in cgx-webext or `ExtensionServer`.

- `Extensions/password-manager-yield/run.py`: checks that Zendia's built-in autofill/form-history dropdown opens
  normally on regular fields (including fields with a website-native inline button or Web Component below), yields to
  an extension's closed-shadow `:popover-open` or late-appearing overlay, and honors
  `chrome.privacy.services.autofillEnabled` set/clear. Run it after changing `automation_world.js` overlay yielding,
  `BrowserCore` privacy overrides, or `ExtensionServer` privacy override forwarding.

## Windows

`Windows/run.py --app DIR --wine WINE` opens five pages in the browser built for Windows, in Wine, and has them say what
works: scripts, workers, frames of the same and of other origins, layout, canvas, WebGL, WebAssembly, storage and more.
Two small libraries (`Windows/wine`) stand in for what Wine lacks. With `--engine $ENGINE_DIR/bin` it tries an engine
before the rest is built. Run it on every engine for Windows on x86_64; `zendia.py package windows` runs it on every
setup and doesn't finish one that fails. The first engine for 0.2.7 was optimized at link time, passed every check that
only read it, and crashed on every page.

The second engine passed this test too, and crashed on Windows as soon as a script had run for long enough to be
compiled. The test has two parts since that find such things:

- Scripts and WebAssembly run as compiled code from almost the start (`LIBJS_JIT`), which Wine otherwise never gets to.
- `Windows/wine/call_guard.c` does what Control Flow Guard does on Windows: it ends a program that calls something
  through a pointer that is no function, and says who called what. The test fails if it doesn't watch the pages.

Wine isn't Windows, so the sandbox, the graphics driver and the speed still need a real one. After a crash there, the
event log "Microsoft-Windows-WER-Diag/Operational" names the caller and the address of a call that the guard refused.

## Dictation

`Dictation/run.py` speaks to the browser and compares what was said with what is written. Every word is a tone of its own,
played into a microphone on a sound server of its own, and the two chat sites are local pages (`Dictation/chat.html`)
that misbehave as real ones do: they load slowly, lose clicks, draw their button anew, drop what they have not written
yet, reload, crash, want an account, or write nothing at all. All cases take about two minutes, or one with `--jobs 6`.
`--random 1-20` makes up cases instead: somebody who speaks, pauses, lets go of the key and presses it again as it comes
to them. The pages forbid every script but their own, as the real ones do. `--app DIR --wine WINE` speaks to a Windows
build under Wine, with one case at a time (`--jobs 1`). A seed that fails makes the same case again. Run both after changing `UI/Freya/src/dictation.rs`, the dictation
part of `automation_world.js`, or LibWeb's `MediaCapture`: what goes wrong here goes wrong now and then.

Whoever dictated in the last three days finds the page loaded a few seconds after the start. It is loaded again when it is
three hours old, and let go when nobody uses it any more (`UI/Freya/src/dictation/upkeep.rs`).
`ZENDIA_DICTATION_UPKEEP_SPEED=900` lets these hours pass 900 times as fast.

## CAPTCHA pictures

`Captcha/run.py` has the browser shoot local challenges, in the frame of another site and drawn by the page, each open from
the start and each behind a checkbox that the browser has to tick, once. It reads what an agent of its own was given: the
area to act on, the instruction's example and the prompt. One more checkbox passes when it is ticked, and the agent must
hear nothing of it. The tiles have lines of half a CSS pixel, which are gray unless the engine drew the picture at twice
the scale. One challenge changes to its audio one, whose player the test presses in the panel, and listens to on a sound
server of its own. One has a piece in a canvas, which the keys move. It takes about a minute. Run it after changing `UI/Freya/src/captcha_shot.rs`, `captcha_capture` in
`agents.rs`, `captcha_agent.rs`, the CAPTCHA part of `automation_world.js`, or the Compositor's captures. `--shots DIR` keeps the pictures. `ZENDIA_CAPTCHA_DEBUG=1` has any
source build log what the subagent sees and why it shoots what it shoots.

## Performance

`Performance/perf.py` measures start-up, UI response, smoothness, pages, memory, idle use, Speedometer and size on a hidden
desktop, and compares two measurements. The baseline is in `Performance/Results`. See `Documentation/Performance.md`.
