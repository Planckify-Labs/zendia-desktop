# Zendia's changes to upstream files

Zendia is a fork of [Ladybird](https://github.com/LadybirdBrowser/ladybird). Our own code lives in `Zendia/`, which
upstream never edits. This file lists every upstream file we change outside `Zendia/`, and why. Merges with upstream can
only conflict in these files, so the list should stay short.

`Zendia/Meta/fork-surface.sh` checks that every upstream file we change is listed here. CI runs it. Before you change
an upstream file, add it here with the reason. When a change is reverted or accepted upstream, remove it.

Commits that change upstream files carry a `zendia:` prefix in their title. The older `cgx-webext:` commits did the
same.

## Planned seams

The design (`Zendia/Documentation/Architecture.md`) keeps changes to upstream to three generic seams: isolated worlds
and module schemes in `Libraries/LibWeb/`, one embedder channel in `Services/Hub/` and `Services/WebContent/`, and a
network hook in `Services/RequestServer/`.

## Current changes

### Isolated worlds (seam)

Script contexts for the Automation World and extension content scripts, with realm-scoped CSP,
Trusted Types, error reporting and timers. Since the 2026-12-10 merge a world is upstream's own kind of world
(`Bindings::create_a_realm_of_wrapper_world_for_window`, `WrapperWorld::Type::Extension`), with the window's settings
object. LibWeb's C++ can no longer run script for a result, wrap an object or call a callback, so
`Bindings/Rust/src/html/zendia_worlds.rs` exports those for `ExtensionWorld`. Upstream moved the VM's host hooks to
Rust, so their extension checks are in the Rust bindings, which ask C++ through `web_internals_is_extension_host_defined`
(`ExtensionWorld.cpp`). Errors and promise rejections of a world fire in that world only upstream since 2026-12-09
(`a32b8164bc8`), so Zendia's own checks there were dropped on 2026-12-11 (they kept the events from the extension's
world too).

Content scripts run only in a document that is active in its navigable (`ExtensionBridge::start_program`). Upstream marks
the initial about:blank document of a new window as ready for scripts while it is still creating it, when its WindowProxy
has no window, and a script that touches `window` then crashes the page and its opener. So the scripts for that document
run at the end of `LocalTraversableNavigable::create_for_new_web_view`, next to WebDriver BiDi's preload scripts. Keep
both when a merge moves this code. `Zendia/Tests/Engine/popups.py` tells whether it still works.

- `Libraries/LibWeb/Bindings/Rust/src/bindings/environment_settings_object.rs`
- `Libraries/LibWeb/Bindings/Rust/src/html/exception_reporting.rs`
- `Libraries/LibWeb/Bindings/Rust/src/html/mod.rs`
- `Libraries/LibWeb/Bindings/Rust/src/html/scripts.rs`
- `Libraries/LibWeb/Bindings/Rust/src/html/zendia_worlds.rs`
- `Libraries/LibWeb/CMakeLists.txt`
- `Libraries/LibWeb/DOM/Document.cpp`
- `Libraries/LibWeb/DOM/Document.h`
- `Libraries/LibWeb/Forward.h`
- `Libraries/LibWeb/HTML/LocalNavigable.cpp`
- `Libraries/LibWeb/HTML/LocalTraversableNavigable.cpp`
- `Libraries/LibWeb/HTML/Parser/HTMLParser.cpp`
- `Libraries/LibWeb/Internals/ExtensionBridge.cpp`
- `Libraries/LibWeb/Internals/ExtensionBridge.h`
- `Libraries/LibWeb/Internals/ExtensionBridge.idl`
- `Libraries/LibWeb/Internals/ExtensionWorld.cpp`
- `Libraries/LibWeb/Internals/ExtensionWorld.h`
- `Libraries/LibWeb/Page/Page.h`
- `Libraries/LibWeb/idl_files.cmake`

### Module schemes and network hook (seams)

Extension origins, CORS-free extension fetches, and the hook for declarativeNetRequest, webRequest and webNavigation.
Fetching lives in `LibFetch` since upstream's 2026-11-29 split and knows no pages, so it asks extensions through
`Fetch::ExtensionHooks`, whose host each process installs: WebContent's (`Loader/ExtensionNetwork.cpp`) reports through
the request's page, the UI process's (`EmbedderExtensionBridge.cpp`) for the navigations it now fetches itself.
Only the thread that installed the host asks extensions. Workers run on threads of WebContent since upstream's
2026-11 change, and their requests go straight to the network. Before this rule, asking from a worker waited forever,
which hung uploads (ChatGPT's) and any worker fetch whenever an extension listened to webRequest.

A worker's request for a file of an extension therefore reaches `WebWorkerClient` in the Hub, which looks in upstream's
registry. Zendia's extensions aren't there, so the Hub then asks their own host, by the origin that the Hub knows the
worker to have. Without that no extension could start a worker, and Proton Pass, which decrypts in workers, waited
forever (`Tests/Extensions/workers/run.py`).

Two LibWeb tests fail by design: `Text/input/wpt-import/url/url-origin.any.html` and `url/a-element-origin.html` each
expect the origin of `chrome-extension://x:0` to be `null`, where Zendia gives extension pages a tuple origin, as Chrome
does.

- `Libraries/LibFetch/CMakeLists.txt`
- `Libraries/LibFetch/Fetch/Fetching/ExtensionHooks.cpp`
- `Libraries/LibFetch/Fetch/Fetching/ExtensionHooks.h`
- `Libraries/LibFetch/Fetch/Fetching/Fetching.cpp`
- `Libraries/LibFetch/Fetch/Infrastructure/HTTP/Requests.cpp`
- `Libraries/LibFetch/Fetch/Infrastructure/HTTP/Requests.h`
- `Libraries/LibURL/Rust/src/origin.rs`
- `Libraries/LibURL/Rust/src/url/scheme.rs`
- `Libraries/LibWeb/Loader/ExtensionNetwork.cpp`
- `Libraries/LibWeb/Loader/ExtensionNetwork.h`
- `Libraries/LibWebCommon/Loader/SiteCompatibility.cpp`
- `Libraries/LibWebCommon/Loader/SiteCompatibility.h`
- `Libraries/LibWebView/NavigationParamsCreation.cpp`
- `Libraries/LibWebView/WebWorkerClient.cpp`

### Embedder channel in the Hub, LibWebView and WebContent (seam)

Generic embedder channel (`view_embedder_message` / `view_embedder_reply` for Automation World, and
`connect_embedder_channel` forwarding engine extension hooks to Zendia's sandboxed `ExtensionServer` process). No
`cgx-webext` code or C ABI lives in upstream C++. The Automation World can ask for the addresses of a document's sounds
and for the bytes of one of them (`__zendiaSounds()` and `__zendiaReadSound(address)` in `PageClient.cpp`), as some CAPTCHAs
play theirs with an audio element that is in no document, from a site whose files no script may read. Two small additions for the embedder's look and vim mode:
`view_set_user_style` / `set_user_style` give every page of a view a user style sheet (Zendia's scrollbar colors),
resent with the other preferences when a view gets a new page; `PageClient` reports the input method state and
editable-element focus (`email`, `number`, `date`, `select`, `textarea`, `contenteditable`, `designMode`) after each
rendering update that moved focus; and `PageClient`'s isolated embedder worlds expose unsolicited event posting,
closed-shadow-root inspection, user-triggered selection copying, and same- and cross-process child-frame evaluation over the
generic embedder channel.
A world name ending in `#activation` runs the script in that world right after the document, and the UI process's
record of the page, get user activation: Zendia's own controls (the Picture-in-Picture button, clipboard copy/cut)
start what the web reserves for user gestures without a synthetic click into the page. Only the embedder originates
`#activation` messages; a renderer may relay activation to a direct child frame through
`did_request_embedder_frame_eval` only while the UI process already holds live transient activation for the caller,
copying the caller's activation timestamp rather than extending it.
`LibWebView::Application::update_website_color_scheme` falls back to virtual `interface_color_scheme()` (and
`Services/Hub/Application::set_ui_info` propagates live `interface_color_scheme` updates to every view) so the embedder's
chosen Light/Dark/System theme drives CSS `prefers-color-scheme` / `color-scheme` and `matchMedia` change events live.
Newer upstream leaves `System` as `Auto` there, and a page then goes by the palette, which Zendia also sends for its own
theme. So a merge conflicts on our two lines, and may not need them any more. Zendia's own setting for websites writes
`appearance.websiteColorScheme` through `update_settings`. After a merge `Zendia/Tests/Engine/color_scheme.py` tells
whether both still work.

- `Libraries/LibWebView/Application.cpp`
- `Libraries/LibWebView/Application.h`
- `Libraries/LibWebView/CMakeLists.txt`
- `Libraries/LibWebView/CanonicalDocument.cpp`
- `Libraries/LibWebView/EmbedderExtensionBridge.cpp`
- `Libraries/LibWebView/EmbedderExtensionBridge.h`
- `Libraries/LibWebView/HeadlessWebView.cpp`
- `Libraries/LibWebView/HeadlessWebView.h`
- `Libraries/LibWebView/ViewImplementation.cpp`
- `Libraries/LibWebView/ViewImplementation.h`
- `Libraries/LibWebView/WebContentClient.cpp`
- `Libraries/LibWebView/WebContentClient.h`
- `Libraries/LibWebView/WebContentPage.cpp`
- `Libraries/LibWebView/WebContentPage.h`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/HubServer.ipc`
- `Services/Hub/Operations.cpp`
- `Services/Hub/Rust/generate_bindings.py`
- `Services/Hub/Rust/src/browser.rs`
- `Services/Hub/Rust/src/commands.rs`
- `UI/Qt/HubConnection.h`
- `Services/Hub/View.cpp`
- `Services/WebContent/ConnectionFromClient.cpp`
- `Services/WebContent/ConnectionFromClient.h`
- `Services/WebContent/PageClient.cpp`
- `Services/WebContent/PageClient.h`
- `Services/WebContent/WebContentClient.ipc`
- `Services/WebContent/WebContentServer.ipc`

### Downloads hand-over (seam)

Thin hand-over in the Hub and `LibWebView` (`zendia_set_download_offers`, `zendia_download_offered`,
`zendia_answer_download_offer`, `zendia_start_page_download`, and `zendia_cookies_for_url`) so GET downloads over
`http(s)`, `ftp(s)` and `magnet:` can be offered to Zendia's sandboxed `DownloadServer` before `FileDownloader` adopts
them, while `blob:`, `data:`, `POST`, renderer-owned downloads and declined offers stay on `FileDownloader`.

- `Libraries/LibWebView/Application.cpp`
- `Libraries/LibWebView/Application.h`
- `Libraries/LibWebView/ViewImplementation.cpp`
- `Libraries/LibWebView/WebContentPage.cpp`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/HubServer.ipc`
- `UI/Qt/HubConnection.h`

### Screenshots handed to the UI (seam)

`zendia_take_screenshot` / `zendia_screenshot_taken` and `ViewImplementation::take_screenshot_bitmap`: the Freya UI's
screenshot tool (the old fork's Firefox Screenshots: region, visible, full page, preview, copy, download) needs the
bitmap itself instead of a file the engine saves. Visible shots come from the displayed frame, full pages from the
renderer's document screenshot, as `take_screenshot` does.

- `Libraries/LibWebView/ViewImplementation.cpp`
- `Libraries/LibWebView/ViewImplementation.h`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/HubServer.ipc`
- `UI/Qt/HubConnection.h`

### Pages captured as documents (seam)

`zendia_capture_page` / `zendia_page_captured` capture any part of a page as a bitmap, a PDF or an SVG, for Print, Save
Page As, the screenshot tool and the inspector's Save SVG. Three limits of the engine's own screenshots are why:

- A screenshot is at most 16,384 pixels a side (`Web::maximum_screenshot_dimension`) and leaves out the rest without
  saying so. A capture takes an area, so a long page is pictured a part at a time.
- A bitmap has no text. The Compositor replays the display list into Skia's PDF backend (`PdfTarget`) or an SVG writer
  (`SvgPainter`), so text and shapes stay what they are. Both are `VectorTarget`s, which the replay draws straight into
  through `FfiRasterPainter`: no tiles, no GPU, and iframes in place (`CompositedContexts::replay_in_place`).
- A tab whose page was swapped during a screenshot answered no later one.

Glyphs alone do not say what they stand for: a font names no character for joined Arabic letters, conjuncts and many
ligatures, and says U+2F47 for U+65E5. So the frame painted for a document records the text of each glyph run with it
(`PaintConfig::records_text`, `DrawGlyphRun::text` and `text_clusters`; empty in every other frame). Skia writes it into
the PDF, and the SVG writer puts it over the outlines as unseen `<text>`. The processes that paint the frames of other
sites are told to record it as well (`records_text` of `prepare_remote_descendants_for_screenshot` and
`paint_contexts_for_screenshot`).

A bitmap can be asked for at another scale than the page is shown at (`device_pixels_per_unit`): the browser subagent
has small challenges drawn at twice their size, for the agent to read. The Compositor replays the display lists at that
scale into a bitmap (`CompositorState::paint_scaled_screenshot`), as it does for a document. The tiles that other
screenshots are composited from are rasters of the page as it is shown, and would only be blown up.

A PDF tab prints its document, not a capture: `pdfjs-zendia-print.mjs`, which the viewer loads, has pdf.js draw the
pages for the preview and write the document, and `BrowserCore/src/pdf_tab.rs` puts its pages onto the sheets.

A document is recorded on the Compositor's main thread and written on a thread of its own. One that would pass 128 MiB
is given up with an error. The SVG writer began as a port of the one in steren's fork of Ladybird (BSD-2-Clause) onto
the raster painter. Skia needs its `pdf` and `jpeg` features, which `vcpkg.json` asks for.

- `Base/res/ladybird/pdfjs/pdfjs-zendia-print.mjs` (new)
- `Base/res/ladybird/pdfjs/pdfjs-ladybird-transport.mjs` (loads it)
- `Libraries/LibCompositing/PageCapture.h` (new)
- `Libraries/LibCompositing/Rust/src/display_list/commands.rs`
- `Libraries/LibCompositing/Rust/src/display_list/replay.rs`
- `Libraries/LibCompositing/Rust/src/display_list/validate.rs`
- `Libraries/LibCompositing/Rust/src/host/replay.rs`
- `Libraries/LibWeb/Compositor/CompositorConnection.cpp`
- `Libraries/LibWeb/Compositor/CompositorConnection.h`
- `Libraries/LibWeb/Compositor/CompositorHost.cpp`
- `Libraries/LibWeb/Compositor/CompositorHost.h`
- `Libraries/LibWeb/HTML/LocalNavigable.cpp`
- `Libraries/LibWeb/HTML/LocalNavigable.h`
- `Libraries/LibWeb/HTML/PaintConfig.h`
- `Libraries/LibWeb/Page/Page.cpp`
- `Libraries/LibWeb/Page/Page.h`
- `Libraries/LibWeb/Painting/PaintingRustBridge.cpp`
- `Libraries/LibWeb/Rust/src/painting/display_list/recorder.rs`
- `Libraries/LibWeb/Rust/src/painting/host/paint.rs`
- `Libraries/LibWeb/Rust/src/painting/record/frame_inputs.rs`
- `Libraries/LibWeb/Rust/src/painting/record/inputs.rs`
- `Libraries/LibWeb/Rust/src/painting/record/paint/text.rs`
- `Libraries/LibWebCommon/Page/Screenshot.h`
- `Libraries/LibWebView/Application.cpp`
- `Libraries/LibWebView/Application.h`
- `Libraries/LibWebView/CompositorClient.cpp`
- `Libraries/LibWebView/CompositorClient.h`
- `Libraries/LibWebView/ViewImplementation.cpp`
- `Libraries/LibWebView/ViewImplementation.h`
- `Services/Compositor/CMakeLists.txt`
- `Services/Compositor/CompositorControlClient.ipc`
- `Services/Compositor/CompositorControlServer.ipc`
- `Services/Compositor/CompositorState.cpp`
- `Services/Compositor/CompositorState.h`
- `Services/Compositor/CompositorWebContentClient.ipc`
- `Services/Compositor/CompositorWebContentServer.ipc`
- `Services/Compositor/ConnectionFromClient.cpp`
- `Services/Compositor/ConnectionFromClient.h`
- `Services/Compositor/ConnectionFromWebContent.cpp`
- `Services/Compositor/ConnectionFromWebContent.h`
- `Services/Compositor/Forward.h`
- `Services/Compositor/GrayscaleCanvas.cpp` (new)
- `Services/Compositor/GrayscaleCanvas.h` (new)
- `Services/Compositor/PaintingSurface.cpp`
- `Services/Compositor/PaintingSurface.h`
- `Services/Compositor/Rust/src/core/mod.rs`
- `Services/Compositor/Rust/src/core/presenting.rs`
- `Services/Compositor/Rust/src/ffi.rs`
- `Services/Compositor/Rust/src/overlays.rs`
- `Services/Compositor/SkiaPainter.cpp`
- `Services/Compositor/SkiaPainter.h`
- `Services/Compositor/SvgPainter.cpp` (new)
- `Services/Compositor/SvgPainter.h` (new)
- `Services/Compositor/VectorScreenshot.cpp` (new)
- `Services/Compositor/VectorScreenshot.h` (new)
- `Services/Hub/HubClient.ipc`
- `Services/Hub/HubServer.ipc`
- `Services/Hub/Operations.cpp`
- `Services/Hub/Rust/src/commands.rs`
- `Services/WebContent/ConnectionFromClient.cpp`
- `Services/WebContent/ConnectionFromClient.h`
- `Services/WebContent/WebContentServer.ipc`
- `UI/Qt/HubConnection.h`
- `UI/cmake/ResourceFiles.cmake`
- `Tests/Compositor/CMakeLists.txt`
- `Tests/Compositor/TestVectorScreenshot.cpp` (new)
- `vcpkg.json`

### Clearing one site's data (seam)

`zendia_site_data_info` / `zendia_clear_site_data`, `Application::clear_site_data`, `CookieJar::expire_cookies_for_domain`
and `StorageJar::all_bottles`: the site panel's "Clear cookies and site data…" (the old fork's
`SiteDataManager.remove`) removes the cookies and web storage of a base domain and its subdomains, and Page Info asks
what a site stores (cookies, and how many bytes of web storage). Upstream clears only by time.

- `Libraries/LibWebView/Application.cpp`
- `Libraries/LibWebView/Application.h`
- `Libraries/LibWebView/CookieJar.cpp`
- `Libraries/LibWebView/CookieJar.h`
- `Libraries/LibWebView/StorageJar.cpp`
- `Libraries/LibWebView/StorageJar.h`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubServer.ipc`

### Importing cookies (seam)

`zendia_import_cookies` and `Application::zendia_import_cookies`: the cookies of a Firefox-family profile that Zendia
imports (Firefox's own profile migrator copies them) go into the engine's cookie jar, so the user stays signed in.

- `Libraries/LibWebView/Application.cpp`
- `Libraries/LibWebView/Application.h`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubServer.ipc`

### Engine settings and browsing data for Zendia's settings window (seam)

`zendia_engine_settings`, `zendia_set_engine_setting` (DNS over HTTPS/TLS, Global Privacy Control, the content blocker
and its per-site switch), `zendia_estimate_browsing_data` and `zendia_clear_browsing_data` with their answers: Zendia's
native settings use the engine settings and the clearing that Ladybird's `about:settings` uses, with the same JSON.
`about:settings` hides its Appearance row: that theme is for Ladybird's own interface, does nothing in Zendia, and looked
like the row for websites two rows below it.

- `Base/res/ladybird/about-pages/settings.html`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/HubServer.ipc`
- `UI/Qt/HubConnection.h`

### Private windows' requests marked for extensions (seam)

The extension stage details that `WebContentPage` and the UI process's fetch host give the embedder say whether the
view is private (`incognito`), as webRequest reports it. Asking for a document's content scripts says it too, so an
extension that is not allowed in private windows runs none there (`EmbedderExtensionBridge::content_script_programs`).

- `Libraries/LibWebView/EmbedderExtensionBridge.cpp`
- `Libraries/LibWebView/EmbedderExtensionBridge.h`
- `Libraries/LibWebView/WebContentPage.cpp`

### HTTP logins asked of Zendia (seam)

Where Fetch's HTTP-network-or-cache fetch aborted a 401 ("Username/password prompt is not implemented"), it now asks
the embedder through `ExtensionHooks::ask_embedder` (stage `zendiaHttpAuth`) with the challenge, method and URL, and
fetches again with the `Authorization` value it answers, or keeps the 401 response. A URL without credentials asks at
once instead of first retrying with none, and a request that cannot prompt (no traversable) asks silently, which
Zendia answers only with a login of this session. Navigations are fetched in the Hub, whose fetch host is now installed
at startup (`EmbedderExtensionBridge::install_fetch_host`) and hands the stage to the view; subresources go through
WebContent's existing extension-stage message to `WebContentPage`. The view asks the UI with
`zendia_http_auth_requested` and resumes with `zendia_answer_http_auth`.

- `Libraries/LibFetch/Fetch/Fetching/ExtensionHooks.cpp`
- `Libraries/LibFetch/Fetch/Fetching/ExtensionHooks.h`
- `Libraries/LibFetch/Fetch/Fetching/Fetching.cpp`
- `Libraries/LibWebView/EmbedderExtensionBridge.cpp`
- `Libraries/LibWebView/EmbedderExtensionBridge.h`
- `Libraries/LibWebView/ViewImplementation.h`
- `Libraries/LibWebView/WebContentPage.cpp`
- `Services/Hub/Application.cpp`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/HubServer.ipc`
- `Services/Hub/View.cpp`
- `Services/Hub/View.h`
- `UI/Qt/HubConnection.h`

### Passkeys for Zendia's settings window (seam)

`zendia_load_passkeys` and `zendia_remove_passkey`, answered by `zendia_passkeys_loaded`: Settings → Passwords lists the
passkeys of the engine's built-in authenticator and removes them, as `about:settings` does
(`AuthenticatorManager::platform_passkeys`, `remove_platform_passkey`), with the same JSON. The prompts of the
ceremonies themselves are upstream's messages (`view_request_passkey_choice` and the rest), unchanged.

- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/HubServer.ipc`
- `UI/Qt/HubConnection.h`

### Network events for Zendia's agent (seam)

`zendia_watch_network(view_id, enabled)` makes a view's page report its network events (request with headers and a
text body, response headers, body bytes, finish) to the UI as `zendia_network_event` / `zendia_network_body`, the way it
does for a DevTools client but without the DevTools server (an unauthenticated local port the user may keep off).
`ViewImplementation` keeps the page reporting while either is watching.

- `Libraries/LibWebView/ViewImplementation.cpp`
- `Libraries/LibWebView/ViewImplementation.h`
- `Libraries/LibWebView/WebContentPage.cpp`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/HubServer.ipc`
- `UI/Qt/HubConnection.h`

### Drags out of pages (seam)

Ladybird runs a drag that starts in a page (a link, an image, a draggable element) inside that page only. Once its
`dragstart` is not cancelled, the page now reports the drag data store's text items, with two hints (what was dragged,
a link's text), as `view_did_start_drag`, so Zendia carries the drag onto its own UI (the tab list, the web chat panel,
…) or out of the window to other applications; it ends the page's drag with a `MouseCancel` when the drop happens
elsewhere.

- `Libraries/LibWeb/Bindings/Rust/src/html/drag_and_drop.rs`
- `Libraries/LibWeb/Page/Page.h`
- `Libraries/LibWebView/ViewImplementation.cpp`
- `Libraries/LibWebView/ViewImplementation.h`
- `Libraries/LibWebView/WebContentPage.cpp`
- `Libraries/LibWebView/WebContentPage.h`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/View.cpp`
- `Services/WebContent/PageClient.cpp`
- `Services/WebContent/PageClient.h`
- `Services/WebContent/WebContentClient.ipc`
- `UI/Qt/HubConnection.h`

### DevTools inspector mutations (seam)

With the Inspector attached, every DOM mutation made WebContent serialize the mutated node's whole subtree, and the
DevTools server re-index its whole copy of the document: a page changing a big container every frame got slow. Now
WebContent sends a layout update's mutations together, serializes each changed node once, and writes the unchanged
children as stubs (`Node::set_json_child_filter`); the walker fills stubs from the subtrees it holds, re-indexes only
the replaced subtree, and reads the whole tree again if a stub names a node it never had.

- `Libraries/LibDevTools/Actors/WalkerActor.cpp`
- `Libraries/LibDevTools/Actors/WalkerActor.h`
- `Libraries/LibWeb/DOM/Node.cpp`
- `Libraries/LibWeb/DOM/Node.h`
- `Services/WebContent/PageClient.cpp`
- `Services/WebContent/PageClient.h`

### Per-tab media sessions (seam)

Zendia shows a media card per tab, so it needs each tab's own Media Session, where upstream publishes one global "now
playing" for the system's media keys. `MediaSessionCoordinator` tells an embedder which view's sources changed
(`zendia_on_view_change`) and gives that view's own state (`zendia_own_state_for_view`, not anonymized for private
views: the card is in the view's own window). The Hub sends it as `zendia_view_media_session_update` and routes the
card's buttons back with `zendia_view_media_session_action` (`handle_action_for_view`).

- `Libraries/LibWebView/MediaSessionCoordinator.cpp`
- `Libraries/LibWebView/MediaSessionCoordinator.h`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/HubServer.ipc`
- `Services/Hub/Proxies.cpp`
- `Services/Hub/Proxies.h`
- `UI/Qt/HubConnection.h`

### Popup windows that move and resize (seam)

`window.moveTo`, `moveBy`, `resizeTo` and `resizeBy` did nothing (step 1, "optionally, return"). Zendia opens a page's
`window.open` with features in a popup window, as Firefox does, and lets that page move and resize it, as Firefox does
(`dom.disable_window_move_resize` off). LibWeb runs the steps for a top-level auxiliary popup browsing context only and
asks the embedder (`zendia_page_did_request_popup_window_rect`, outer position and size in CSS pixels). The Hub's
existing window requests come from WebDriver alone and count anything else as misbehaviour, so this one has its own
message (`zendia_did_request_popup_window_rect`), which the Hub forwards as `view_reposition_window` and
`view_resize_window`; Zendia applies those to popup windows only. A candidate to offer upstream.

- `Libraries/LibWeb/HTML/Window.cpp`
- `Libraries/LibWeb/HTML/Window.h`
- `Libraries/LibWeb/Page/Page.h`
- `Libraries/LibWebView/WebContentPage.cpp`
- `Libraries/LibWebView/WebContentPage.h`
- `Services/WebContent/PageClient.cpp`
- `Services/WebContent/PageClient.h`
- `Services/WebContent/WebContentClient.ipc`

### Quitting with picture-in-picture open (seam)

The Hub destroyed its views in its map's order. When a picture-in-picture view went before the tab that owns it,
closing the tab closed that window's page through the destroyed view and failed a `page` verification (WebContent then
failed `m_active_document` closing the window). `Hub::Application`'s destructor now destroys tabs' views first. A
candidate to offer upstream.

- `Services/Hub/Application.cpp`
- `Services/Hub/Application.h`

### What documents ask the browser for (seam)

One request for the Web APIs only the browser can answer, instead of a message pair per API: a document asks with a
kind, JSON details and data (`Page::zendia_ask_embedder`, WebContent's `zendia_page_asks_embedder`), the UI process
completes the details from its own record of the document (origin, top-level origin, URL, whether it is a secure
context) and holds each kind to its rules (a share needs the `web-share` feature and the activation the UI process
delivered), and the UI answers with JSON (`zendia_page_request` / `zendia_answer_page_request` in the Hub,
`zendia_embedder_answered` back to the page). Its kinds:

- `share`: Web Share, `navigator.share()` and `navigator.canShare()` (`ShareData` with files), with the `web-share`
  permissions-policy feature. Zendia answers with its share sheet. The old Zendia had none on Linux (Firefox offers it
  on Windows and macOS only).
- `registerProtocolHandler`, `unregisterProtocolHandler`: `navigator.registerProtocolHandler()` and
  `unregisterProtocolHandler()` with HTML's "normalize protocol handler parameters". Zendia asks the user and keeps the
  handlers. What the user chose for a scheme comes back as `zendia_set_protocol_handlers`: a scheme to open in a site
  loads the site's page for the link in the view (`ViewImplementation::handle_external_url`), and a scheme to always ask
  about asks even for `mailto:`, which the engine otherwise opens without asking.
- `storageAccess.has`, `storageAccess.request`: the Storage Access API, `document.hasStorageAccess()` and
  `requestStorageAccess()`, with the `storage-access` permissions-policy feature. Zendia asks the user and keeps the
  grants, and sends them as `zendia_set_storage_access_grants`. As Firefox's grants do, a grant applies to every load of
  the embedded site under the top-level site: the cookie jar uses that site's unpartitioned cookies there
  (`CookieJar.cpp`'s `partition_key_for`), private windows' grants for the private session only.
- `keyboardLock`, `keyboardUnlock`: the Keyboard Lock API, `navigator.keyboard.lock()` and `unlock()`
  (`HTML/Keyboard.cpp`). Zendia holds the lock while the page is fullscreen: the locked keys go to the page before the
  browser's shortcuts, and a held Escape leaves fullscreen.

- `Libraries/LibWeb/Bindings/Rust/src/permissions_policy/permissions_policy.rs`
- `Libraries/LibWeb/Bindings/RustBindingsServices.cpp`
- `Libraries/LibWeb/DOM/Document.cpp`
- `Libraries/LibWeb/DOM/Document.h`
- `Libraries/LibWeb/DOM/Document.idl`
- `Libraries/LibWeb/HTML/Navigator.cpp`
- `Libraries/LibWeb/HTML/Navigator.idl`
- `Libraries/LibWeb/Page/Page.cpp`
- `Libraries/LibWeb/Page/Page.h`
- `Libraries/LibWebCommon/PermissionsPolicy/PermissionsPolicy.cpp`
- `Libraries/LibWebCommon/PermissionsPolicy/PermissionsPolicy.h`
- `Libraries/LibWebView/Application.cpp`
- `Libraries/LibWebView/Application.h`
- `Libraries/LibWebView/CookieJar.cpp`
- `Libraries/LibWebView/CookieJar.h`
- `Libraries/LibWebView/ViewImplementation.cpp`
- `Libraries/LibWebView/ViewImplementation.h`
- `Libraries/LibWebView/WebContentPage.cpp`
- `Libraries/LibWebView/WebContentPage.h`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/HubServer.ipc`
- `Services/Hub/View.cpp`
- `Services/Hub/View.h`
- `Services/WebContent/ConnectionFromClient.cpp`
- `Services/WebContent/ConnectionFromClient.h`
- `Services/WebContent/PageClient.cpp`
- `Services/WebContent/PageClient.h`
- `Services/WebContent/WebContentClient.ipc`
- `Services/WebContent/WebContentServer.ipc`
- `UI/Qt/HubConnection.h`

### Document picture-in-picture (seam)

`window.documentPictureInPicture` (`requestWindow()`, `window`, the `enter` event and `DocumentPictureInPictureEvent`),
used by Meet and some players for windows of their own controls. The window takes the place video picture-in-picture has:
the controller asks for a new web view with the `is_document` picture-in-picture hint, the Hub creates its traversable
with the requesting navigable as opener (so its blank document has the page's origin and the page scripts it) and the
size the page asked for, unscaled, and tells the UI with `zendia_pip_is_document` before `pip_open`. A video's window and
a document's replace each other; the window closes with its opener's document.

- `Libraries/LibWeb/Bindings/Rust/src/html/window.rs`
- `Libraries/LibWeb/Bindings/Rust/src/html/window_or_worker_global_scope.rs`
- `Libraries/LibWeb/Bindings/Rust/src/picture_in_picture/document_picture_in_picture.rs`
- `Libraries/LibWeb/Bindings/Rust/src/picture_in_picture/mod.rs`
- `Libraries/LibWeb/CMakeLists.txt`
- `Libraries/LibWeb/Forward.h`
- `Libraries/LibWeb/HTML/GlobalScopeBindingsExports.cpp`
- `Libraries/LibWeb/HTML/Window.cpp`
- `Libraries/LibWeb/HTML/Window.h`
- `Libraries/LibWeb/PictureInPicture/DocumentPictureInPicture.cpp`
- `Libraries/LibWeb/PictureInPicture/DocumentPictureInPicture.h`
- `Libraries/LibWeb/PictureInPicture/DocumentPictureInPicture.idl`
- `Libraries/LibWeb/PictureInPicture/DocumentPictureInPictureEvent.idl`
- `Libraries/LibWeb/Bindings/Rust/src/picture_in_picture/document_picture_in_picture_event.rs`
- `Libraries/LibWeb/PictureInPicture/PictureInPictureController.cpp`
- `Libraries/LibWeb/PictureInPicture/PictureInPictureController.h`
- `Libraries/LibWeb/idl_files.cmake`
- `Libraries/LibWebCommon/HTML/WebViewHints.cpp`
- `Libraries/LibWebCommon/HTML/WebViewHints.h`
- `Libraries/LibWebView/PictureInPictureManager.cpp`
- `Libraries/LibWebView/PictureInPictureManager.h`
- `Libraries/LibWebView/WebContentPage.cpp`
- `Services/Hub/Application.cpp`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/Proxies.cpp`
- `Services/Hub/Proxies.h`
- `UI/Qt/HubConnection.h`

### Keyboard lock

`navigator.keyboard` (`HTML/Keyboard.cpp`), which asks through the embedder request above (`keyboardLock`). A fullscreen
page that reserved Escape gets it as a key: `EventHandler.cpp` doesn't take it as the request to leave fullscreen (the
browser leaves on a held Escape).

- `Libraries/LibWeb/CMakeLists.txt`
- `Libraries/LibWeb/Forward.h`
- `Libraries/LibWeb/HTML/Keyboard.cpp`
- `Libraries/LibWeb/HTML/Keyboard.h`
- `Libraries/LibWeb/HTML/Keyboard.idl`
- `Libraries/LibWeb/HTML/Navigator.cpp`
- `Libraries/LibWeb/HTML/Navigator.idl`
- `Libraries/LibWeb/Page/EventHandler.cpp`
- `Libraries/LibWeb/Rust/src/html/key_input.rs`
- `Libraries/LibWeb/idl_files.cmake`

### Screen sharing (seam)

`navigator.mediaDevices.getDisplayMedia()` asks through the embedder request above (`displayMedia`, which the Hub holds
to its own user activation). The browser asks the desktop's ScreenCast portal what to share, and hands the PipeWire
connection and the stream's node to the Hub (`zendia_set_display_source`), which gives them to the tab's CameraServer.
The CameraServer offers the stream as the device `zendia-display` (`PipeWireDisplayStream.cpp`), which the page's video
track opens like a camera; `zendia_clear_display_source` ends the sharing, and the track ends with it.

- `Libraries/LibWeb/Bindings/Rust/src/media_capture/media_devices.rs`
- `Libraries/LibWeb/Bindings/Rust/src/media_capture/media_stream_constraints.rs`
- `Libraries/LibWeb/MediaCapture/MediaDevices.cpp`
- `Libraries/LibWeb/MediaCapture/MediaDevices.h`
- `Libraries/LibWeb/MediaCapture/MediaDevices.idl`
- `Libraries/LibWeb/MediaCapture/MediaStreamConstraints.idl`
- `Libraries/LibWebView/ViewImplementation.cpp`
- `Libraries/LibWebView/ViewImplementation.h`
- `Libraries/LibWebView/WebContentClient.cpp`
- `Libraries/LibWebView/WebContentClient.h`
- `Libraries/LibWebView/WebContentPage.cpp`
- `Services/CameraServer/CMakeLists.txt`
- `Services/CameraServer/CameraServerControl.ipc`
- `Services/CameraServer/ControlConnection.cpp`
- `Services/CameraServer/ControlConnection.h`
- `Services/CameraServer/PipeWireDisplayStream.cpp`
- `Services/CameraServer/PipeWireDisplayStream.h`
- `Services/CameraServer/ServerConnection.cpp`
- `Services/CameraServer/ServerConnection.h`
- `Services/CameraServer/Tabs.cpp`
- `Services/CameraServer/Tabs.h`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubServer.ipc`

### Push and the notifications of service workers (seam)

The Push API (`PushManager`, `PushSubscription`, `PushSubscriptionOptions`, `PushEvent`, `PushMessageData`) and what
makes it useful: `ServiceWorkerRegistration.showNotification()` and `getNotifications()`, `NotificationEvent`
(`notificationclick`, `notificationclose`), `Clients.openWindow()` and `WindowClient.focus()`.

- **Requests.** A window's or a worker's request (`service_worker/zendia_requests.rs`) reaches the Hub through its page:
  `ZendiaServiceWorker.cpp` hands it to the handler `Services/WebContent/main.cpp` installs, which sends
  `zendia_did_request_service_worker_extra` from the window's `PageClient` or the worker's `PageHost`. The Hub's
  `ServiceWorkerRegistry` checks the registration against the asker's partition (Push and notifications are first-party
  only), keeps persistent notifications in `NotificationManager`, opens and focuses windows, and sends Push requests to
  the UI (`zendia_service_worker_request`, answered by `zendia_answer_service_worker_request`). Answers come back with
  `zendia_service_worker_extra_settled`; openWindow() and focus() resolve as `WindowClient.navigate()` does.
- **Events.** The UI holds the subscriptions and the push service's connection; a message goes to the Hub decrypted
  (`zendia_dispatch_push`), and the registry fires `push` at the registration's worker (running it if need be) with
  `zendia_dispatch_service_worker_functional_event`. A click on a persistent notification fires `notificationclick`
  and lets the worker open or focus a window for ten seconds; dismissing it fires `notificationclose`.

- `Libraries/LibWeb/Bindings/Rust/Cargo.toml`
- `Libraries/LibWeb/Bindings/Rust/src/lib.rs`
- `Libraries/LibWeb/Bindings/Rust/src/notifications_api/mod.rs`
- `Libraries/LibWeb/Bindings/Rust/src/notifications_api/notification.rs`
- `Libraries/LibWeb/Bindings/Rust/src/notifications_api/notification_event.rs`
- `Libraries/LibWeb/Bindings/Rust/src/push/mod.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/push/push_event.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/push/push_manager.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/push/push_message_data.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/push/push_subscription.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/push/push_subscription_change_event.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/push/push_subscription_options.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/service_worker/clients.rs`
- `Libraries/LibWeb/Bindings/Rust/src/service_worker/mod.rs`
- `Libraries/LibWeb/Bindings/Rust/src/service_worker/service_worker_container.rs`
- `Libraries/LibWeb/Bindings/Rust/src/service_worker/service_worker_registration.rs`
- `Libraries/LibWeb/Bindings/Rust/src/service_worker/window_client.rs`
- `Libraries/LibWeb/Bindings/Rust/src/service_worker/zendia_requests.rs`
- `Libraries/LibWeb/CMakeLists.txt`
- `Libraries/LibWeb/NotificationsAPI/Notification.cpp`
- `Libraries/LibWeb/NotificationsAPI/NotificationEvent.idl`
- `Libraries/LibWeb/Push/PushEvent.idl` (new)
- `Libraries/LibWeb/Push/PushManager.idl` (new)
- `Libraries/LibWeb/Push/PushMessageData.idl` (new)
- `Libraries/LibWeb/Push/PushSubscription.idl` (new)
- `Libraries/LibWeb/Push/PushSubscriptionChangeEvent.idl` (new)
- `Libraries/LibWeb/Push/PushSubscriptionOptions.idl` (new)
- `Libraries/LibWeb/ServiceWorker/Clients.idl`
- `Libraries/LibWeb/ServiceWorker/EventNames.h`
- `Libraries/LibWeb/ServiceWorker/ServiceWorkerGlobalScope.idl`
- `Libraries/LibWeb/ServiceWorker/ServiceWorkerRegistration.idl`
- `Libraries/LibWeb/ServiceWorker/WindowClient.idl`
- `Libraries/LibWeb/ServiceWorker/ZendiaServiceWorker.cpp`
- `Libraries/LibWeb/ServiceWorker/ZendiaServiceWorker.h`
- `Libraries/LibWeb/idl_files.cmake`
- `Libraries/LibWebView/Application.cpp`
- `Libraries/LibWebView/Application.h`
- `Libraries/LibWebView/NotificationManager.cpp`
- `Libraries/LibWebView/NotificationManager.h`
- `Libraries/LibWebView/ServiceWorkerRegistry.cpp`
- `Libraries/LibWebView/ServiceWorkerRegistry.h`
- `Libraries/LibWebView/WebContentClient.cpp`
- `Libraries/LibWebView/WebContentClient.h`
- `Libraries/LibWebView/WebContentPage.cpp`
- `Libraries/LibWebView/WebContentPage.h`
- `Libraries/LibWebView/WebWorkerClient.cpp`
- `Libraries/LibWebView/WebWorkerClient.h`
- `Services/Hub/Application.cpp`
- `Services/Hub/Application.h`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/HubServer.ipc`
- `Services/WebContent/ConnectionFromClient.cpp`
- `Services/WebContent/ConnectionFromClient.h`
- `Services/WebContent/PageClient.cpp`
- `Services/WebContent/PageClient.h`
- `Services/WebContent/WebContentClient.ipc`
- `Services/WebContent/WebContentServer.ipc`
- `Services/WebContent/WebWorkerClient.ipc`
- `Services/WebContent/WebWorkerServer.ipc`
- `Services/WebContent/Worker/ConnectionFromClient.cpp`
- `Services/WebContent/Worker/ConnectionFromClient.h`
- `Services/WebContent/Worker/PageHost.cpp`
- `Services/WebContent/Worker/PageHost.h`
- `Services/WebContent/Worker/ServiceWorkerHost.cpp`
- `Services/WebContent/Worker/ServiceWorkerHost.h`
- `Services/WebContent/main.cpp`
- `UI/Qt/HubConnection.h`

### Encrypted media with Clear Key (seam)

Encrypted Media Extensions with the Clear Key key system: `MediaKeySystemAccess.createMediaKeys()`, `MediaKeys`,
`MediaKeySession` (license requests for "keyids", "cenc" and "webm" initialization data; JSON Web Key Set licenses),
`MediaKeyStatusMap`, `MediaKeyMessageEvent`, `MediaEncryptedEvent`, and `HTMLMediaElement.mediaKeys`, `setMediaKeys()`,
`encrypted` and `waitingforkey`. Media protected with Common Encryption plays: the MP4 reader reads the Protection
Scheme Information (`tenc`), the Sample Encryption box (`senc`) and the Protection System Specific Header boxes
(`pssh`, the "cenc" initialization data); coded frames carry their encryption, and the playback manager's producers read
through `DecryptingDemuxer`, which decrypts them (`cenc` AES-CTR, `cbcs` AES-CBC with its pattern) with the keys the
element's MediaKeys sent to the media process (`zendia_set_decryption_key`), waiting for a missing one. The media
process reports encrypted tracks and waits back (`zendia_playback_session_encrypted`, `..._waiting_for_key`).
Widevine is not here: it needs Google's licence.

The handlers for those two reports take their C++ context through `CppCallbackContext::get()`. A closure that reads its
`context` field copies the pointer only, so the context is destroyed at once and each report runs freed memory, which
crashed Spotify tabs. When a merge changes how upstream hands callbacks to Rust, move both handlers to the new way and keep
them owning their context. `Zendia/Meta/check_closure_captures.py` finds the mistake in the code, and
`Zendia/Tests/Engine/run.py` and `protected_media.py` tell whether both reports still arrive.

- `Libraries/LibMedia/Rust/src/cenc.rs` (new)
- `Libraries/LibMedia/Rust/src/coded_frame.rs`
- `Libraries/LibMedia/Rust/src/containers/isobmff/box_types.rs`
- `Libraries/LibMedia/Rust/src/containers/isobmff/boxes.rs`
- `Libraries/LibMedia/Rust/src/containers/isobmff/fragment_sample_iterator.rs`
- `Libraries/LibMedia/Rust/src/containers/isobmff/isobmff_demuxer.rs`
- `Libraries/LibMedia/Rust/src/containers/isobmff/reader.rs`
- `Libraries/LibMedia/Rust/src/containers/isobmff/sample_iterator.rs`
- `Libraries/LibMedia/Rust/src/lib.rs`
- `Libraries/LibMedia/Rust/src/track.rs`
- `Libraries/LibMediaClient/Rust/src/client.rs`
- `Libraries/LibMediaClient/Rust/src/ffi.rs`
- `Libraries/LibMediaClient/Rust/src/remote_playback_manager.rs`
- `Libraries/LibMediaClient/Rust/src/remote_playback_manager/tests.rs`
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/clear_key.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/media_encrypted_event.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/media_key_message_event.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/media_key_session.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/media_key_status_map.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/media_key_system_access.rs`
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/media_keys.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/mod.rs`
- `Libraries/LibWeb/Bindings/Rust/src/html/html_media_element.rs`
- `Libraries/LibWeb/EncryptedMediaExtensions/MediaEncryptedEvent.idl` (new)
- `Libraries/LibWeb/EncryptedMediaExtensions/MediaKeyMessageEvent.idl` (new)
- `Libraries/LibWeb/EncryptedMediaExtensions/MediaKeySession.idl` (new)
- `Libraries/LibWeb/EncryptedMediaExtensions/MediaKeyStatusMap.idl` (new)
- `Libraries/LibWeb/EncryptedMediaExtensions/MediaKeySystemAccess.idl`
- `Libraries/LibWeb/EncryptedMediaExtensions/MediaKeys.idl` (new)
- `Libraries/LibWeb/HTML/EventNames.h`
- `Libraries/LibWeb/HTML/HTMLMediaElement.cpp`
- `Libraries/LibWeb/HTML/HTMLMediaElement.h`
- `Libraries/LibWeb/HTML/HTMLMediaElement.idl`
- `Libraries/LibWeb/MediaClient/RemotePlaybackManager.cpp`
- `Libraries/LibWeb/MediaClient/RemotePlaybackManager.h`
- `Libraries/LibWeb/idl_files.cmake`
- `Services/MediaServer/MediaClient.ipc`
- `Services/MediaServer/MediaServer.ipc`
- `Services/MediaServer/Rust/src/connection_from_client.rs`
- `Services/MediaServer/Rust/src/media_source_extensions/isobmff_byte_stream_parser.rs`
- `Services/MediaServer/Rust/src/media_source_extensions/source_buffer_demuxer.rs`
- `Services/MediaServer/Rust/src/playback_manager.rs`
- `Services/MediaServer/Rust/src/playback_session.rs`
- `Tests/LibMedia/CMakeLists.txt`
- `Tests/LibMedia/cenc_red.mp4` (new)
- `Tests/LibMedia/cenc_red_decrypted.mp4` (new)

### Dragging selected text

A press in the selection keeps it, and moving the pointer drags the selection: the drag carries its text as
`text/plain`, out of the page too (the drags-out seam above). Upstream did this on macOS only; the guards are gone, so a
click in the selection that doesn't drag collapses it on release, as Gecko does. `dragstart` goes to the Text node the
selection starts in, as HTML says.

- `Libraries/LibWeb/Bindings/Rust/src/html/drag_and_drop.rs`
- `Libraries/LibWeb/Page/EventHandler.cpp`
- `Libraries/LibWeb/Page/EventHandler.h`
- `Libraries/LibWeb/Rust/src/html/mouse_selection.rs`

### Containers (seam)

A space's container ("Profile") is a browsing session of its own: cookies, web storage, IndexedDB, HSTS, service
workers, the origin private file system and permissions, kept in the engine profile's `Containers/<name>` (memory
only with a temporary profile). The UI creates a tab's view in its space's container
(`zendia_create_view_in_container`); the pages a view opens, its frames' processes and its first page stay in the
view's session. Clearing site data and browsing data reaches every container, opened this run or not.

- `Libraries/LibWebView/Application.cpp`
- `Libraries/LibWebView/Application.h`
- `Libraries/LibWebView/CanonicalNavigable.cpp`
- `Libraries/LibWebView/CanonicalTraversable.cpp`
- `Libraries/LibWebView/ViewImplementation.cpp`
- `Libraries/LibWebView/ViewImplementation.h`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubServer.ipc` (appended)
- `Services/Hub/View.cpp`
- `Services/Hub/View.h`

### Web compatibility data

Rules presenting as Firefox (`as_Firefox`) for `mozilla.org` (including `addons.mozilla.org`) and the Mozilla Accounts /
Sync origins (`accounts.firefox.com`, `api.accounts.firefox.com`, `oauth.accounts.firefox.com`,
`profile.accounts.firefox.com`, `token.services.mozilla.com`), plus per-origin Gecko `NavigatorID` compatibility
(`appVersion`, `productSub`, `vendor`) when the resolved User-Agent is Firefox.

- `Base/res/ladybird/WebCompat.json`
- `Libraries/LibWeb/Bindings/Rust/src/html/navigator_mixins.rs`
- `Libraries/LibWeb/Bindings/Rust/src/html/worker_navigator.rs`
- `Tests/LibWebCommon/TestSiteCompatibility.cpp`

### Crash reports go to Zendia

`about:crashes` opens a filled-in issue on Zendia's GitHub for a report, and marks the report as seen, in place of
posting it to Ladybird's report server. "Send all" is gone, because each crash is an issue of its own.

- `Base/res/ladybird/about-pages/crashes.html`
- `Libraries/LibWebView/WebUI/CrashReportsUI.cpp`
- `Libraries/LibWebView/WebUI/CrashReportsUI.h`

### The version page links to Zendia's privacy page

`about:version` links to `Zendia/Documentation/Privacy.md` instead of Ladybird's privacy policy, which is about another
browser.

- `Base/res/ladybird/about-pages/version.html`

### Font rules of style sheets

Inserting or removing a CSS rule reads the document's font rules again only when the rule is, or holds, an
`@font-face`, `@font-feature-values` or `@import` rule (`rust_rule_may_hold_font_rules`), so a page that inserts many
style rules stays fast.

- `Libraries/LibWeb/Rust/src/css/rule/compilation.rs`
- `Libraries/LibWeb/Rust/src/css/style/sheet_input.rs`

### Rules with many custom properties

The engine was slow to insert a rule that declares many custom properties: a page that Dark Reader recolors took 11
seconds where Chromium takes 3 for the same rules. Two things make it faster:

- A block that is built finds a custom property by its name with a map, once it has more than a few. Upstream looks
  through all of the earlier ones for each it adds.
- A long rule that is parsed by itself takes the values of its custom properties from the earlier ones where the name and
  the text are the same (`KeptCustomValues`). Values that name a URL are parsed every time, as the same text may name
  another one elsewhere.

`Zendia/Tests/Engine/extension_delays.py` fails without the first. Drop a part when upstream has its own.

- `Libraries/LibWeb/Rust/src/css/css_string.rs`
- `Libraries/LibWeb/Rust/src/css/declaration_block.rs`
- `Libraries/LibWeb/Rust/src/css/parser/syntax_parser.rs`
- `Libraries/LibWeb/Rust/src/css/style_sheet.rs`
- `Libraries/LibWeb/Rust/src/css/style/pipeline/test_support.rs`

### Style sheets survive scripts that read them while they change

An extension such as Dark Reader reads the rules of a style sheet the moment it appears. Connecting the sheet's
`@font-face` rules could run its script in the middle of a walk over those rules, which crashed the tab ("RefCell already
borrowed" in `css/rule.rs`). Three things keep that from happening:

- A walk over the rules of a sheet keeps nothing borrowed while it calls out (`NativeRuleList::visit_rules`). It holds a
  handle to the list instead, which an edit copies while a walk is under way. Copying the list for each walk would slow
  down `insertRule`, which walks it every time.
- Font faces are connected and disconnected after the walk, and connecting one opens no execution context.
- Page scripts that become ready while the fonts of a sheet follow a change wait until that is done
  (`web_css_sheet_fonts`).

Upstream ported the font code to Rust after our last merge (`22a6f633bc7`), where it collects the rules first as well.
Take upstream's version when `FontComputer.cpp` and `FontFace.cpp` conflict, and keep the walk and the wait: at
`0225d463d32` upstream still has neither. `web_css_sheet_fonts` is gone there, so the wait has to move to where the style
engine calls the font code. `Zendia/Tests/Engine/run.py` tells whether it all holds.

- `Libraries/LibWeb/CSS/FontComputer.cpp`
- `Libraries/LibWeb/CSS/FontFace.cpp`
- `Libraries/LibWeb/CSS/StyleEngineInput.cpp`
- `Libraries/LibWeb/CSS/StyleSheetState.cpp`
- `Libraries/LibWeb/Rust/src/css/rule.rs`
- `Libraries/LibWeb/Rust/src/css/rule/read.rs`
- `Tests/LibWeb/Crash/CSS/font-face-sheet-read-by-mutation-observer.html` (new)
- `Tests/LibWeb/Crash/CSS/font-face-sheet-read-when-media-change-ends-font-load.html` (new)

### Widevine Content Decryption Module (seam)

Plays Widevine-protected media (`com.widevine.alpha`, software L3, decrypt-only with Zendia's own audio/video decoders)
using Google's published Widevine CDM running inside a dedicated sandboxed helper process (`ladybird-cdm`, Landlock +
Seccomp with no network access and storage confined to `<profile>/cdm/widevine/<origin-hash>/`, or memory-only in
private windows). Controlled by the `ZENDIA_WIDEVINE` CMake option (default `ON` for local builds; set `OFF` for
release builds without a licence) and the `widevine` Cargo feature.

- `Base/res/ladybird/about-pages/support.html` (Media — Content Decryption Modules section)
- `CMakeLists.txt` (`option(ZENDIA_WIDEVINE ...)`)
- `Libraries/LibMedia/Rust/src/cenc.rs` (`ContentDecryptor` external decryptor interface)
- `Libraries/LibMediaClient/CMakeLists.txt`
- `Libraries/LibMediaClient/CdmClient.cpp` (new)
- `Libraries/LibMediaClient/CdmClient.h` (new)
- `Libraries/LibMediaClient/Forward.h`
- `Libraries/LibMediaClient/MediaServerControllerClient.cpp`
- `Libraries/LibMediaClient/MediaServerControllerClient.h`
- `Libraries/LibMediaClient/Rust/src/client.rs`
- `Libraries/LibMediaClient/Rust/src/ffi.rs`
- `Libraries/LibMediaClient/Rust/src/remote_playback_manager.rs`
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/algorithms.rs`
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/encrypted_media_extensions.rs`
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/key_system.rs`
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/media_key_session.rs`
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/media_key_status_map.rs`
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/media_key_system_access.rs`
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/media_keys.rs`
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/mod.rs`
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/widevine.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/html/navigator.rs`
- `Libraries/LibWeb/HTML/HTMLMediaElement.cpp`
- `Libraries/LibWeb/HTML/HTMLMediaElement.h`
- `Libraries/LibWeb/Page/Page.h`
- `Libraries/LibWebView/Application.cpp`
- `Libraries/LibWebView/Application.h`
- `Libraries/LibWebView/CMakeLists.txt`
- `Libraries/LibWebView/CrashReportStore.cpp`
- `Libraries/LibWebView/HelperProcess.cpp`
- `Libraries/LibWebView/HelperProcess.h`
- `Libraries/LibWebView/ProcessManager.cpp`
- `Libraries/LibWebView/ProcessType.h`
- `Libraries/LibWebView/ViewImplementation.h`
- `Libraries/LibWebView/WebContentPage.cpp`
- `Libraries/LibWebView/WebContentPage.h`
- `Libraries/LibWebView/WebUI/CrashReportsUI.cpp`
- `Libraries/LibWebView/WidevineCdmManager.cpp` (new)
- `Libraries/LibWebView/WidevineCdmManager.h` (new)
- `Meta/CMake/ladybird_helper_processes.cmake`
- `Meta/Generators/generate-build-information.py`
- `Services/CMakeLists.txt`
- `Services/CdmServer/CMakeLists.txt` (new)
- `Services/CdmServer/CdmApi.h` (new)
- `Services/CdmServer/CdmClient.ipc` (new)
- `Services/CdmServer/CdmHost.cpp` (new)
- `Services/CdmServer/CdmHost.h` (new)
- `Services/CdmServer/CdmServer.ipc` (new)
- `Services/CdmServer/ConnectionFromClient.cpp` (new)
- `Services/CdmServer/ConnectionFromClient.h` (new)
- `Services/CdmServer/Sandbox.h` (new)
- `Services/CdmServer/SandboxLinux.cpp` (new)
- `Services/CdmServer/SandboxPolicy.h` (new)
- `Services/CdmServer/SandboxStub.cpp` (new)
- `Services/CdmServer/SampleEncryption.h` (new)
- `Services/CdmServer/main.cpp` (new)
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubClient.ipc` (appended: `zendia_widevine_crashed`)
- `Services/Hub/HubServer.ipc` (appended: `zendia_set_widevine_cdm`)
- `Services/Hub/View.cpp`
- `Services/MediaServer/MediaClient.ipc` (appended)
- `Services/MediaServer/MediaServer.ipc` (appended)
- `Services/MediaServer/MediaServerControl.ipc` (appended)
- `Services/MediaServer/MediaServerControlClient.ipc` (appended)
- `Services/MediaServer/Rust/build.rs`
- `Services/MediaServer/Rust/src/cdm_decryptor.rs` (new)
- `Services/MediaServer/Rust/src/connection_from_client.rs`
- `Services/MediaServer/Rust/src/connection_from_controller.rs`
- `Services/MediaServer/Rust/src/ipc_types.rs`
- `Services/MediaServer/Rust/src/lib.rs`
- `Services/WebContent/ConnectionFromClient.cpp`
- `Services/WebContent/ConnectionFromClient.h`
- `Services/WebContent/PageClient.cpp`
- `Services/WebContent/PageClient.h`
- `Services/WebContent/WebContentClient.ipc` (appended)
- `Services/WebContent/WebContentServer.ipc` (appended)
- `Tests/LibMedia/CMakeLists.txt`
- `Tests/LibMedia/FakeCdm.cpp` (new)
- `Tests/LibMedia/TestCdmHost.cpp` (new)
- `UI/Qt/HubConnection.h`

### Screen Wake Lock, Persistent Storage, Credential Management, and HTTP 407 Proxy Auth (seams)

- **Screen Wake Lock API (`navigator.wakeLock`)**: `WakeLock` and `WakeLockSentinel` backed by `ScreenWakeLockHandle`
  (`Page::acquire_screen_wake_lock` / `release_screen_wake_lock`), automatically releasing active sentinels and firing
  `release` when the document becomes hidden.
- **Persistent Storage (`navigator.storage.persist()` / `persisted()`)**: Routes permission queries and requests over
  `Page::zendia_ask_embedder` (`persistentStorage.query` / `persistentStorage.request`), updating the default storage
  bucket's mode when granted.
- **Credential Management (`PasswordCredential`)**: Implements `navigator.credentials.create({ password })`,
  `get({ password: true })`, `store(PasswordCredential)`, and `preventSilentAccess()` via `Page::zendia_ask_embedder`
  (`credentials.get`, `credentials.store`, `credentials.preventSilentAccess`).
- **HTTP 407 Proxy Authentication**: Extends the `zendiaHttpAuth` stage in `Fetching.cpp` to handle HTTP 407
  `Proxy-Authenticate` challenges (with `"proxy": true` and `Proxy-Authorization` retry).

- `Libraries/LibFetch/Fetch/Fetching/Fetching.cpp`
- `Libraries/LibWeb/Bindings/Rust/src/credential_management/credentials_container.rs`
- `Libraries/LibWeb/Bindings/Rust/src/credential_management/password_credential.rs`
- `Libraries/LibWeb/Bindings/Rust/src/encrypted_media_extensions/widevine.rs`
- `Libraries/LibWeb/Bindings/Rust/src/storage_api/storage_bottle.rs`
- `Libraries/LibWeb/Bindings/Rust/src/storage_api/storage_manager.rs`
- `Libraries/LibWeb/CMakeLists.txt`
- `Libraries/LibWeb/DOM/Document.cpp`
- `Libraries/LibWeb/Forward.h`
- `Libraries/LibWeb/HTML/Navigator.cpp`
- `Libraries/LibWeb/HTML/Navigator.idl`
- `Libraries/LibWeb/HTML/WakeLock.cpp` (new)
- `Libraries/LibWeb/HTML/WakeLock.h` (new)
- `Libraries/LibWeb/HTML/WakeLock.idl` (new)
- `Libraries/LibWeb/HTML/WakeLockSentinel.cpp` (new)
- `Libraries/LibWeb/HTML/WakeLockSentinel.h` (new)
- `Libraries/LibWeb/HTML/WakeLockSentinel.idl` (new)
- `Libraries/LibWeb/idl_files.cmake`

### Out-of-process Windows Hub & Rust Handle Broker Client

Enables `ladybird-hub.exe` to run as an out-of-process Hub on Windows for Zendia's Rust UI (`zendia.exe`): Hub keeps
its own `LocalHandleBroker` / `HandleBrokerServer`, adopts the UI's overlapped `ipc` pipe directly, registers the UI
process over `ui-handle-broker`, watches `--ui-pid` on Windows, and exposes a Rust remote handle-broker client in
`libipc_rust` (`feature = "local_handle_broker"`) so shared-memory frames and file handles cross the UI ↔ Hub boundary.

- `Libraries/LibIPC/Rust/src/attachment.rs`
- `Libraries/LibIPC/Rust/src/handle_broker.rs`
- `Libraries/LibIPC/Rust/src/lib.rs`

### Windows Microphone, Camera, Screen Sharing & Camera Sandbox

Implements the missing Windows platform capture backends and screen-sharing target routing so `getUserMedia({ audio,
video })`, `enumerateDevices()`, and `getDisplayMedia()` work on Windows:

- **AudioServer (WASAPI capture & device enumeration)**: `AudioDevicesWasapi.cpp` (`IMMDeviceEnumerator` +
  `IMMNotificationClient`) and `RecordStreamWasapi.cpp` (`IAudioClient` + `IAudioCaptureClient`) wired into
  `Services/AudioServer/CMakeLists.txt` (`AUDIOSERVER_CAPTURE_BACKEND=1`, `AUDIOSERVER_DEVICE_WATCH=1`).
- **CameraServer (Media Foundation + Windows screen capture)**: `MediaFoundationCameraBackend.cpp`
  (`MFEnumDeviceSources`, `IMFSourceReader`, `CM_Register_Notification` hotplug) and `WindowsDisplayStream.cpp`
  (`Windows.Graphics.Capture` primary with GDI `BitBlt`/`PrintWindow` fallback), driven over the cross-platform
  `zendia_set_display_source_target` IPC message (`HubServer.ipc`, `CameraServerControl.ipc`, `ViewImplementation`,
  `WebContentClient`).
- **Windows Sandbox for CameraServer**: Isolates `SystemService::Camera` in its own helper process with a Win32 Job
  Object, child-process restriction, and safe image-load mitigations while keeping the user's normal token (matching
  Chromium's Windows `VideoCaptureService`), because Windows Camera FrameServer (`svchost -k Camera`),
  `CapabilityAccessManager`, third-party camera DMFTs/virtual cameras, and `Windows.Graphics.Capture` reject restricted
  tokens and Low-IL tokens with `E_ACCESSDENIED`. Also ensures `TokenWindows.cpp` includes `Authenticated Users` /
  `INTERACTIVE` in `Confinement::Interactive` restricted SIDs and never drops `starting_integrity_level` below
  `final_integrity_level_of(policy)`.
- **Preferred Microphone, Live Capture Mute & `display-capture` Permissions Policy**: Adds `set_preferred_device`,
  `input_devices_changed`, and `zendia_set_capture_muted` to `AudioServerControl` / `CameraServerControl` / `HubServer`
  so microphone device selection works in permission prompts, live mute toggles output silence / black I420 frames
  without ending tracks, and `WebContentPage` checks `PolicyControlledFeature::DisplayCapture` (`display-capture`) for
  `getDisplayMedia()`.

- **Linux PipeWire Camera & Screen-Share Improvements**: Adds Motion JPEG (`SPA_MEDIA_SUBTYPE_mjpg` via
  `libyuv::MJPGToI420`), `BGRx`/`BGRA`/`RGBx`/`RGBA` camera & ScreenCast format support (fixing Sway/Hyprland/wlroots
  and OBS Virtual Camera), WirePlumber `default.video.source` metadata tracking, sandbox-safe `mem.allow-mlock=false`
  / `module.rt=false` on `PipeWireDisplayStream`, and Flatpak `org.freedesktop.portal.Camera` PipeWire fd forwarding
  (`zendia_set_camera_portal_fd`).

- `Libraries/LibSandbox/LaunchWindows.cpp`
- `Libraries/LibSandbox/PathMarksWindows.cpp`
- `Libraries/LibSandbox/SandboxWindows.cpp`
- `Libraries/LibSandbox/TokenWindows.cpp`
- `Libraries/LibSandbox/TokenWindows.h`
- `Libraries/LibWebCommon/PermissionsPolicy/PermissionsPolicy.cpp`
- `Libraries/LibWebCommon/PermissionsPolicy/PermissionsPolicy.h`
- `Libraries/LibWebView/AudioServerControlClient.cpp`
- `Libraries/LibWebView/AudioServerControlClient.h`
- `Libraries/LibWebView/ViewImplementation.cpp`
- `Libraries/LibWebView/ViewImplementation.h`
- `Libraries/LibWebView/WebContentClient.cpp`
- `Libraries/LibWebView/WebContentClient.h`
- `Libraries/LibWebView/WebContentPage.cpp`
- `Services/AudioServer/AudioDevicesWasapi.cpp` (new)
- `Services/AudioServer/AudioServerControl.ipc`
- `Services/AudioServer/AudioServerControlClient.ipc`
- `Services/AudioServer/CaptureDevices.cpp`
- `Services/AudioServer/CaptureDevices.h`
- `Services/AudioServer/ControlConnection.cpp`
- `Services/AudioServer/ControlConnection.h`
- `Services/AudioServer/RecordStreamWasapi.cpp` (new)
- `Services/AudioServer/ServerConnection.cpp`
- `Services/AudioServer/ServerConnection.h`
- `Services/AudioServer/Tabs.cpp`
- `Services/AudioServer/Tabs.h`
- `Services/CameraServer/CMakeLists.txt`
- `Services/CameraServer/CameraBackend.h`
- `Services/CameraServer/CameraServerControl.ipc`
- `Services/CameraServer/CaptureSession.cpp`
- `Services/CameraServer/CaptureSession.h`
- `Services/CameraServer/ControlConnection.cpp`
- `Services/CameraServer/ControlConnection.h`
- `Services/CameraServer/MediaFoundationCameraBackend.cpp` (new)
- `Services/CameraServer/PipeWireCameraBackend.cpp`
- `Services/CameraServer/PipeWireDisplayStream.cpp`
- `Services/CameraServer/Rust/src/conversion.rs`
- `Services/CameraServer/Rust/src/ffi.rs`
- `Services/CameraServer/Rust/src/input.rs`
- `Services/CameraServer/Rust/src/libyuv.rs`
- `Services/CameraServer/Rust/src/session.rs`
- `Services/CameraServer/ServerConnection.cpp`
- `Services/CameraServer/ServerConnection.h`
- `Services/CameraServer/Tabs.cpp`
- `Services/CameraServer/Tabs.h`
- `Services/CameraServer/WindowsDisplayStream.cpp` (new)
- `Services/CameraServer/WindowsDisplayStream.h` (new)
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/HubServer.ipc`

### A microphone that listens before the page asks for it (seam)

Dictation speaks to a chat site in a hidden page, and people speak the moment they press the key, and let go of it with
the last word still on their lips. A page that asks for the microphone itself hears neither. `KeptMicrophone` listens for
the page from the key press on, and the track the page's `getUserMedia()` gets reads from the first word: every sink at
its own pace, through the pauses faster, until the moment the user was done. The embedder drives it with
`__zendiaMicrophone(command, argument)` in its isolated world (`run_kept_microphone_command`), and can take what was
heard out and give it to another page, for when this one crashes, loads anew or writes nothing. It opens only where the
user has allowed the page the microphone, and no page can tell that it is there. Without it, tracks work as upstream's
do. A site that takes a pause for the end stops reading while the user may already speak on: `split` keeps what it had
not read by then for the next time it asks. `MediaStreamAudioSourceNode` tells how much room its ring has, so that
nothing is dropped while a page catches up.

Without a loaded page of the site there is none to listen for. An empty view does so in the meantime, and gives what it
heard to the site's page: `zendia_listen_for_site` tells the Hub which site it hears the user for, and
`ViewImplementation::permission_origin()` then answers with that site. So the AudioServer, which refuses every tab
without the permission, lets the view hear exactly as long as the user allows the site the microphone.

`PageClient::deliver_embedder_message`, `run_javascript`, `get_source`, `reset_zoom` and `exit_fullscreen` also leave a
page alone that went on to another process while the message was on its way. They crashed the process before.

- `Libraries/LibWeb/CMakeLists.txt`
- `Libraries/LibWeb/MediaCapture/KeptMicrophone.cpp` (new)
- `Libraries/LibWeb/MediaCapture/KeptMicrophone.h` (new)
- `Libraries/LibWeb/MediaCapture/MediaDevices.cpp`
- `Libraries/LibWeb/MediaCapture/MediaDevices.h`
- `Libraries/LibWeb/MediaCapture/TrackMedia.cpp`
- `Libraries/LibWeb/MediaCapture/TrackMedia.h`
- `Libraries/LibWeb/WebAudio/MediaStreamAudioSourceNode.cpp`
- `Libraries/LibWebView/ViewImplementation.cpp`
- `Libraries/LibWebView/ViewImplementation.h`
- `Services/Hub/HubServer.ipc`
- `Services/Hub/Operations.cpp`
- `Services/Hub/Rust/src/commands.rs`
- `Services/WebContent/ConnectionFromClient.cpp`
- `Services/WebContent/ConnectionFromClient.h`
- `Services/WebContent/PageClient.cpp`
- `Services/WebContent/WebContentServer.ipc`

### Recording with MediaRecorder

The engine has `MediaRecorder` and `BlobEvent`, which it lacked upstream: ChatGPT and others record with it what they then
write down. It writes WebM with Opus sound and VP8 pictures. The Rust object holds the state and fires the events;
`MediaRecording` takes sound and pictures from the tracks, mixes and encodes the sound in the page's process, has the
pictures encoded where calls have theirs, and gives both in order to `WebMWriter`. Do not put a stand-in in the page
instead: sites forbid scripts that are not theirs.

- `Libraries/LibMediaCodecs/FFmpeg/FFmpegAudioEncoder.cpp`
- `Libraries/LibMediaCodecs/FFmpeg/FFmpegAudioEncoder.h`
- `Libraries/LibWeb/Bindings/Rust/src/media_capture/blob_event.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/media_capture/media_recorder.rs` (new)
- `Libraries/LibWeb/Bindings/Rust/src/media_capture/mod.rs`
- `Libraries/LibWeb/CMakeLists.txt`
- `Libraries/LibWeb/MediaCapture/BlobEvent.idl` (new)
- `Libraries/LibWeb/MediaCapture/MediaRecorder.idl` (new)
- `Libraries/LibWeb/MediaCapture/MediaRecording.cpp` (new)
- `Libraries/LibWeb/MediaCapture/MediaRecording.h` (new)
- `Libraries/LibWeb/MediaCapture/WebMWriter.cpp` (new)
- `Libraries/LibWeb/MediaCapture/WebMWriter.h` (new)
- `Libraries/LibWeb/idl_files.cmake`
- `Tests/LibWeb/Text/expected/all-window-properties.txt`
- `Tests/LibWeb/Text/expected/MediaCapture/media-recorder.txt` (new)
- `Tests/LibWeb/Text/expected/MediaCapture/media-recorder-video.txt` (new)
- `Tests/LibWeb/Text/input/MediaCapture/media-recorder.html` (new)
- `Tests/LibWeb/Text/input/MediaCapture/media-recorder-video.html` (new)

### Building on Ubuntu 22.04

Releases for Linux are built on Ubuntu 22.04, the oldest Linux Zendia supports, with `Meta/linux-release`. Its libdrm
has no `fourcc_mod_get_vendor`, so the engine defines it where it is missing. Its PipeWire declares MJPEG formats in
`format-utils.h`, so `PipeWireCameraBackend.cpp` includes `mjpg-utils.h` only where there is one.

- `Libraries/LibGfx/LinuxDmaBufHandle.cpp`
- `Services/CameraServer/PipeWireCameraBackend.cpp`

The packages for 64-bit ARM are built on an x86-64 computer. The build runs two of the target's programs, the parser of
the user-agent style sheets and brotli, so it starts them through `CMAKE_CROSSCOMPILING_EMULATOR`. That is empty in
every other build.

- `Libraries/LibWeb/CMakeLists.txt`
- `Meta/CMake/licenses.cmake`

### An engine optimized with a profile

`Meta/linux-release/build.sh engine` optimizes at link time and with a recorded profile of which code runs, with
Ladybird's own `LADYBIRD_ENABLE_LTO` and `LADYBIRD_PGO_PROFILE`. The newest profile in `Build/linux-release/profiles` is
used. Record a new one after a merge or larger engine changes; an old one still works, but functions that changed since
are optimized without it:

```sh
Zendia/Meta/linux-release/build.sh instrumented
Zendia/Meta/zendia.py build
Zendia/Meta/record_engine_profile.py --speedometer DIR    # a checkout of WebKit/Speedometer, branch release/3.1
```

Windows on x86_64 gets link-time optimization too, and its Rust code (JavaScript, bindings, the garbage collector) the
same profile. Clang for Windows refuses it for the C++, whose names differ anyway. Rust's names only differ in the
numbers of the crates, which `engine_profile.py` replaces:

```sh
export LLVM_PROFDATA="docker run --rm -u $(id -u):$(id -g) -v $PWD:$PWD zendia-jammy llvm-profdata"    # LLVM 22, as rustc's
export ENGINE_DIR=$PWD/Build/release-windows-lto
Zendia/Meta/windows-cross/engine.sh    # once without a profile, for the numbers
Zendia/Meta/windows-cross/engine_profile.py Build/linux-release/profiles/NEWEST.profdata $ENGINE_DIR windows-1.profdata
PROFILE=$PWD/windows-1.profdata Zendia/Meta/windows-cross/engine.sh
```

Give each profile a new file name: the compiler caches go by it. The engines for ARM get neither, as nothing here can
test them.

`ENGINE_BUILD=DIR` puts either engine into another folder, such as one on a disk with more room.

Everything optimized at link time is compiled with `-fno-strict-aliasing`. Bindings hand C++ objects over as plain
pointers, and a function that returns a `GC::Ref` writes it into what its caller reads as a `GC::Ptr`. Once the linker saw
both sides, it took that read for one of nothing and dropped the code after the call: every page of the first Windows
build of 0.2.7 crashed. `Meta/windows-cross/check_dead_ends.py` looks for code that ends that way in every engine that
`engine.sh` builds for x86_64.

The second Windows build of 0.2.7 crashed every page that ran a script for long enough to be compiled. Link-time
optimization spreads the Control Flow Guard of the C++ code to the Rust code that takes in some of it, and LLVM gets the
guard wrong for functions with the System V convention, as JIT code has: it leaves the address to check out of rax, so
Windows checked whatever was in there and ended the process. Native code now enters the code of both JITs with an
instruction of its own (`call_generated_code()`), which never has the guard, and `engine.sh` passes
`-Ccontrol-flow-guard=nochecks` to rustc, so that Rust code has none, as without link-time optimization. The guard stays
in the C++ code. `Tests/Windows/run.py` runs compiled scripts under a guard of its own and finds both.

- `Meta/CMake/compile_options.cmake`
- `AK/Rust/src/windows_code_memory.rs`
- `Libraries/LibJS/Rust/src/jit/entry_exit.rs`
- `Libraries/LibWasm/Engine/src/runtime/jit.rs`

### Windows on ARM

The engine is built for Windows on ARM with `Meta/windows-cross` and `ARCH=aarch64`. JavaScript and WebAssembly run in
their interpreters there, as neither JIT has a way to make code memory with unwind information on that system yet.

The entry and exit of the WebAssembly interpreter describe themselves to Windows' unwinder, which needed one more
directive, for the stack pointer that the exit takes from the frame pointer. The JIT has a switch of its own (`wasm_jit`)
so that the interpreter can run without it, and interpreted calls don't suspend, which needs secondary stacks. Memory
faults and crash reports read the program counter and the stack pointer from where they are in an ARM64 `CONTEXT`.

- `AK/CMakeLists.txt`
- `AK/Rust/src/region.rs`
- `Libraries/LibCore/CrashHandlerWindows.cpp`
- `Libraries/LibJS/Flap/src/lib.rs`
- `Libraries/LibJS/Flap/src/target/aarch64.rs`
- `Libraries/LibJS/Flap/tests/wasm_profile.rs`
- `Libraries/LibJS/Rust/src/interpreter/slow_paths/mod.rs` (what only the JIT uses)
- `Libraries/LibJS/Rust/src/runtime/bound_function.rs` (the same)
- `Libraries/LibWasm/Engine/build.rs`
- `Libraries/LibWasm/Engine/src/runtime/interpreter.rs`
- `Libraries/LibWasm/Engine/src/runtime/jit.rs`
- `Meta/CMake/compile_options.cmake`

### A network process that stops answering

The Hub ends a RequestServer that doesn't answer in time. What it did next with that process could end the whole browser:
handing a page's body over waited for an answer that may not fail. It now fails, and the page with it. The Hub also no
longer asks a new RequestServer for a number that it was just told.

One way to get there: the runtime calls a closed socket ready for good, and before version 2004 of Windows 10 `WSAPoll`
says nothing about a connection that failed. The task that watched such a socket never waited, so nothing else ran in the
process, not even its own end.

- `Libraries/LibRequests/RequestClient.cpp`
- `Libraries/LibWebView/RequestServerManager.cpp`
- `Services/RequestServer/Rust/src/curl.rs`
- `Tests/LibRequests/TestRequestClient.cpp`

### Waking an event loop on Windows

A completion port of an event loop tells what woke it by a number: the address of a packet, or an odd key for a process
that exited. The packet of a wake was one byte large, so it could be placed at an odd address, and was in the build for
ARM. Its first wake was then taken for the exit of a process, and no other thread could wake that loop again: the Hub
never served the pipes that its helpers asked for, and no page loaded. Packets are now aligned, which the build checks.

- `Libraries/LibCore/EventLoopImplementationWindows.cpp`

### Starting on Windows after a crash

A browser that ended without tidying up leaves its PID file and its socket behind. If another program had got its PID,
the Hub took "Connection refused" from that socket for a failure on Windows, where it is an error of another kind than on
the other systems, and quit. It now takes the files to be left over there as well.

- `Libraries/LibWebView/BrowserProcess.cpp`
- `Tests/LibWebView/TestProfile.cpp`

### Sealed memory on the kernels of Ubuntu 22.04 and 24.04

The engine seals the font catalog and the payloads of large messages against writing, and maps them read-only. Linux
5.15 and 6.8 as Ubuntu ships them refuse to map a file with a write seal as shared, so the Hub quit once a page opened.
On Linux both are mapped private instead, which uses the same pages and works on every kernel.

- `Libraries/LibCore/MappedFile.cpp`
- `Libraries/LibIPC/Rust/src/shared_memory.rs`

### Limiting parallel links

`Meta/CMake/rust_crate.cmake` replaced the list of job pools instead of adding to it, so configuring with
`LAGOM_LINK_POOL_SIZE` gave a build that Ninja refused ("unknown pool name 'link_pool'"). The release build needs that
limit: linking with link-time optimization takes gigabytes for each library.

- `Meta/CMake/rust_crate.cmake`

### Removing many nodes while something watches the page

- `Libraries/LibWeb/Bindings/Rust/src/dom/mutation_observer.rs`

An observer of a whole tree notes each node that is removed, and searched all of its notes for the node first. Emptying
a long list so took quadratic time as soon as anything observed the page: 3.8 % of Speedometer's. It no longer searches.
A node noted twice costs nothing when the notes are cleared.

### High-refresh frame pacing and engine memory efficiency

Unlocks native high-refresh-rate (>60 Hz) frame delivery and trims idle/peak engine memory usage without sacrificing
rendering fidelity:

- **Dynamic refresh-rate deadlines & triple buffering**: `EventLoop::compute_deadline` reads the active display's
  `maximum_frames_per_second()` instead of hardcoding `1000.0 / 60.0` ms, and `Compositor` allocates 3 backing stores
  on all platforms for presented views so Linux DMA-BUF and Windows CPU/DXGI presentation do not stall on 2-store
  pipeline bubbles.
- **Tighter GC & WebContent memory bounds**: lowers LibGC's max growth factor (`8` → `3`), max budget floor
  (`256 MiB` → `64 MiB`), and minimum collection threshold (`32 MiB` → `16 MiB`) so JS heaps do not balloon past 1 GB
  between collections, and lowers `ProcessManager::default_web_content_memory_limit` (`8–16 GiB` → `2–4 GiB`, capped at
  `max(1 GiB, physical_memory / 4)`) so `async_release_memory()` triggers promptly under pressure.
- **Compositor GPU/VRAM trimming**: lowers D3D12 kept-heap retention (`256 MiB` → `64 MiB`), Skia GPU resource cache
  (`96 MiB` → `64 MiB`), hidden-tab backing-store retirement (`10 s / 5 min` → `1.5 s / 20 s`) and hidden tile drop
  (`5 s` → `2.5 s`), max tile plan layers (`16` → `10`), spare tile/surface budgets (`1×` → `0.5×`), triggers
  `purge_unused_resources_once_idle()` on `CompositorState::destroy_context()`, and calls `ak_kmalloc_collect()` after
  Skia idle purges.
- **Pipelined graphical Hub startup, lazy Compositor & idle RequestServer reclamation**: graphical Hub launches
  (`!headless && !webdriver`) keep `Compositor` (`ladybird-gpu`) and `RequestServer` unspawned on empty-tab launches
  until the first real view/renderer is created (`Application::ensure_compositor_launched()`), deferring initial helper
  spawns (and the 24h automatic content-blocker check) until immediately after `hub_initialize` replies when URLs are
  present; `RequestServerOptions` caps per-site `RequestServer` processes at `8` and lowers their idle timeout from
  `60 s` to `5 s`.
- **Mimalloc OS page return, proactive memory pressure & TabDiscarder, PerSite isolation, and Hub SQLite trimming**:
  disables eager segment/arena commit and enables abandoned-page purging in mimalloc on Linux and Windows, switches
  `ak_kmalloc_collect()` to decommit (`MADV_DONTNEED` on Linux) so explicit
  reclaim drops RSS/PSS immediately, purges zygote temporary CSS parser allocations before `fork()`, releases Rust
  per-thread pools on `WebContent::release_memory`, trims hidden tabs after `2 s` and shared renderers on tab close,
  adds `MemoryPressure::Warning` at ≤15% available RAM on Linux and Windows, teaches `TabDiscarder` to trim hidden
  renderers and discard old background tabs under warning/critical pressure (`5 min` / `1 min`), sets default
  inactivity discard to `30 min` and `TabProcesses::PerSite`, caps disk SQLite page caches at `1 MiB` (`PRAGMA
  cache_size=-1024; temp_store=FILE`), and schedules a debounced Hub SQLite + allocator trim after views or helpers
  exit.

- **Zero-copy Windows D3D12 -> ANGLE D3D11 backing stores**: extends `Gfx::SharedImage` with a `D3DSharedTextureHandle`
  variant (`SharedImage.h`, `SharedImage.cpp`), exports `D3DSharedTexture` NT handles from
  `Compositor/BackingStoreFactory.cpp` when `presents_from_cpu_memory` is false on DirectX, and adds optional LCD
  text antialiasing props to `PaintingSurface::create_from_d3d_texture_also_drawn_from` so Windows frames stay in VRAM
  from `ladybird-gpu` through `zendia.exe` ANGLE without GPU->CPU->GPU copies.
  All windows share one ANGLE context (`freya-winit/src/drivers/angle.rs`), as they do on Vulkan. With one each, pages
  were imported into that of the window opened last, so they went blank in the browser's window once it was resized while
  Settings or picture-in-picture was open, and closing that window froze the browser's. The driver's test covers both. It
  needs a screen and ANGLE's libraries, so it's ignored by default; a Wine with Direct3D 11 runs it under Xvfb.
  ANGLE has shaders compiled when something is first drawn with them, and keeps them only until the browser ends. We give
  it a place on disk (`freya-winit/src/drivers/shader_cache.rs`, `shader-cache` in the data folder) through
  `EGL_ANDROID_blob_cache`, so that popups don't stutter anew after every start.
  Skia's own step before that, translating its shaders for the driver, is kept in the same place on Linux and Windows
  (`drivers/skia_shaders.rs`). Skia's Rust bindings don't offer its `PersistentCache`, so the hook is a C++ object made
  by hand, for x86-64 only: check its layout after an update of Skia. The test `skia_finds_its_shaders_again` covers it.
  The direct dependency on `freya-skia-bindings` needs `default-features = false`, or cargo builds Skia from source.

- **Memory that leaves without being missed**: what a process lets go of has to be fetched again when it's used again, so
  that happens at few moments. On Windows the working set is emptied in page processes whose tabs were hidden for a while
  (`WebContent/ConnectionFromClient.cpp`), and in the UI once after the start and after a minute in the background
  (`UI/Freya/src/idle_memory.rs`). `ak_kmalloc_collect()` must not do it: any idle thread calls that, also while a page
  is running or being drawn. On Linux, the Hub (`Core::Platform::release_program_pages()`) and the UI unmap their program
  code once after the start. The first menu is about 4 ms late for that, and an empty browser takes a third of the
  memory. The graphics process only lets go of LLVM, which it never uses.

- **A start that does not wait** (`UI/Freya/src/main.rs`, `freya-winit/src/lib.rs`): threads of their own look up the
  default fonts, load the graphics driver and compile the glass shaders while the Hub starts. The driver may be loaded
  only once the Hub is spawned, since starting a process waits for a library that another thread is loading. On Linux
  `UI/Freya/src/read_ahead.rs` has the kernel fetch the files that `Meta/packaging/linux.py` lists in
  `share/Lagom/read-at-start.txt`, 128 KB at a time: it drops the rest of a larger request without a word.

- `AK/kmalloc.cpp`
- `Libraries/LibCore/Platform/MemoryPressure.h`
- `Libraries/LibCore/Platform/MemoryPressureLinux.cpp`
- `Libraries/LibCore/Platform/MemoryPressureWindows.cpp`
- `Libraries/LibDatabase/Database.cpp`
- `Libraries/LibDatabase/Database.h`
- `Libraries/LibGC/Heap.cpp`
- `Libraries/LibGfx/SharedImage.cpp`
- `Libraries/LibGfx/SharedImage.h`
- `Libraries/LibGfx/SharedImageBuffer.cpp`
- `Libraries/LibWeb/HTML/EventLoop/EventLoop.cpp`
- `Libraries/LibWebView/Application.cpp`
- `Libraries/LibWebView/Application.h`
- `Libraries/LibWebView/ExtensionPopup.cpp`
- `Libraries/LibWebView/Options.h`
- `Libraries/LibWebView/ProcessManager.cpp`
- `Libraries/LibWebView/Settings.h`
- `Libraries/LibWebView/TabDiscarder.cpp`
- `Libraries/LibWebView/WebContentClient.cpp`
- `Libraries/LibWebView/WebContentClient.h`
- `Services/Compositor/BackingStoreFactory.cpp`
- `Services/Compositor/PaintingSurface.cpp`
- `Services/Compositor/PaintingSurface.h`
- `Services/Compositor/Rust/src/backing_stores.rs`
- `Services/Compositor/Rust/src/presenting/layers.rs`
- `Services/Compositor/Rust/src/presenting/mod.rs`
- `Services/Compositor/Rust/src/presenting/tiles.rs`
- `Services/Compositor/SkiaBackendContext.cpp`
- `Services/Compositor/SkiaDirect3DMemoryAllocator.cpp`
- `Services/Hub/Application.h`
- `Services/Hub/Operations.cpp`
- `Services/WebContent/ConnectionFromClient.cpp`
- `Services/WebContent/main.cpp`

### WebAudio burst decoding and interactive game canvas focus

- **Client-side `decodeAudioData` queuing**: `Libraries/LibMediaClient/Rust/src/client.rs` caps concurrent in-flight
  `DecodeAudioData` IPC requests at `32` and queues excess requests in FIFO order, preventing Unity/WebGL scenes that
  decode dozens or hundreds of audio clips at once from tripping `MediaServer`'s `64`-item `WorkLimit` and rejecting
  with `EncodingError: Unable to decode.` (while also bounding simultaneous `AnonymousBuffer` descriptors).
- **Interactive `<canvas>` focus reporting**: `Services/WebContent/PageClient.{h,cpp}` pushes a lightweight
  `{"kind":"canvas_focus","focused":true/false}` embedder event when a focusable `<canvas>` gains or loses focus so
  Zendia's Vim mode can automatically pass game keys through without enabling text-field IME composition.

- `Libraries/LibMediaClient/Rust/src/client.rs`
- `Libraries/LibMediaClient/Rust/src/client/tests.rs`

### Non-overlapping overlay scrollbars for tight scroll containers

- **Auto-hiding overlay scrollbars by default**: `Libraries/LibWebView/Settings.h` defaults `always_show_scrollbars` to
  `false` across all platforms (matching LibWeb's zero-gutter overlay scrollbar model so scrollbars fade out when idle
  instead of permanently covering page content, while keeping `alwaysShowScrollbars` opt-in).
- **Old profiles move to that default once**: they saved `alwaysShowScrollbars: true` as nothing but the default of its
  time. `Libraries/LibWebView/Settings.cpp` writes `scrollbarsHideByDefault` beside it, and drops the saved value of a
  file without that key. Whoever turns the setting on afterwards keeps it.
- **Compact tight-container & `scrollbar-width: thin` geometry**: `Libraries/LibWeb/Rust/src/painting/chrome_geometry.rs`
  implements `scrollbar-width: thin` sizing, scales overlay scrollbars proportionally along the cross axis in short or
  narrow containers (such as single-line horizontally scrollable code blocks) so the thumb tucks cleanly along the
  edge without overlapping text or intercepting text selection, and softens custom `scrollbar-color` outline alpha.
- **Rounded scrollbar pill rendering**: `Libraries/LibCompositing/Rust/src/display_list/replay.rs` draws both the
  scrollbar track/gutter and thumb as anti-aliased `RoundedRect` pills (`min(width, height) / 2.0`), and omits the 1 px
  contrast stroke on compact `< 6 px` pills so small thumbs keep crisp semicircular end-caps without halo bleed.
- **Smooth hover motion & reliable fade-out**: `Libraries/LibCompositing/Rust/src/scrolling/overlay_fade.rs` adds
  custom-duration `EaseOutCubic` curves; `Services/Compositor/Rust/src/scrollbar_controller.rs` animates hover
  fade-in (`160 ms`), thickness expand/shrink (`200 ms`, including immediate un-hover shrink and `always_show_scrollbars`
  hover transitions), subtle edge glide-in/out (`<= 4 px`), and fade-out (`220 ms`); `replay.rs` adds a smooth hover
  opacity/luminance lift; `Services/Compositor/Rust/src/context_state/keys_and_pointer.rs` starts hover animations at
  the pointer event timestamp (zero 1-frame delay); and `Services/Compositor/Rust/src/context_state/{mod.rs,frames_and_viewport.rs}`
  re-arm `ScrollbarFadeOut` if the timer wakes before `fade_out_time` so overlay scrollbars never stay stuck visible.

- `Libraries/LibWeb/Rust/src/painting/chrome_geometry.rs`
- `Libraries/LibCompositing/Rust/src/display_list/replay.rs`
- `Libraries/LibCompositing/Rust/src/scrolling/overlay_fade.rs`
- `Libraries/LibWebView/Settings.cpp`
- `Libraries/LibWebView/Settings.h`
- `Services/Compositor/Rust/src/scrollbar_controller.rs`
- `Services/Compositor/Rust/src/context_state/mod.rs`
- `Services/Compositor/Rust/src/context_state/frames_and_viewport.rs`
- `Services/Compositor/Rust/src/context_state/keys_and_pointer.rs`
- `Tests/LibWeb/Screenshot/expected/overlay-scrollbar-auto-colors.png`
- `Tests/LibWeb/Screenshot/expected/overlay-scrollbar-thumb-outline-over-opposite-content.png`
- `Tests/LibWebView/TestScrollbarSettings.cpp`

### Scrollbars that sites hide with `::-webkit-scrollbar`

Many sites hide the scrollbar of a row of tabs or cards with `::-webkit-scrollbar` alone, as Google does above its
results. Upstream knows only `scrollbar-width`, and drew a bar over the row. A rule for `::-webkit-scrollbar` now hides
both bars with `display: none`, the vertical one with a `width` of zero, and the horizontal one with a `height` of zero.
Nothing else of it is used: Zendia's scrollbars keep their own look.

- It is no pseudo-element: `matching.rs` and `cascade.rs` weigh its rules with those of the element they are for, and
  the outcome is one byte of the element's style (`computed_value_types::webkit_scrollbar`), which does not inherit.
- As in Chrome, a `scrollbar-width` other than `auto` wins over it, and the page's own bar takes the style of the body
  where a rule styles the scrollbars of the body, and that of the root element otherwise.
- A value that has to be computed first (`var()`, `calc()`, `revert`) hides nothing.

`Tests/LibWeb/Ref/input/webkit-scrollbar-hides-scrollbars.html` and the tests in `differential_tests.rs` and
`viewport_propagation.rs` cover it. Drop it when upstream has its own.

- `Libraries/LibWeb/Rust/src/css/computed_value_types.rs`
- `Libraries/LibWeb/Rust/src/css/computed_values.rs`
- `Libraries/LibWeb/Rust/src/css/selector_arena.rs`
- `Libraries/LibWeb/Rust/src/css/style/engine_sample.rs`
- `Libraries/LibWeb/Rust/src/css/style/layout_style.rs`
- `Libraries/LibWeb/Rust/src/css/style/pipeline/cascade.rs`
- `Libraries/LibWeb/Rust/src/css/style/pipeline/differential_tests.rs`
- `Libraries/LibWeb/Rust/src/css/style/pipeline/matched_declarations.rs`
- `Libraries/LibWeb/Rust/src/css/style/pipeline/matching.rs`
- `Libraries/LibWeb/Rust/src/css/style/pipeline/rules.rs`
- `Libraries/LibWeb/Rust/src/css/style/pipeline/self_check.rs`
- `Libraries/LibWeb/Rust/src/css/style/pipeline/traversal.rs`
- `Libraries/LibWeb/Rust/src/css/style/style_invalidation.rs`
- `Libraries/LibWeb/Rust/src/layout/viewport_propagation.rs`
- `Libraries/LibWeb/Rust/src/painting/chrome_geometry.rs`
- `Tests/LibWeb/Ref/expected/webkit-scrollbar-hides-scrollbars-ref.html` (new)
- `Tests/LibWeb/Ref/input/webkit-scrollbar-hides-scrollbars.html` (new)

### Tables follow the color of the body in quirks mode

A table of a page without a doctype takes the color of the body, not that of its parent. Upstream worked it out only
when something else restyled the table, so a script that changed the color of the page left its tables in the old one. A
pass that may restyle the body now restyles the tables too (`restyle_quirks_tables_with_body`).
`Tests/LibWeb/Text/input/css/tables-follow-body-color-changes-in-quirks-mode.html` fails without it. Drop it when
upstream's own `--verify-style` run of `tables-inherit-color-from-body-quirk.html` passes.

- `Libraries/LibWeb/Rust/src/css/style/pipeline/live.rs`
- `Tests/LibWeb/Text/expected/css/tables-follow-body-color-changes-in-quirks-mode.txt` (new)
- `Tests/LibWeb/Text/input/css/tables-follow-body-color-changes-in-quirks-mode.html` (new)

### Engine throughput optimizations (Round 12)

Profile-guided, spec-preserving engine optimizations across GC, allocator, strings, JS bytecode/runtime/JIT, HTML
parsing, DOM selector matching, CSS hashing, SVG presentation attributes, and Canvas 2D stroking while preserving idle
and hidden-tab memory reclamation:

- **GC & allocator tuning**: `Libraries/LibGC/Heap.cpp` restores burst-throughput heap budgets while keeping
  `IdleCollectionPolicy` and hidden-tab `release_memory()`, and raises `GC_GAP_QUIET_MS` to 50 ms (100 ms quiet
  window) so background gap collections do not interrupt active rendering frames; `AK/kmalloc.cpp` raises
  `mi_option_purge_delay` to 2500 ms and inlines `heap_for_partition()`.
- **String interning**: `AK/Utf16StringData.h`, `AK/Utf16FlyString.h`, and `AK/Utf16FlyString.cpp` add
  `cached_hash_unchecked()` for hash table lookups, guard static-string probes by `UTF16_STATIC_STRING_MAX_LENGTH_IN_CODE_UNITS`,
  fast-path short ASCII strings in a single pass, and avoid double hashing/lookups on `from_view_with_factory` misses.
- **JS bytecode, runtime, and JIT**: `Libraries/LibJS/JIT/Rust/src/codegen/speculation.rs` strength-reduces constant
  non-power-of-two `i32` `%` divisors (`lhs >= 0`) via exact unsigned magic multiplication; `parser/mod.rs`, `ast.rs`,
  `bytecode/executable.rs`, and `bytecode/executable_data.rs` compute `SourcePositions::lines` lazily (`OnceLock`) and
  fast-path `PropertyLookupCacheEntry::clear_if_it_has_a_dead_cell`; `bytecode/feedback.rs` fast-paths
  `update_value_feedback`; `interpreter/vm.rs` fast-paths `static_property_key` and raises `FLY_STRING_CACHE_SIZE` to
  4096; `jit_options.rs` lowers tier-up threshold/warmup (200/4) and raises callee-boost/inlining budgets (32/400/50) so
  hot functions reach JIT code faster; `runtime/{accessor,descriptor_array,map,value_traits}.rs` and `utf16.rs` optimize
  accessor lookup, descriptor binary search, `Map::Indices` identity lookups, and 2x`u64` chunked `Utf16View::hash`.
- **Bindings & compiled script cache**: `Libraries/LibWeb/Internals/ExtensionWorld.cpp` and
  `Libraries/LibWeb/Bindings/Rust/src/html/zendia_worlds.rs` pass script text zero-copy across FFI and avoid
  allocations in `KEPT_SCRIPTS`; `bindings/wrapper.rs` uses `IdentityU32BuildHasher` and inline
  `WorldWrapperBucket::{One, Many}`; `html/script_compilation.rs` raises `COMPILED_SCRIPT_CACHE_SIZE_LIMIT` to 32 MiB
  and `Services/WebContent/ConnectionFromClient.cpp` clears it on idle/hidden-tab memory release.
- **HTML parser & fragment fast path**: `Libraries/LibWeb/HTML/Parser/Rust/src/{token,parser,fragment}.rs` and
  `Libraries/LibWeb/Rust/src/html/fragment_fast_path.rs` inline `HtmlName::equals`, replace linear foreign-name scans
  and tag chains with O(1) byte/first-byte `match` dispatch, and use `SmallVec` in fragment building.
- **DOM selector matching, CSS, layout, painting, SVG, and Canvas 2D**: `Libraries/LibWeb/Rust/src/dom/id_map.rs` and
  `css/dom_selector_matching.rs` add single-selector `FastDomQueryPlan`, `matches_left_of_covered_subject`, per-selector
  `names_in_the_tree` + O(1) `id_map` pruning for multi-selector queries, subtree-filter skipping across surviving
  selectors, `FastAttributeMatch::{Exact, Substring, Prefix, Suffix}` (with class-token and `id` fast paths), and
  `FastSingleSelector` for `query_subtree`/`matches`/`closest`; `css/{static_data,computed_values,selector_arena,style/component_matching,style/selector}.rs`,
  `dom/element_core.rs`, and `painting/ink_overflow.rs` inline hot helpers and use inline zero-`Drop` deferred buffers;
  `css/{inline_style_blocks,animation,parser/stylesheet_cache,style/arrival_walk}.rs`, `dom/collection.rs`,
  `layout/{line_builder,svg_formatting_context}.rs`, and `painting/{paint_passes,paint_state,selection}.rs` replace
  hot SipHash tables/digests with `foldhash`; `Libraries/LibWeb/SVG/SVGElement.cpp` adds a strict CSS `<number>` fast
  path and separates `D`/`Transform` into a dedicated geometry cache so unique chart coordinates do not evict paint
  attributes; and `Libraries/LibGfx/Rust/src/path.rs` + `Libraries/LibCompositing/Rust/src/display_list/canvas_2d.rs`
  add a zero-allocation read-only pre-check in `stroke_path()`.

- `AK/Utf16FlyString.cpp`
- `AK/Utf16FlyString.h`
- `AK/Utf16StringData.h`
- `Libraries/LibCompositing/Rust/src/display_list/canvas_2d.rs`
- `Libraries/LibGfx/Rust/src/path.rs`
- `Libraries/LibJS/JIT/Rust/src/codegen/speculation.rs`
- `Libraries/LibJS/Rust/src/ast.rs`
- `Libraries/LibJS/Rust/src/bytecode/executable.rs`
- `Libraries/LibJS/Rust/src/bytecode/executable_data.rs`
- `Libraries/LibJS/Rust/src/bytecode/feedback.rs`
- `Libraries/LibJS/Rust/src/interpreter/vm.rs`
- `Libraries/LibJS/Rust/src/jit_options.rs`
- `Libraries/LibJS/Rust/src/parser/mod.rs`
- `Libraries/LibJS/Rust/src/runtime/accessor.rs`
- `Libraries/LibJS/Rust/src/runtime/descriptor_array.rs`
- `Libraries/LibJS/Rust/src/runtime/map.rs`
- `Libraries/LibJS/Rust/src/runtime/value_traits.rs`
- `Libraries/LibJS/Rust/src/utf16.rs`
- `Libraries/LibWeb/Bindings/Rust/src/bindings/wrapper.rs`
- `Libraries/LibWeb/Bindings/Rust/src/html/script_compilation.rs`
- `Libraries/LibWeb/HTML/Parser/Rust/src/fragment.rs`
- `Libraries/LibWeb/HTML/Parser/Rust/src/parser.rs`
- `Libraries/LibWeb/HTML/Parser/Rust/src/token.rs`
- `Libraries/LibWeb/Rust/src/css/animation.rs`
- `Libraries/LibWeb/Rust/src/css/dom_selector_matching.rs`
- `Libraries/LibWeb/Rust/src/css/inline_style_blocks.rs`
- `Libraries/LibWeb/Rust/src/css/parser/stylesheet_cache.rs`
- `Libraries/LibWeb/Rust/src/css/static_data.rs`
- `Libraries/LibWeb/Rust/src/css/style/arrival_walk.rs`
- `Libraries/LibWeb/Rust/src/css/style/component_matching.rs`
- `Libraries/LibWeb/Rust/src/css/style/selector.rs`
- `Libraries/LibWeb/Rust/src/dom/collection.rs`
- `Libraries/LibWeb/Rust/src/dom/element_core.rs`
- `Libraries/LibWeb/Rust/src/dom/id_map.rs`
- `Libraries/LibWeb/Rust/src/html/fragment_fast_path.rs`
- `Libraries/LibWeb/Rust/src/layout/line_builder.rs`
- `Libraries/LibWeb/Rust/src/layout/svg_formatting_context.rs`
- `Libraries/LibWeb/Rust/src/painting/ink_overflow.rs`
- `Libraries/LibWeb/Rust/src/painting/paint_passes.rs`
- `Libraries/LibWeb/Rust/src/painting/paint_state.rs`
- `Libraries/LibWeb/Rust/src/painting/selection.rs`
- `Libraries/LibWeb/SVG/SVGElement.cpp`

### Extension, IndexedDB, and idle/hidden memory reclamation

Fixes the real-world RAM regression on profiles with installed extensions (500 MB+ empty, 1 GB+ with 2 tabs) across
both Linux and Windows without sacrificing throughput or features:

- **Hidden extension background views & deferred Compositor**: `Libraries/LibWebView/HeadlessWebView.cpp` starts
  extension background pages with `VisibilityState::Hidden` so `release_memory_of_hidden_tabs()` runs instead of
  treating every extension process as a permanently visible foreground tab; `Application.{h,cpp}`,
  `ViewImplementation.cpp`, `WebContentClient.{h,cpp}`, and `Services/WebContent/WebContentClient.ipc` avoid eagerly
  launching `Compositor` (`ladybird-gpu`) for hidden extension pages (launching on demand via
  `ensure_compositor_connection()` if a hidden page ever needs a GPU canvas) and run one-shot post-startup allocator
  and Windows working-set trimming in `ladybird-hub` and `Services/Compositor/SkiaBackendContext.cpp`.
- **Shared extension RequestServer & shrinkable IPC buffers**: `Libraries/LibWebView/RequestServerManager.cpp` routes
  `moz-extension://` and `chrome-extension://` sites through the browser's shared `RequestServer` instead of spawning a
  dedicated network process per extension; `Libraries/LibWebView/EmbedderExtensionBridge.cpp` shrinks `m_read_buffer`
  back down after large frames.
- **Lazy IndexedDB loading & idle record parking**: `Libraries/LibWebCommon/Rust/src/indexed_db/backend/{mod,persistence,store,inspection,tests}.rs`,
  `Libraries/LibWebCommon/Rust/src/indexed_db/ffi.rs`, `Libraries/LibWebCommon/IndexedDB/Backend.{h,cpp}`, and
  `Libraries/LibWebView/IndexedDBRegistry.{h,cpp}` defer loading SQLite `IndexedDBRecords` until first access and park
  record/index payloads of idle open connections back on SQLite after a 15 s quiet window (closed ones after 2.5 s),
  reloading transparently on the next transaction. Databases that took long to read stay for 10 times as long as that.
  Each site has its own quiet window: with one for all, a site that never rests kept every other one in memory. What is
  released is freed on the main thread in slices of 3 ms (`backend/leftovers.rs`), since a second of it at once would be
  felt. Not on another thread: the allocator gives the main thread the memory of threads that ended, and then leaves it
  what others free to go through, for half a second in one go.
- **Site data is read in the background**: `Libraries/LibWebView/BackgroundDatabaseRead.{h,cpp}` reads on a thread and a
  SQLite connection of its own. The rows of a storage key come through it: `IndexedDBRegistry` keeps the storage key's
  requests waiting in order meanwhile, and `Backend::adopt_rows()` takes the rows unless they changed since. So does the
  size of all IndexedDB databases that the Privacy settings show. The main thread of the Hub must never read all rows of a
  table, or all of a site: people have gigabytes there, which take many seconds from a disk that isn't in memory yet, and
  the UI waits for that thread. Up to 0.3.0 it did both, and the browser froze at the first start after the computer's.
  `Zendia/Tests/Engine/big_site_data.py` measures it.
- **Large IndexedDB values stay on the disk**: records keep a value over 256 bytes as `Value::Row`, its length, and
  `Persistence::read_value()` reads it when a page asks. An undo entry can hold one too, since only a commit writes rows.
  A new index writes only index keys for them (`Write::IndexKeys`), so the rows of an object store whose indexes changed
  are updated in place, not deleted and written again.
- **Compact indexes, loaded in one pass**: one key's references and one record's index keys take no allocation of their
  own when there is just one, and equal index keys are shared. `bulk_load.rs` sorts all rows of an object store once
  instead of inserting each, and its tests compare the two. `IndexedDBStore::load()` reads rows in the order of the file.
- **GC block return & hidden-tab page release**: `Libraries/LibGC/Heap.{h,cpp}` preserves Round 12's burst throughput
  budgets (`256 MiB` floor, `8x` growth) while tuning the idle allocator-release window to 2.5 s, returning `MADV_FREE`
  (`LazyFree`) freed blocks to the OS (`return_freed_blocks_to_system()`) once burst work settles, and notifying
  `Services/WebContent/ConnectionFromClient.cpp` to run hidden-renderer memory release once active bursts finish
  (deferring premature hidden-tab releases mid-burst and calling `Core::Platform::release_program_pages()` on Linux
  alongside `SetProcessWorkingSetSize` on Windows, plus pre-fork page release in `Services/WebContent/main.cpp`).

- `Libraries/LibGC/Heap.cpp`
- `Libraries/LibGC/Heap.h`
- `Libraries/LibWebCommon/IndexedDB/Backend.cpp`
- `Libraries/LibWebCommon/IndexedDB/Backend.h`
- `Libraries/LibWebCommon/Rust/src/indexed_db/backend/bulk_load.rs` (new)
- `Libraries/LibWebCommon/Rust/src/indexed_db/backend/cursor.rs`
- `Libraries/LibWebCommon/Rust/src/indexed_db/backend/inspection.rs`
- `Libraries/LibWebCommon/Rust/src/indexed_db/backend/leftovers.rs` (new)
- `Libraries/LibWebCommon/Rust/src/indexed_db/backend/mod.rs`
- `Libraries/LibWebCommon/Rust/src/indexed_db/backend/persistence.rs`
- `Libraries/LibWebCommon/Rust/src/indexed_db/backend/row_format.rs`
- `Libraries/LibWebCommon/Rust/src/indexed_db/backend/store.rs`
- `Libraries/LibWebCommon/Rust/src/indexed_db/backend/tests.rs`
- `Libraries/LibWebCommon/Rust/src/indexed_db/ffi.rs`
- `Libraries/LibWebCommon/Rust/src/indexed_db/key.rs`
- `Libraries/LibWebView/Application.cpp`
- `Libraries/LibWebView/Application.h`
- `Libraries/LibWebView/BackgroundDatabaseRead.cpp` (new)
- `Libraries/LibWebView/BackgroundDatabaseRead.h` (new)
- `Libraries/LibWebView/CMakeLists.txt`
- `Libraries/LibWebView/EmbedderExtensionBridge.cpp`
- `Libraries/LibWebView/Forward.h`
- `Libraries/LibWebView/HeadlessWebView.cpp`
- `Libraries/LibWebView/IndexedDBRegistry.cpp`
- `Libraries/LibWebView/IndexedDBRegistry.h`
- `Libraries/LibWebView/IndexedDBStore.cpp`
- `Libraries/LibWebView/IndexedDBStore.h`
- `Libraries/LibWebView/RequestServerManager.cpp`
- `Libraries/LibWebView/ViewImplementation.cpp`
- `Libraries/LibWebView/WebContentClient.cpp`
- `Libraries/LibWebView/WebContentClient.h`
- `Services/Compositor/SkiaBackendContext.cpp`
- `Services/WebContent/ConnectionFromClient.cpp`
- `Services/WebContent/WebContentClient.ipc`
- `Services/WebContent/main.cpp`
- `Tests/LibWebView/CMakeLists.txt`
- `Tests/LibWebView/TestBackgroundDatabaseRead.cpp` (new)
- `Tests/LibWebView/TestIndexedDBStore.cpp`

### A page that changes during a style update

Two of upstream's own fixes, taken ahead of the next merge, word for word: `16fd12574da` (#19870, "the host mints new text
identities in order") and `54c7e20bc41` (#19902, "a read runs style updates until none is pending"). Ordinary pages crashed
their tab with the first, some loads in three: captcha.com, and by upstream's report Stack Overflow and weather.gov. A merge
that has both commits takes upstream's version of all of it, and this section goes.

- `Libraries/LibWeb/Rust/src/css/style/engine_calls.rs`
- `Libraries/LibWeb/Rust/src/css/style/reaction_application.rs`
- `Libraries/LibWeb/Rust/src/render_state.rs`
- `Libraries/LibWeb/Rust/src/render_state/document_host.rs`
- `Tests/LibWeb/Text/expected/HTML/frame-in-flight/starting-style-beside-a-style-drain-that-publishes.txt`
- `Tests/LibWeb/Text/expected/HTML/frame-in-flight/text-arriving-beside-a-style-drain.txt`
- `Tests/LibWeb/Text/input/HTML/frame-in-flight/starting-style-beside-a-style-drain-that-publishes.html`
- `Tests/LibWeb/Text/input/HTML/frame-in-flight/text-arriving-beside-a-style-drain.html`

### File upload memory efficiency, accurate tab memory limits, and website file drag-and-drop

Prevents repeated file uploads on media-heavy web apps (such as WhatsApp Web) from hitting false out-of-memory kills,
and makes OS-to-website file drag-and-drop work natively across Wayland, X11, and Windows:

- **Zero-copy File/Blob upload paths & GC external-memory accounting**: `File::create(ByteBuffer, ...)` and
  `Blob::create(ByteBuffer, ...)` adopt `Core::ImmutableBytes` directly without copying on `<input type=file>`
  selection, `Blob::slice_blob` shares immutable backing storage for large slices, `Blob::array_buffer()` avoids two
  redundant copies of the already-fresh result `ArrayBuffer`, `FileReader` implements `OWNS_EXTERNAL_MEMORY` with live
  external-memory accounting and releases `current_read` on completion, and `Fetch::Infrastructure::Body` reports its
  external bytes to `LibGC`.
- **Accurate Linux `LazyFree` accounting & reclaim-before-kill tab memory limits**: adds
  `Core::Platform::process_non_reclaimable_memory_bytes()` (subtracting `LazyFree` `MADV_FREE` pages from
  `/proc/<pid>/smaps_rollup` on Linux when checking limit exceedance), raises `default_web_content_memory_limit` to
  `4–8 GiB` (capped at `max(2 GiB, physical_memory / 2)`) while keeping the soft `async_release_memory()` warning
  capped at `2 GiB`, and gives helpers one 4-second reclaim grace period before forceful termination (unless over 1.5×
  the limit).
- **Deferred drop-time file delivery & native `<input type=file>` drops**: `EventHandler::handle_drag_and_drop_event`
  and `web_html_end_drag_and_drop` accept real `SelectedFile`s (including `last_modified`) on `Drop` to replace
  lightweight hover placeholders without reading large files during hover (enabling live `dragenter`/`dragover` on
  Wayland before drop paths arrive), return `EventResult::Accepted` when a `Drop` is unhandled so the browser can fall
  back to opening the dropped file, and handle native file drops directly onto `<input type=file>` elements.

- `Libraries/LibCore/ImmutableBytes.cpp`
- `Libraries/LibCore/ImmutableBytes.h`
- `Libraries/LibCore/Platform/ProcessResourceUsage.h`
- `Libraries/LibCore/Platform/ProcessStatisticsLinux.cpp`
- `Libraries/LibCore/Platform/ProcessStatisticsMach.cpp`
- `Libraries/LibCore/Platform/ProcessStatisticsUnimplemented.cpp`
- `Libraries/LibCore/Platform/ProcessStatisticsWindows.cpp`
- `Libraries/LibWeb/Bindings/Rust/src/file_api/blob.rs`
- `Libraries/LibWeb/Bindings/Rust/src/file_api/exports.rs`
- `Libraries/LibWeb/Bindings/Rust/src/file_api/file.rs`
- `Libraries/LibWeb/Bindings/Rust/src/file_api/file_reader.rs`
- `Libraries/LibWeb/Bindings/Rust/src/html/drag_and_drop.rs`
- `Libraries/LibWeb/Bindings/Rust/src/html/drag_data_store.rs`
- `Libraries/LibWeb/Fetch/Infrastructure/HTTP/Bodies.cpp`
- `Libraries/LibWeb/Fetch/Infrastructure/HTTP/Bodies.h`
- `Libraries/LibWeb/FileAPI/Blob.cpp`
- `Libraries/LibWeb/FileAPI/File.cpp`
- `Libraries/LibWeb/FileAPI/File.h`
- `Libraries/LibWeb/HTML/DragDataStore.cpp`
- `Libraries/LibWeb/HTML/HTMLInputElement.cpp`
- `Libraries/LibWeb/HTML/HTMLInputElement.h`
- `Libraries/LibWeb/Page/EventHandler.cpp`
- `Libraries/LibWeb/Rust/src/html/drag_and_drop.rs`
- `Libraries/LibWebView/ProcessManager.cpp`
- `Libraries/LibWebView/ProcessManager.h`

### Coding agent rules and skills

Project-level Antigravity coding-agent guardrails (`AGENTS.md`) and the Zendia build, cross-check, and `perf.py`
verification runbook (`.agents/skills/zendia-perf-and-verify/SKILL.md`). Upstream has neither path.

- `AGENTS.md`
- `.agents/skills/zendia-perf-and-verify/SKILL.md`
