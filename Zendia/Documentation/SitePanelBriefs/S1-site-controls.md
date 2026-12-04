# S1: site controls that work

Owns `SP-15`, `SP-19`, `SP-20`, `SP-21`, `SP-60`, `SP-61`. Read the parity doc's "Settings section", "Footer" and
"Page states" first.

The panel now draws the fork's 21 permission kinds (`SitePermissionKind` in `site_info.rs`) with the fork's names and
icons, but the decisions live only in the in-memory stub model, reach the engine for three kinds, and are lost on
restart. Tracking Protection only flips a flag. The reader button never shows. Make all of it real.

## 1. Per-site permission store (SP-61)

The user decided (2026-12-02): **all 21 permissions, stored per site, enforced where the engine can.**

- A persisted store in `Libraries/BrowserCore` keyed by origin: kind → Allow / Block (Prompt means no entry). Look at
  how the core persists its other per-profile state (settings, bookmarks, downloads) and do the same. It survives
  restarts and is per profile.
- Keep the order decisions were made in: the panel lists rows in that order, as the fork does.
- `site.permission.set` writes the store and publishes `SiteInfoUpdated`. Add `site.permission.reset` (back to
  Prompt) for Page Info's "Use Default" (S5 needs it) if the existing command cannot express it.
- When the user answers an engine permission prompt with a lasting decision, record it in the store so the row
  appears (find the prompt flow: `view_did_show_permission_prompt`, `view_answer_permission_request` in
  `UI/Freya/src/hub_adapter.rs`). Temporary decisions show while they last, as the fork's do.
- On startup and whenever a view loads an origin, push the stored decisions the engine understands into it
  (`view_set_site_permission` already exists for geolocation, microphone and notifications).
- Enforce every kind the engine has a feature for. Today: location, microphone, notifications
  (`LibWebCommon/Permissions/Permissions.h`); autoplay through `WebView::Settings` site filters
  (`add_autoplay_site_filter`, needs a seam to reach it from the UI if none exists). Check the engine for pop-up
  blocking, cookies, persistent storage and the rest; enforce what exists. List in the report which kinds are
  enforced and which are stored only.

## 2. Permissions in use (SP-15)

The fork adds a row while a permission is in use without a stored decision: location and VR while shared; camera,
microphone and screen while a capture runs. Find what the engine reports about active captures (the Hub's media and
permission messages) and show those rows the same way.

## 3. Tracking Protection exceptions (SP-20, SP-60)

- The fork: turning Tracking Protection off for a site stores a persistent exception, then reloads the page; turning
  it on removes the exception and reloads. The panel stays open. The row shows only on `http`, `https` and `ftp`.
- The engine's content blocker is upstream Ladybird's (filter lists plus custom filters, see
  `Libraries/LibWebView/Application.cpp` around the content blocker list and `Settings.h`). Add one generic seam that
  exempts a top-level site from blocking (all requests made by pages of that site), persisted with the core's store
  or the engine's settings. An allow rule in the custom filter syntax (`@@||host^$document`) may already do it: check
  the blocker's parser before adding code.
- `site.tracking_protection.toggle` updates the store, applies the exception, publishes `SiteInfoUpdated`, and reloads
  the active tab.

## 4. Reader view (SP-19)

- Availability: the fork shows the reader button only when the page can be shown in reader view (Firefox's
  "probably readerable" check after load). Add the check to the automation world (`Libraries/Automation/src/
  automation_world.js`, next to `toggle_reader_mode`) and report it per tab after each load. Set
  `SiteInfo::reader_mode_available` (or a per-tab field, since it is per page) from it.
- Active state: `AutomationResponse::ReaderMode { active }` is dropped in `stub/page_actions.rs`. Keep it per tab.
  While active, the panel's reader button has the active fill and the tooltip "Close Reader View"; otherwise "Enter
  Reader Mode".
- While reader view is active, the panel behaves as the fork's does on `about:reader`: Share disabled, Settings section
  hidden, pill "Not Secure".
- When the button is hidden its 30 px slot stays (the fork uses `visibility: hidden`).

## Acceptance

- Set every kind on a test page through `site.permission.set` and through Page Info's future command; restart; the rows
  come back in the same order with the fork's names and icons (`18-permissions-dark.png`).
- Block location on a page that calls `navigator.geolocation.getCurrentPosition`: no prompt, error callback. Allow it:
  no prompt. Same for notifications and microphone. Autoplay blocked: a muted-less `<video autoplay>` does not play.
- Tracking Protection off on a page that loads a script from a domain on the filter list: the script loads after the
  reload; on again: blocked after the reload; the exception survives a restart.
- Reader button appears on a long article page and not on a short page; active state and tooltip flip with reader view.
