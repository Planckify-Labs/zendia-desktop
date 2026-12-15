# Site panel parity with the old Zendia

The site panel opens from the sliders button at the end of the address bar. It holds the page actions, the site's
extensions, the site's settings and the connection security. The port draws the panel itself
(`UI/Freya/src/ui/chrome/address_bar/site_panel.rs`), but many of its controls do less than the old fork's, and several
open surfaces the port does not have yet. This document lists every difference, says what the fork does in enough
detail to rebuild it, and is the checklist for finishing the port.

**The bar:** the site panel and everything it opens behave, look and read like the old fork. A difference is a defect
unless it is listed under [Approved differences](#approved-differences).

Audited on 2026-12-02: the port at `6bd455232b6` against the old fork at `~/zendia` `7c8241f` (release 0.2.0b,
installed in `~/.local/opt/zendia`). The fork was driven live under Xvfb, and every control was clicked.

## Evidence

Screenshots of the fork are in `.sppanel/ref/shots/` at the repo root (git-excluded; a copy is in
`~/zendia-reference-shots/site-panel/`), dark theme, 1600×1000. `.sppanel/ref/tools/` drives the fork live (see its
`README.md`), `.sppanel/ref/tools/testext/` holds two test extensions (an MV2 one with a popup, a badge and a menu
item; an MV3 one with host permissions and no popup), and `.sppanel/ref/fork/` is the fork's build.

Fork sources:

| Part | File in `~/zendia` |
| --- | --- |
| Panel logic | `src/zen/urlbar/ZenSiteDataPanel.sys.mjs` |
| Panel markup | `src/browser/base/content/zen-panels/site-data.inc` |
| `...` menu | `src/browser/base/content/zen-panels/popups.inc:65` (`#zenSiteDataActions`) |
| Panel style | `src/zen/common/styles/zen-single-components.css:286-660` |
| Icons | `src/browser/themes/shared/zen-icons/icons.css:463-760` |
| Strings | `locales/en-US/browser/browser/zen-general.ftl:107-155` |
| Firefox parts it calls | `browser/omni.ja` of the installed build: `browser-siteIdentity.js` (identity popup, clear data), `browser-addons.js:2844-3010` (extension menu), `pageinfo/` (Page Info), `ScreenshotsUtils.sys.mjs`, `browser-places.js` (bookmark panel) |

Severity:

| Level | Meaning |
| --- | --- |
| P1 | A feature of the fork is missing or does nothing |
| P2 | Works, but behaves differently |
| P3 | Looks or reads differently |

## Approved differences

| What | Fork | Port | Decided |
| --- | --- | --- | --- |
| Boosts | Boost button in the header row, Boosts section, boost indicator on the site button | None | User, before 2026-11-26 (Boosts are excluded from the port) |
| Manage extensions destination | `about:addons` | Settings window, Extensions group | Ladybird's internal pages are not ported (user, 2026-11-24); Settings → Extensions is the port's extensions manager |
| First-run callout | "A new home for add-ons, permissions, and more" | None | Only shown to users migrating from an older Zen; the port has no such users |

## The fork, control by control

The panel is 220 px wide. Top to bottom:

1. **Header row** (`#zen-site-data-header`): Share, Screenshot, Bookmark (and Boost, excluded). With the sidebar on the
   left in single-toolbar mode the row is reversed. Tooltips: "Share This Page", "Take a Screenshot", "Bookmark This
   Page". The bookmark tooltip stays "Bookmark This Page" when the page is bookmarked; only the fill changes.
2. **Extensions** section: header "Extensions" with a "Manage" link, then 44×34 tiles for the unpinned extensions, then
   a `+` tile with no tooltip.
3. **Settings** section: header "Settings" with a "More" link, then one row per site permission that is not "ask",
   then "Tracking Protection" last. The section is hidden when it has no rows.
4. **Footer**: security pill, reader mode button, `...` button. The whole footer is hidden on secure internal pages.

"Manage" and "More" are invisible at rest and fade to 50 % opacity in 150 ms while the pointer is anywhere over their
section. Hovering the link itself adds a 10 % background.

### Header row

| Control | Fork behaviour |
| --- | --- |
| Share | Disabled unless the scheme starts with `http`. Linux has no share sheet, so it copies the current URL (stripped of tracking parameters), shows the toast "Copied current URL!" for 3 s, and closes the panel |
| Screenshot | Always enabled. Closes the panel and starts Firefox Screenshots: see [Screenshots](#screenshots) |
| Bookmark | Enabled on every page. Filled and tinted when the page is bookmarked. Closes the panel and opens the bookmark panel anchored to the site button: see [Bookmark panel](#bookmark-panel) |

### Extensions section

| Control | Fork behaviour |
| --- | --- |
| Tile click | Closes the panel and runs the extension's action: opens its popup anchored to the site button, or fires `onClicked` |
| Tile badge | The action's badge text and colours on the icon's top right |
| Tile tooltip | The action's title |
| Tile right-click | Opens the extension menu: see [Extension menu](#extension-menu) |
| `+` | Closes the panel and switches to a tab on `https://addons.mozilla.org/en-US/firefox/`, opening one if none exists. **Zendia differs (user, 2026-12-06):** `+` opens a menu under the tile, "Firefox Add-ons" or "Chrome Web Store" (`https://chromewebstore.google.com/`), via `site.get_extensions store=firefox\|chrome`; the "..." menu's "Add Extensions" still opens addons.mozilla.org |
| Manage | Closes the panel and opens the extensions manager |
| Overflow | Above 420 px the tile area scrolls, with its bottom edge fading out |

### Extension menu

Built by Firefox's `gUnifiedExtensions.updateContextMenu`, in this order, hiding what does not apply:

1. The extension's own menu items for the `browser_action` / `action` context (`menus` API), then a separator.
2. Site access, for MV3 extensions with host permissions: a disabled header "Extension Can Read and Change Data:", then
   radios "Only When Clicked" and "Always Allow on <host>", then a separator.
3. "Pin to Toolbar" (a checkbox; checked when the extension is pinned). Pinning moves the button into the address bar
   and out of the panel.
4. "Move Up" and "Move Down": reorder the tiles. Move Up is hidden on the first tile, Move Down on the last. Choosing
   them keeps the panel open.
5. Separator, "Manage Extension" (opens that extension's page in the manager), "Remove Extension", "Report Extension".

"Remove Extension" asks first: title "Remove <name>?", a checkbox "Report this extension to Planckify Labs", buttons
Cancel and Remove (`25-ext-remove-prompt-dark.png`). Remove is disabled for extensions that cannot be uninstalled.
"Report Extension" opens `https://addons.mozilla.org/en-US/firefox/feedback/addon/<id>/` in a new tab. Every item
except Move Up and Move Down closes the site panel.

### Settings section

One row per permission whose state is Allow or Block (Prompt is hidden), in the order the permission store returns
them, then Tracking Protection. Rows are added for permissions in use without a stored decision: location and VR
while shared, and camera, microphone and screen while a WebRTC capture runs. Storage access and cross-site cookie
permissions are left out.

A row is a 34 px circle with the permission's icon, the name, and the state under it ("Allowed" / "Blocked"; for
Tracking Protection "Enabled" / "Disabled"). The circle is at full opacity when allowed or enabled and at 60 %
otherwise; it scales to 1.05 on hover and 0.95 on press. Clicking a row flips Allow and Block at once, keeps the panel
open, and updates the row in place.

Names and icons (`18-permissions-dark.png`):

| Permission | Name | Icon (`zen-icons/`) |
| --- | --- | --- |
| camera | Use the camera | `camera-fill.svg` |
| microphone | Use the microphone | `microphone-fill.svg` |
| geo | Access your location | `geo-fill.svg` |
| desktop-notification | Send notifications | `desktop-notification-fill.svg` |
| autoplay-media | Autoplay | `autoplay-media-fill.svg` |
| popup | Third-party redirects | `popup-fill.svg` |
| xr | Access virtual reality devices | `xr-fill.svg` |
| cookie | Set cookies | `settings-fill.svg` |
| persistent-storage | Store data in persistent storage | `persistent-storage-fill.svg` |
| screen | Share the screen | `screen.svg` |
| install | Install add-ons | `extension-fill.svg` |
| shortcuts | Override keyboard shortcuts | `settings-fill.svg` |
| focus-tab-by-prompt | Switch to this tab | `settings-fill.svg` |
| open-protocol-handler | Open applications | `settings-fill.svg` |
| midi, midi-sysex, serial, local-network, loopback-network, speaker | Firefox's label | `settings-fill.svg` |
| Tracking Protection | Tracking Protection | `tracking-protection-fill.svg`, whatever the state |

Tracking Protection shows only on `http`, `https` and `ftp` pages. Turning it off stores a per-site exception that
survives restarts and reloads the page; turning it on removes the exception and reloads.

"More" opens [Page Info](#page-info) on its Permissions tab; the panel stays open.

### Footer

| Control | Fork behaviour |
| --- | --- |
| Security pill | "Secure" (lock) when the page has a host and a valid TLS connection; "Extension" on extension pages; "Not Secure" otherwise, including `file:`, `about:blank` and reader view. Click: closes the panel and opens the [identity popup](#identity-popup) |
| Reader mode | Hidden (space kept) unless the page can be read in reader view. In reader view it is active, with the tooltip "Close Reader View"; otherwise "Enter Reader Mode". Click: closes the panel and toggles reader view |
| `...` | Opens the actions menu below it; the panel stays open |

On secure internal pages (`about:preferences` and the like) the whole footer is hidden, `...` included.

### Actions menu

| Item | Fork behaviour |
| --- | --- |
| Clear Cookies and Site Data | Opens the confirm dialog "Removing Cookies and Site Data": "Removing cookies and site data may log you out of websites. Are you sure you want to remove cookies and site data for **<base domain>**?", Cancel / Remove (`07-clear-data-dialog-dark.png`). Remove deletes cookies and storage for the whole base domain (eTLD+1). The page is not reloaded |
| Manage Extensions | Opens the extensions manager, closes the panel |
| Add Extensions | Same as the `+` tile |
| All Site Settings | Opens Page Info on its Permissions tab |

Separators after the first and third items. Icons (from the user's screenshot of the fork): trash, settings, plus,
sliders.

### Page states

| Page | Share | Bookmark | Settings section | Footer | Pill |
| --- | --- | --- | --- | --- | --- |
| `https:` | on | on | permissions + Tracking Protection | shown | Secure |
| `http:` | on | on | permissions + Tracking Protection | shown | Not Secure |
| `file:`, `about:blank` | off | on | hidden | shown | Not Secure |
| Reader view | off | on | hidden | shown, reader button active | Not Secure |
| Secure internal page | off | on | hidden | hidden | — |
| Empty tab (new tab page) | site button hidden | | | | |

The site button is also hidden while the address bar is expanded (the floating bar).

### Identity popup

Opened by the security pill (`02-security-click-dark.png`, `03-identity-subview-dark.png`). Anchored to the identity
icon, which replaces the site button while the popup is open.

- Main view: heading "Site information for <host>", then a row with the lock and "Connection secure" (or "Connection
  not secure") and a `>` arrow.
- Security subview: back arrow and "Connection security for <host>"; "You are securely connected to this site." (or
  the not-secure text); "Verified by: <issuer organisation>"; a "More information" button that opens Page Info on its
  Security tab.

### Page Info

A separate window, about 682×550, titled "Page Info — <url>", with four tabs (`04-…`, `05-…`):

- **General:** Title, Address, Type, Render Mode, Text Encoding, Size, Modified; "Meta (N tags)" with a Name/Content
  table.
- **Media:** a table of the page's images and media (Address, Type, Size, Alternate Text, Count) with a preview,
  details (Location, Type, Size, Dimensions), "Select All" and "Save As…".
- **Permissions:** "Permissions for: <origin>", then one row per permission. Each row has its name, a "Use Default"
  checkbox, and radios. Rows and radios, in order:
  Access local network devices (Always Ask, Allow, Block); Access MIDI devices (same); Access MIDI devices with SysEx
  support (same); Access serial ports (same); Access this device (same); Access virtual reality devices (same); Access
  your location (same); Ask to open app links (Always Ask, Block); Autoplay (Allow Audio and Video, Block Audio, Block
  Audio and Video); Install add-ons (Always Ask, Allow, Block); Override keyboard shortcuts (Allow, Block); Select
  speakers (Always Ask, Block); Send notifications (Always Ask, Allow, Block); Set cookies (Allow, Allow for Session,
  Block); Share the screen (Always Ask, Block); Store data in persistent storage (Always Ask, Allow, Block); Switch to
  this tab (Always Ask, Allow); Third-party redirects (Allow, Block); Use the camera (Always Ask, Allow, Block); Use the
  microphone (Always Ask, Allow, Block).
- **Security:** Website Identity (Website, Owner, Verified by, "View Certificate"); Privacy & History ("Have I visited
  this website prior to today?", "Is this website storing information on my computer?" with "Clear Cookies and Site
  Data", "Have I saved any passwords for this website?" with "View Saved Passwords"); Technical Details (cipher suite,
  key size and TLS version, two explanation lines, the Certificate Transparency line).

Every tab has a Help button.

### Screenshots

Firefox Screenshots, started by the header's Screenshot button (`08-…` to `11-…`):

1. **Select:** the page dims. In the middle: a face icon, "Drag or click on the page to select a region. Press ESC to
   cancel." and a Cancel button. Top right: "Save visible" and "Save full page". Hovering highlights the element under
   the pointer, and a click selects it.
2. **Region:** after a drag, a dashed box with eight round handles, a size label ("600 × 300"), and ✕ / Copy /
   Download under it. The handles resize it and dragging inside moves it.
3. **Preview:** after "Save visible" or "Save full page", a framed preview with Retry, ✕, Copy and Download.

Copy puts the image on the clipboard; Download saves a PNG through the downloads system. Escape cancels at any step.

### Bookmark panel

Firefox's edit-bookmark panel, anchored to the site button (`12-bookmark-click-dark.png`, `14-bookmark-edit-dark.png`):

- On a page that is not bookmarked, clicking Bookmark saves the bookmark at once and shows "Add bookmark": a preview
  tile, Name (prefilled with the title, selected), Location (Bookmarks Toolbar, Bookmarks Menu, Other Bookmarks,
  Choose…, plus an expander that shows the folder tree), Spaces (an expander picks spaces), Cancel and Save. Cancel
  removes the bookmark again. Save shows the toast "Saved to bookmarks".
- On a bookmarked page the panel reads "Edit bookmark" with Remove bookmark and Save.

## Defects

`SP-` numbers are stable; strike a row through and add ✓ when it is done, as `VimParity.md` does.

Rows marked ✓ were fixed in the panel on 2026-12-02 (`site_panel.rs`, `site_info.rs`, `toolbar.rs`, the new
`site.get_extensions` command, eight permission icons) and checked the same day in the real window and the gallery
against the fork's shots: `https://example.com/`, `about:blank`, `file:///etc/hostname`, `about:settings`; Manage and
More on hover; Tracking Protection off; Share's toast; `+` opening then switching to the store tab; the fork's fourteen
permissions side by side with `18-permissions-dark.png` (names, icons, order, dimming, 42 px rows). The rest is assigned to the
briefs in `SitePanelBriefs/`.

### Panel content

| ID | Sev | Port today | Fix |
| --- | --- | --- | --- |
| ~~SP-01~~ ✓ | P2 | Share opens Zendia's share dialog (`Command::ShareOpen`) | Copy the current URL and show "Copied current URL!" (as `address_bar.copy_current_url` does), then close the panel. Enabled only for `http`/`https` |
| ~~SP-02~~ ✓ | P2 | Bookmark toggles the bookmark directly and keeps the panel open | Close the panel and open the [bookmark panel](#bookmark-panel) (SP-40) |
| ~~SP-03~~ ✓ | P3 | Bookmark tooltip becomes "Remove Bookmark" when bookmarked | Keep "Bookmark This Page" |
| ~~SP-04~~ ✓ | P2 | Bookmark disabled on non-web pages | Enabled on every page |
| ~~SP-05~~ ✓ | P2 | `+` tile and "Add Extensions" open Settings → Extensions | Switch to or open a tab on `https://addons.mozilla.org/en-US/firefox/` (the ExtensionServer already installs from AMO) |
| ~~SP-06~~ ✓ | P3 | `+` tile has the tooltip "Add Extensions" | No tooltip |
| ~~SP-07~~ ✓ | P3 | "Manage" rests at 55 % opacity | 0 at rest, 50 % while the pointer is over the section, 150 ms fade, 10 % background on link hover (as "More" already does, but its hover value is 85 %, not 50 %) |
| ~~SP-08~~ ✓ | P2 | "More" opens Settings | Open Page Info on its Permissions tab, panel stays open (SP-50) |
| ~~SP-09~~ ✓ | P2 | Tracking Protection is the first row | Last row, after the permissions |
| ~~SP-10~~ ✓ | P3 | Tracking Protection icon switches to the outline icon when disabled | Always `tracking-protection-fill`; only the circle's opacity changes |
| ~~SP-11~~ ✓ | P3 | Disabled circles use 52 % opacity | 60 % |
| ~~SP-12~~ ✓ | P2 | Permission set is Camera, Microphone, Location, Notifications, Autoplay, Pop-up Windows, Screen Sharing, Clipboard, with short names | The fork's permission ids, names and icons from the table above. Clipboard is not a fork permission. See [Open decisions](#open-decisions) for which ones the engine can enforce |
| ~~SP-13~~ ✓ | P2 | Extra row "Cookies & Site Data · Clear" | Remove it, and its slot in the panel's vim navigation; clearing lives in the actions menu |
| ~~SP-14~~ ✓ | P2 | Extra note "Built-in browser page — site permissions do not apply." | Remove it; hide the section when it has no rows |
| ~~SP-15~~ ✓ | P2 | Permissions in use but not stored (location, camera, microphone, screen) are not shown | Add a row while they are in use, as the fork does (done 2026-12-15: camera, mic, screen, location) |
| ~~SP-16~~ ✓ | P2 | Security pill toggles an inline drawer with a sentence about the connection | Close the panel and open the [identity popup](#identity-popup) (SP-30) |
| ~~SP-17~~ ✓ | P3 | Pill labels "Internal Page", "Local File", "Local Page", "Extension Page" | "Secure", "Not Secure" or "Extension" only, by the fork's rule |
| ~~SP-18~~ ✓ | P2 | Footer keeps `...` on internal pages and only hides the pill | Hide the whole footer on secure internal pages |
| ~~SP-19~~ ✓ | P2 | Reader button has no active state and always says "Enter Reader Mode" | Active fill and "Close Reader View" in reader view. Keep its space when hidden |
| ~~SP-20~~ ✓ | P2 | Tracking Protection only flips a flag in the model | Per-site exception enforced by the content blocker, persisted, page reloaded (SP-60) |
| ~~SP-21~~ ✓ | P2 | Toggling a row reaches the engine only for microphone, location and notifications (`hub_adapter.rs` `set_site_permission`); the rest change the model only | Enforce every listed permission the engine supports (done 2026-12-15: camera, persistent-storage, mic, location, notifications, autoplay) |
| ~~SP-22~~ ✓ | P3 | Rows sit 46 px apart (38 px rows, 8 px spacing) and the header is 8 px above the first row | Rows 42 px apart with no extra spacing, header 2 px above the first row (`.zen-site-data-section { gap: 2px }`); measure against `18-permissions-dark.png` |
| ~~SP-23~~ ✓ | P2 | Not checked live: `toolbar.rs` shows the site button whenever the floating bar is closed, which would include the empty tab | Hide it on the empty tab, as the fork does |

### Extension menu

| ID | Sev | Port today | Fix |
| --- | --- | --- | --- |
| ~~SP-24~~ ✓ | P1 | The extension's own `browser_action` menu items are missing | List them first, then a separator (the ExtensionServer has to send its `menus` entries for the action context) |
| ~~SP-25~~ ✓ | P1 | No site access items | For MV3 extensions with host permissions: disabled header, "Only When Clicked", "Always Allow on <host>", separator. Needs the ExtensionServer to support per-site host permission grants |
| ~~SP-26~~ ✓ | P1 | No "Move Up" / "Move Down" | Reorder the tiles; hide at the ends; panel stays open. Persist the order |
| ~~SP-27~~ ✓ | P1 | No "Report Extension" | Open the AMO feedback page for the extension in a new tab |
| ~~SP-28~~ ✓ | P2 | "Remove Extension" removes at once | Confirm dialog "Remove <name>?" with the report checkbox, Cancel, Remove; Remove disabled for extensions that cannot be uninstalled |
| ~~SP-29~~ ✓ | P3 | Port has "Extension Options", which the fork's menu does not | Remove it from this menu (the extensions manager keeps options) |

### New surfaces

| ID | Sev | Missing | Fix |
| --- | --- | --- | --- |
| ~~SP-30~~ ✓ | P1 | Identity popup | Native popover with the main view and the security subview. Needs the page's TLS state and certificate issuer from the engine |
| ~~SP-40~~ ✓ | P1 | Bookmark panel | Native popover: add/edit, name, folder picker and tree, spaces, Cancel/Remove, Save, "Saved to bookmarks" toast |
| ~~SP-50~~ ✓ | P1 | Page Info window | Second OS window like Settings, four tabs. Needs page metadata, media list, TLS details and per-site permissions from the engine |
| ~~SP-51~~ ✓ | P1 | Clear data confirmation | Native dialog with the fork's text; Remove clears cookies and storage for the base domain (SP-62) |
| ~~SP-52~~ ✓ | P1 | Screenshots tool | Overlay over the page view: select, element hover, region with handles and size label, Save visible, Save full page, preview, Copy, Download, Escape. The Hub already has `view_take_and_save_screenshot` and `view_save_screenshot`; full-page capture and clipboard image copy need checking |

### Engine seams

Each one touches upstream files, so each gets one generic seam listed in `Zendia/FORK.md`.

| ID | Need |
| --- | --- |
| ~~SP-60~~ ✓ | Per-site content-blocker exception (persisted), and a way to list the exceptions |
| ~~SP-61~~ ✓ | Per-site decisions for every permission the port lists, enforced where the engine has the feature (done 2026-12-15) |
| ~~SP-62~~ ✓ | Clear cookies and site storage for one base domain (today only `clear_browsing_data` by time range exists) |
| ~~SP-63~~ ✓ | TLS state, cipher, protocol and certificate issuer for a view's page |
| ~~SP-64~~ ✓ | Page metadata for Page Info: MIME type, render mode, encoding, size, last modified, meta tags, media list |

## Decisions

Made by the user on 2026-12-02:

1. **All twenty permissions, stored per site.** The panel and Page Info list every permission the fork lists, with its
   names and icons. Each choice is stored per site and enforced where the engine has the feature (location,
   microphone, notifications, autoplay, the content blocker today); the others take effect as the engine gains them.
2. **Who builds it.** Claude fixes the panel itself now. Everything else (the extension menu, the five new surfaces,
   the engine seams) goes to agy through the briefs in `SitePanelBriefs/`, launched by the user later.

## Acceptance checks

An item is done when, on the port in a virtual display, the same steps as the fork's shot give the same result:

1. Open the panel on `https://example.com/`, `http://` (local fixture), `file:///etc/hostname`, `about:blank`, an
   article in reader view, an internal page and the empty tab, and compare each with the page-states table.
2. Click every control in the tables above and compare the result with the matching shot.
3. Install the two test extensions from `.sppanel/ref/tools/testext/` and run the extension menu on each.
4. Set the permissions from `18-permissions-dark.png` and compare the rows, order and icons.
5. Turn Tracking Protection off on a page with a known tracker, check it loads after the reload, restart, check the
   exception is still there.
6. Clear site data for a page that set a cookie and `localStorage`, reload, check both are gone, and that another base
   domain's are not.

## Progress (2026-12-02, Claude building the briefs directly)

- **S1 done, checked live:** per-site store for the 18 kinds the engine does not keep (`site-settings.json`), engine
  permissions mirrored from each view, Tracking Protection through the engine's `contentBlockers.disabledSites` with a
  reload, autoplay through `autoplay.siteFilters`, microphone-in-use row, reader button (Firefox's readerable rule),
  reader view's page state. SP-15 (microphone only; the engine has no camera, screen or VR), SP-19, SP-20, SP-21,
  SP-60, SP-61.
- **S2 done, checked live:** extension menu with its own items, site access (cgx-webext `originControls` /
  `setSiteAccess`), Pin, Move Up/Down (saved), Manage, Remove dialog with report, Report. Menus drawn like the fork's
  (no icons, checkbox/radio marks, Escape closes only the menu). SP-24 to SP-29.
- **S3 done, checked live** (Escape/outside-click panic fixed): `bookmarks.json`, folders with the three roots, spaces per bookmark,
  `site.bookmark.edit` (also Ctrl+D), bookmark panel (`address_bar/bookmark_panel.rs`), "Saved to bookmarks" toast.
- **S4 done, checked live** (`ui/page/screenshot.rs`): select with hover highlight, drag region with handles and size,
  Save visible / Save full page into the preview, Download (Firefox's file name, listed as a download through
  `download.record_file`), Copy (image clipboard via `arboard`, read back from the X clipboard). The region border is solid where
  the fork's is dashed (Freya borders have no dash style); the fork's face icon is a camera icon here.
- **S6 done, checked live:** `zendia_site_data_info` / `zendia_clear_site_data` seam (cookies and web storage of the
  base domain and subdomains; the HTTP cache is not cleared per site), confirmation dialog
  (`address_bar/clear_data_dialog.rs`).
- **S5 done, checked live** (`ui/page_info/`): Page Info as its own OS window (690×548, one per page address; asking
  again focuses it and switches tab; Alt+G/M/P/S, Escape and Ctrl+W). General (every field, Firefox's formats, meta
  table), Media (Firefox's media collection and counts, column picker, multi-select, true type and size of the
  selected item, Dimensions, preview at natural size, Select All, Save As through the downloads system), Permissions
  (the 20 rows in the fork's order with "Use Default", shared with the site panel both ways), Security (identity,
  visits before today from history, site data with "Clear Cookies and Site Data" through the same prompt, Technical
  Details with Firefox's strings, "View Certificate" as a page of the chain), Help. Page facts come from the automation
  world's `page_info` request; tab icons were cut from Firefox's `pageInfo.png`; since the icon redesign (2026-12-05) they are the set's duotone
  `info`, `media`, `permissions` and `lock` at 32px.
- **S7 done, checked live** (`address_bar/identity_popup.rs`): the pill (and its vim slot) runs `site.identity.open`,
  which closes the panel and opens the popup where the panel sits; the identity icon takes the site button's place
  while it is open. Main view with every mode the port can reach (secure, not secure, file, extension, internal,
  associated; the row opens the subview only for secure and not secure, as Firefox), clear-data footer when the site
  stores something; security subview with the fork's lines and "More information" opening Page Info on Security. The
  inline drawer is gone.
- **SP-63 differs from the brief:** RequestServer never reads the TLS session (curl's cipher and certificate are not
  asked for anywhere), so threading it to the UI would touch RequestServer, LibRequests, WebContent and the Hub.
  Instead `Libraries/SiteSecurity` makes its own handshake to the same host and port with the system roots (rustls,
  cached per host for the process) and reads protocol, cipher, key size, issuer, Certificate Transparency (embedded
  SCTs) and the chain. It reports what the server negotiates with a client like the engine's: example.com gives
  `TLS_AES_256_GCM_SHA384, 256 bit keys` where the fork's NSS, which prefers AES-128, gets `TLS_AES_128_GCM_SHA256`.
- **Seam widened:** `zendia_site_data_info` now answers cookies, storage and storage bytes separately, for Page Info's
  "Yes, cookies and 4.9 KB of site data".

### Known differences after QA

- The port has no password manager: "Have I saved any passwords" is always "No" and "View Saved Passwords" only logs.
- No mixed-content, certificate-exception, HTTPS-only or EV modes in the identity popup: the engine reports none of
  them. Owner is always "This website does not supply ownership information." (true for non-EV certificates).
- "View Certificate" opens a page listing the chain instead of Firefox's `about:certificate`.
- In-use rows (SP-15) are shown for camera, microphone, screen sharing, and geolocation whenever active.
- Engine-enforced permissions (SP-21, SP-61): location, microphone, camera, notifications, autoplay, and persistent storage are enforced directly in the engine; permissions without an engine backend remain stored and displayed in the site panel.
- Page Info's General "Size" needs the page's Navigation Timing entry; it shows when the engine has one.
- Screenshots: solid region border (Freya has no dashed borders) and a camera icon for the fork's face icon.
- Page Info's Help goes to Firefox's SUMO page with the fork's version string (`0.2.0b`), not checked against the
  fork's own click.
