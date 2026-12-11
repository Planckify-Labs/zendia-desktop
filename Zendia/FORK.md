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

Script contexts for the Automation World, plugin page scripts and extension content scripts, with realm-scoped CSP,
Trusted Types, error reporting and timers. Since the 2026-12-10 merge a world is upstream's own kind of world
(`Bindings::create_a_realm_of_wrapper_world_for_window`, `WrapperWorld::Type::Extension`), with the window's settings
object. LibWeb's C++ can no longer run script for a result, wrap an object or call a callback, so
`Bindings/Rust/src/html/zendia_worlds.rs` exports those for `ExtensionWorld`. Upstream moved the VM's host hooks to
Rust, so their extension checks are in the Rust bindings, which ask C++ through `web_internals_is_extension_host_defined`
(`ExtensionWorld.cpp`). Errors and promise rejections of a world fire in that world only upstream since 2026-12-09
(`a32b8164bc8`), so Zendia's own checks there were dropped on 2026-12-11 (they kept the events from the extension's
world too).

- `Libraries/LibFetch/ContentSecurityPolicy/FetchIntegration.cpp`
- `Libraries/LibWeb/Bindings/Rust/src/bindings/environment_settings_object.rs`
- `Libraries/LibWeb/Bindings/Rust/src/html/host_hooks.rs`
- `Libraries/LibWeb/Bindings/Rust/src/html/mod.rs`
- `Libraries/LibWeb/Bindings/Rust/src/html/zendia_worlds.rs`
- `Libraries/LibWeb/CMakeLists.txt`
- `Libraries/LibWeb/DOM/Document.cpp`
- `Libraries/LibWeb/DOM/Document.h`
- `Libraries/LibWeb/Forward.h`
- `Libraries/LibWeb/HTML/LocalNavigable.cpp`
- `Libraries/LibWeb/HTML/Parser/HTMLParser.cpp`
- `Libraries/LibWeb/HTML/WindowOrWorkerGlobalScope.cpp`
- `Libraries/LibWeb/Internals/ExtensionBridge.cpp`
- `Libraries/LibWeb/Internals/ExtensionBridge.h`
- `Libraries/LibWeb/Internals/ExtensionBridge.idl`
- `Libraries/LibWeb/Internals/ExtensionWorld.cpp`
- `Libraries/LibWeb/Internals/ExtensionWorld.h`
- `Libraries/LibWeb/Page/Page.h`
- `Libraries/LibWeb/TrustedTypes/TrustedTypePolicy.cpp`
- `Libraries/LibWeb/idl_files.cmake`

### Module schemes and network hook (seams)

Extension origins, CORS-free extension fetches, and the hook for declarativeNetRequest, webRequest and webNavigation.
Fetching lives in `LibFetch` since upstream's 2026-11-29 split and knows no pages, so it asks extensions through
`Fetch::ExtensionHooks`, whose host each process installs: WebContent's (`Loader/ExtensionNetwork.cpp`) reports through
the request's page, the UI process's (`EmbedderExtensionBridge.cpp`) for the navigations it now fetches itself.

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
- `Libraries/LibWeb/Loader/ExtensionNetwork.cpp`
- `Libraries/LibWeb/Loader/ExtensionNetwork.h`
- `Libraries/LibWebCommon/Fetch/Infrastructure/URL.h`
- `Libraries/LibWebCommon/Loader/SiteCompatibility.cpp`
- `Libraries/LibWebCommon/Loader/SiteCompatibility.h`
- `Libraries/LibWebCommon/SecureContexts/AbstractOperations.cpp`
- `Libraries/LibWebView/NavigationParamsCreation.cpp`

### Embedder channel in the Hub, LibWebView and WebContent (seam)

Generic embedder channel (`view_embedder_message` / `view_embedder_reply` for Automation World, and
`connect_embedder_channel` forwarding engine extension hooks to Zendia's sandboxed `ExtensionServer` process). No
`cgx-webext` code or C ABI lives in upstream C++. Two small additions for the embedder's look and vim mode:
`view_set_user_style` / `set_user_style` give every page of a view a user style sheet (Zendia's scrollbar colors),
resent with the other preferences when a view gets a new page; `PageClient` reports the input method state and
editable-element focus (`email`, `number`, `date`, `select`, `textarea`, `contenteditable`, `designMode`) after each
rendering update that moved focus; and `PageClient`'s isolated embedder worlds expose unsolicited event posting,
closed-shadow-root inspection, user-triggered selection copying, and same- and cross-process child-frame evaluation over the
generic embedder channel.
A world name ending in `#activation` runs the script in that world right after the document, and the UI process's
record of the page, get user activation: Zendia's own controls (the Picture-in-Picture button) start what the web
reserves for user gestures without a synthetic click into the page. Only the embedder sends these messages.

- `Libraries/LibWebView/Application.cpp`
- `Libraries/LibWebView/Application.h`
- `Libraries/LibWebView/CMakeLists.txt`
- `Libraries/LibWebView/EmbedderExtensionBridge.cpp`
- `Libraries/LibWebView/EmbedderExtensionBridge.h`
- `Libraries/LibWebView/ViewImplementation.cpp`
- `Libraries/LibWebView/ViewImplementation.h`
- `Libraries/LibWebView/WebContentClient.cpp`
- `Libraries/LibWebView/WebContentClient.h`
- `Libraries/LibWebView/WebContentPage.cpp`
- `Libraries/LibWebView/WebContentPage.h`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/ConnectionFromUI.h`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/HubServer.ipc`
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
- `Services/Hub/ConnectionFromUI.h`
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
- `Services/Hub/ConnectionFromUI.h`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/HubServer.ipc`
- `UI/Qt/HubConnection.h`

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
- `Services/Hub/ConnectionFromUI.h`
- `Services/Hub/HubServer.ipc`

### Importing cookies (seam)

`zendia_import_cookies` and `Application::zendia_import_cookies`: the cookies of a Firefox-family profile that Zendia
imports (Firefox's own profile migrator copies them) go into the engine's cookie jar, so the user stays signed in.

- `Libraries/LibWebView/Application.cpp`
- `Libraries/LibWebView/Application.h`
- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/ConnectionFromUI.h`
- `Services/Hub/HubServer.ipc`

### Engine settings and browsing data for Zendia's settings window (seam)

`zendia_engine_settings`, `zendia_set_engine_setting` (DNS over HTTPS/TLS, Global Privacy Control, the content blocker
and its per-site switch), `zendia_estimate_browsing_data` and `zendia_clear_browsing_data` with their answers: Zendia's
native settings use the engine settings and the clearing that Ladybird's `about:settings` uses, with the same JSON.

- `Services/Hub/ConnectionFromUI.cpp`
- `Services/Hub/ConnectionFromUI.h`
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
- `Services/Hub/ConnectionFromUI.h`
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
- `Services/Hub/ConnectionFromUI.h`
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
- `Services/Hub/ConnectionFromUI.h`
- `Services/Hub/HubClient.ipc`
- `Services/Hub/HubServer.ipc`
- `UI/Qt/HubConnection.h`

### Drags out of pages (seam)

Ladybird runs a drag that starts in a page (a link, an image, a draggable element) inside that page only. Once its
`dragstart` is not cancelled, the page now reports the drag data store's text items, with two hints (what was dragged,
a link's text), as `view_did_start_drag`, so Zendia carries the drag onto its own UI (the tab list, the web chat panel,
…) or out of the window to other applications; it ends the page's drag with a `MouseCancel` when the drop happens
elsewhere.

- `Libraries/LibWeb/Page/DragAndDropEventHandler.cpp`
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
- `Services/Hub/ConnectionFromUI.h`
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

### Web compatibility data

A rule for addons.mozilla.org that names the site, which the combined WebCompat file requires. A candidate to offer
upstream.

- `Base/res/ladybird/WebCompat.json`

### Font rules of style sheets

Inserting or removing a CSS rule reads the document's font rules again only when the rule is, or holds, an
`@font-face`, `@font-feature-values` or `@import` rule (`rust_rule_may_hold_font_rules`), so a page that inserts many
style rules stays fast.

- `Libraries/LibWeb/CSS/CSSGroupingRule.cpp`
- `Libraries/LibWeb/CSS/RustRule.h`
- `Libraries/LibWeb/CSS/StyleSheetState.cpp`
- `Libraries/LibWeb/Rust/src/css/rule.rs`
- `Libraries/LibWeb/Rust/src/css/rule/compilation.rs`
- `Libraries/LibWeb/Rust/src/css/rule/read.rs`
