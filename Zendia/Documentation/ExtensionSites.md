# The websites an extension may run on

A user can let each extension run on every website but some, or only on some. This holds in the engine: a site that is off
is not only spared the extension's scripts, the extension does not learn that it was visited.

## The rules

An extension has one `SiteRules`: `only_listed`, a map from a site to a choice (`On`, `Click`, `Off`), and a `revision`.

- **A site** is a host, a host with a port, or `file://`. It covers everything under it: `example.com` covers
  `www.example.com`. Of several rules the closest one decides, so `docs.google.com` can stay on under a `google.com` that
  is off. An address of numbers covers itself alone, and a whole ending (`com`) covers nothing.
- **Without a rule** a site is on, or off when `only_listed` is set.
- **The page decides.** "Only on youtube.com" includes the servers and frames a YouTube page is made of, and not a YouTube
  video inside another site. A rule for a frame's own site can only hold back more.
- **`Click`** lets the extension in when its button is pressed, until the tab leaves the site.
- **One list, both ways round.** A rule that says what would hold anyway stays in the map and is not shown
  (`SiteRules::rows`). Switching between "every website" and "only some" and back therefore loses nothing.
- Rules only take away. The one thing they give: "Always" on a site grants the optional hosts the manifest names there,
  as the browsers' own menus do.

Extension pages, `about:` and the like are no website and are not governed. The `history` and `bookmarks` APIs are not
either: they are about the user's records, not about a page. An extension's own `fetch` is held to the rules by the
address it asks for, as it is for no page.

Cookies have no port: all ports of a host share them. A rule for `localhost:3000` therefore counts for the cookies of
`localhost`, and when the ports disagree the strictest one decides (`SiteRules::choice_for_cookies`).

## What is held back

`cgx-webext` (`site_rules.rs`, used through `PermissionState`) applies the rules to content scripts, `scripting` and
`tabs.executeScript`, `webRequest`, `declarativeNetRequest`, `webNavigation`, `cookies`, cross-origin `fetch`,
`captureVisibleTab`, the page's context menu, and what `tabs` tells of a tab (no address, title or icon, even with the
`tabs` permission).

Content scripts need the page around a frame, so the Hub sends `pageUrl` and `tabId` with `content_script_programs` and
`context_init`. For requests the page is told by the request itself (`NetworkState::page_of`), since the browser's list of
tabs may still name the page before. A frame of another site has a process of its own, whose page does not display the tab
(`displays_tab()` is false): its documents and requests must still carry the tab's id (`extension_tab_id`), or the rules
would go by the frame's site. A document whose scripts were allowed when it asked for them and are not any more gets
`{ok: false}` from `context_init`. That is not misbehaviour, and must not end the process.

## Who owns what

| Part | Where |
|---|---|
| Matching and enforcement | `cgx-webext/crates/webext/src/site_rules.rs`, `permissions.rs` |
| Keeping them | `ExtensionServer`, in the extension's `permissions` storage (`siteRules`); the older `siteAccess` is read as rules |
| Editing, what the user types, the sentence, the rows | `BrowserCore/src/site_rules.rs` |
| The panel | `UI/Freya/src/ui/extensions/sites.rs` |

The two `site_rules.rs` read a rule the same way; a change to one is a change to both.

BrowserCore sends the whole set (`set_site_rules`) and changes its model only when that worked. Each edit raises
`revision`. A snapshot with a lower one is from before the edit: the model keeps its rules and sends them again, which also
mends a server that stopped before it kept them.

## Commands

| Command | Arguments |
|---|---|
| `extension.choose_sites` | `extension_id`; opens the panel |
| `extension.set_site_access` | `extension_id`, `choice` (`always`, `on_click`, `never`): the site of the page in front |
| `extension.set_site_rule` | `extension_id`, `site` (one or several), `choice`; without a choice the site joins the list |
| `extension.remove_site_rule` | `extension_id`, `site` |
| `extension.set_only_listed` | `extension_id`, `only_listed` |

## Where it shows

- **The panel**, from Settings, the extensions menu, a tile in the site panel and a toolbar button's menu. It offers the
  open sites and, for "only some", the ones the extension names. Changes hold at once. Pages already open show them once
  loaded again, which the foot offers.
- **Menus** have the three choices for the page in front, with a tick on the one in force. They are left out where the
  extension could do nothing anyway (`site_reach`).
- **An extension that is off here** has a resting icon, and its tooltip and its row say so. Pressing one without a popup
  offers "Run Here".

## Tests

`Zendia/Tests/Extensions/site-rules/run.py` drives the built browser. Give it a short `TMPDIR` (`/dev/shm`): the Hub's socket
name must fit in 108 bytes. The gallery's "Extensions Menu" section has the
states "Off Here", "Websites", "Only Some Websites" and "No Websites Yet".
