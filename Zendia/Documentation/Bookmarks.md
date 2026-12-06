# Bookmarks

Zendia's bookmarks live in the browser core (`Architecture.md`, "Where state lives"): `bookmarks.json` in the
profile, folders under three roots (Bookmarks Toolbar, Bookmarks Menu, Other Bookmarks) as Firefox names them, and the
spaces a bookmark belongs to. This document covers the bookmark manager in the library and how every bookmark
surface sits on liquid glass (`LiquidGlassEverywhere.md`), with glass's motion (`LiquidGlassMotion.md`).

## Where bookmarks are reached

| Way in | What it does |
| --- | --- |
| Ctrl+D, the site panel's Bookmark button, the tab menu's "Bookmark Tab…", the app menu's Bookmarks › "Bookmark Current Tab" | `site.bookmark.edit`: bookmarks the page in the Bookmarks Toolbar if it isn't yet, then opens the bookmark panel on it |
| The app menu's Bookmarks › "Manage Bookmarks", Ctrl+Shift+O, `<leader>ob` (vim), `gb` (vim, in the library) | `library.open section=bookmarks`: the library's Bookmarks section |

Before 2026-12-06 "Manage Bookmarks" opened the engine's `about:bookmarks`, which only the Qt UI answers, so it showed
nothing; and the two menu items above named commands that didn't exist (`bookmark.toggle`, `tab.bookmark`).
`about:bookmarks` itself is left as upstream ships it.

## The manager (library › Bookmarks)

`UI/Freya/src/ui/library/sections/bookmarks.rs`; what it lists comes from `Libraries/BrowserCore/src/bookmarks.rs`
(folder tree with counts, search and sort, space filter, menus), so the view only draws.

- **Folder tree** on the left, roots first and each folder under its parent. The folder shown is marked by one lens of
  glass gliding between folders on the selection spring, as the library rail's is. Hover a folder of your own for
  Rename and Remove; a second press on the folder shown, or Rename, names it in place (Enter keeps, Esc drops). "New
  Folder" makes one inside the folder shown and starts naming it. Right-click: New Folder Inside, Remove Folder.
- **List** on the right: the folder's bookmarks, or while searching, those of every folder whose name or address holds
  every word (each row then says its folder). Sort and Filter: your order, name, newest, site; all spaces or one
  space (a bookmark with no spaces of its own shows in all). Rows lift into glass when pressed and **glide to their new
  places** when the list changes (reorder, drop, removal, Undo, a search narrowing) on glass's `MOVE` spring. Click
  opens in a new tab (Ctrl/Cmd+click in the background, middle click too); hover for Edit and Remove; right-click for
  Open in New Tab / Background Tab / This Tab, Copy Link, Remove Bookmark.
- **Dragging** a row (past glass's 6 px slop) lifts the bookmark out as a capsule of glass that follows the pointer on
  the tracking spring, leans with its sideways speed and stretches with its vertical speed; the row stays as a faint
  place-holder. Over the list, a drop line glides between rows (only in your own order, without a search). Over the
  tree, a second lens, tinted in the accent, glides from folder to folder, and the capsule shrinks and reads "Move to
  …". Letting go moves it (`bookmark.move`); Esc or letting go elsewhere drops nothing; the capsule dematerializes.
- **Editor**: Edit opens a glass popover that grows out of where it was asked for, with name, address, folder (a
  tree with a gliding accent lens) and spaces (chips), and Remove, Cancel, Save (Zendia's green). Enter saves; Esc or
  a click outside drops the changes.
- **Removing** a bookmark or a folder (with everything in it) says so in a toast with **Undo**
  (`bookmark.restore`, which puts back the last removal where it was; the core keeps the last 16).
- **Empty states** are duotone (`IconGuide.md` section 3): an empty folder says how bookmarks get there; a search that
  found nothing says where it looked.
- **Keyboard**: the library's keys (`j k`, `gg G`, `/`, `s` labels, `<CR>` `o` open, `d` remove with Undo, `y` copy the
  address, `m` the menu). The section opens with the search box focused, as History does.

The section is 600 px wide (a 212 px tree). The folder it shows is kept in `LibraryViewState::bookmarks_folder`, so it
reopens there.

## The bookmark panel (Ctrl+D)

`UI/Freya/src/ui/chrome/address_bar/bookmark_panel.rs` keeps the fork's layout (`SitePanelParity.md`, SP-40) and moved
from Firefox's solid colours onto the glass it stands on:

- fields and buttons are translucent fills, Save is the accent (it was a grey slab), every button lifts into glass;
- the folder tree's chosen folder is a lens of accent glass gliding between rows (it was Firefox's blue bar), and its
  box is a translucent field with rounded corners;
- the tree and the spaces list **open by growing** on the morph springs (`kit/reveal.rs`, `Reveal`) instead of
  appearing, and the chevrons spring round;
- the location menu pops in and dematerializes on glass (`use_glass_linger`, `.shown`) with a highlight gliding
  between its items, and now opens under its field (it was placed 151 px to the right: absolutely placed children
  start inside the card's padding);
- the spaces list uses the glass checkboxes; the preview shows the page's badge at 48 px instead of a 16 px glyph.

## Commands (core)

| Command | Does |
| --- | --- |
| `site.bookmark.edit` | Bookmark the page if needed, open the panel |
| `bookmark.update` | Name, folder, spaces, and now `url` |
| `bookmark.remove` | With `undoable=true`, a toast offers Undo |
| `bookmark.open` | `new_tab` (default true), `in_background` |
| `bookmark.move` | Into `folder_id`, before `before` or at the folder's end |
| `bookmark.restore` | Undo the last removal |
| `bookmark.folder.create` / `.rename` / `.remove` | The roots can't be renamed or removed; removing takes the subfolders and their bookmarks |

Tests: `stub::tests::the_bookmark_manager_moves_renames_removes_and_restores`, `bookmark_commands_parse_from_names`,
`bookmarks::tests`.

## Checking it

Gallery: `zendia-gallery --section library --state bookmarks` (also `bookmarks-nested`, `bookmarks-empty-folder`,
`bookmarks-empty`), and `--section address-bar --state site-secure-perms`, then the site panel's Bookmark button, for
the panel. Under Xvfb with `FREYA_RENDERER=software` a slow frame makes springs look late; time motion on hardware.
