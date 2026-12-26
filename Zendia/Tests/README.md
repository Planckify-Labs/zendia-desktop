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

## Performance

`Performance/perf.py` measures start-up, UI response, smoothness, pages, memory, idle use, Speedometer and size on a hidden
desktop, and compares two measurements. The baseline is in `Performance/Results`. See `Documentation/Performance.md`.
