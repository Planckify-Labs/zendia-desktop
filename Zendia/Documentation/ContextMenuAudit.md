# Context menu audit

Every context menu in Zendia: which rows had no icon, and which rows did nothing or did the wrong thing. Everything
listed was fixed on 2026-12-22; sections 1 to 3 keep what was found, and section 5 says what was done. Line numbers are
those of the audit, before the fixes.

Audited on 2026-12-22 at `821ee1a738f`. How:

- A temporary test built the core's menus in many states (1,271 rows), ran the UI's own `menu_item_icon` on every row,
  parsed every command and invoked it on the core without an engine.
- The suspicious rows were run in the core and the state compared before and after. These say **run** below.
- The rest was read in the code, from the menu row to the engine call. These say **read**.
- Nothing was clicked in the running app.

Paths are under `Zendia/`. `menus.rs` is `Libraries/BrowserCore/src/menus.rs`; `context_menu.rs` is
`UI/Freya/src/ui/chrome/menus/context_menu.rs`.

## 1. Rows that do nothing

The command name does not exist, so the click is logged and dropped (`UnknownCommand`).

| | Menu | Row | Command | Where | What a fix can use | Proof |
| --- | --- | --- | --- | --- | --- | --- |
| [x] | Tab > Move Tab | Move to Start | `tab.move_to_start` | `menus.rs:2050` | `Command::TabMove` | run |
| [x] | Tab > Move Tab | Move to End | `tab.move_to_end` | `menus.rs:2060` | `Command::TabMove` | run |
| [x] | Tab > Move Tab | Move to New Window | `tab.move_to_new_window` | `menus.rs:2070` | `Command::TabDetachToNewWindow` | run |
| [x] | Tab | Select All Tabs | `tab.select_all` | `menus.rs:2079` | The selection lives in the sidebar's view state (`selected_tabs`), so it needs a view request | run |
| [x] | Tab > Close Multiple Tabs | Close Tabs to Start | `tab.close_to_start` | `menus.rs:2099` | `RelativeClose::Left`, from the clicked tab | run |
| [x] | Tab > Close Multiple Tabs | Close Tabs to End | `tab.close_to_end` | `menus.rs:2109` | `RelativeClose::Right`, from the clicked tab | run |
| [x] | Image on a page | Copy Image | `page.copy_image` | `menus.rs:4020` | The engine has `view_copy_context_menu_image` and Qt uses it (`UI/Qt/ContextMenus.cpp:287`); it needs a command, a `TabSource` method and the Hub message | run |

## 2. Rows that do the wrong thing

### Can lose the user's data

| | Menu | Row | What happens | What it should do | Proof |
| --- | --- | --- | --- | --- | --- |
| [x] | Tab > Close Multiple Tabs | Close Other Tabs | Works from the active tab. Right-click a background tab and that tab is closed while the active one stays (`stub/tab_actions.rs:401`) | Keep the clicked tab | run |
| [x] | Library > History tab | Clear history > any range | Clears at once, "Everything" included | The old fork asks first (`confirmClear`) | read |
| [x] | Library > space card | Delete Space | Deletes at once; its tabs move to the nearest space | The old fork asks first; `ViewRequest::SpaceDeleteConfirm` already exists | read |

### Pretend to work

| | Menu | Row | What happens | Proof |
| --- | --- | --- | --- | --- |
| [x] | Library > Media item | Open | Shows "Opening…" and opens nothing (`stub/library_media.rs:1391`) | read |
| [x] | Library > Media item | Show in Folder | Shows "Showing…" and opens nothing (`stub/library_media.rs:1402`) | read |
| [x] | Library > Media item | Copy | Copies the file's path as text; the old fork copies the file | read |

The Media section itself is a placeholder. "Show Media" fills it with five made-up files (`aurora-workspace.png`,
`demo-walkthrough.mp4`, …; the video doesn't exist on disk), plus finished media downloads. The real scanner,
`scan_media_folders` (`library_media.rs:165`), is written, but only its own test calls it. (run)

### Act on the wrong thing, or on too little

| | Menu | Row | What happens | Proof |
| --- | --- | --- | --- | --- |
| [x] | Several tabs selected | Close, Reload, Mute, Pin, Essentials, Unload, Duplicate, Rename, Bookmark, Move to Space, Move Tab, Send to Device, Split, Add Route | Only one tab is changed: the first selected one in the sidebar's order, which may not be the clicked one. Only Ask, Mention and Move to Folder use them all | run (Close); read |
| [x] | Folder | New Tab | Opens a tab outside the folder (`menus.rs:2274`) | run |
| [x] | Library > History row | Forget About This Site | Removes history only, without asking. The old fork opens its dialog for clearing the site's data | read |
| [x] | Library > space card | Create Space | Makes an unnamed space at once; every other menu opens the create form (`space.create_form.open`) | read |
| [x] | Link on a page | Send Link to Device, Ask about a link | The link's text never arrives (`link_text: None`, `menus/mod.rs:254`), so the title sent is the address. The engine's request has no such field yet | read |
| [x] | Link on a page | Download Link and Download Linked File | Two rows for one command (`menus.rs:3165`, `3171`) | run |
| [x] | Library > Downloads tab | Clear All Downloads | Clears finished ones only, as the old fork does; the label says all | run |
| [x] | Library > routing rule (Vim `Menu` key) | Copy Link | Copies the rule's pattern, which may not be a link | read |
| [x] | Library > download (Vim `Menu` key) | Move to Queue | Missing, though the mouse menu has it (`browser.rs:1575`) | read |

### Don't show their state

| | Menu | Row | What happens | Proof |
| --- | --- | --- | --- | --- |
| [x] | Sidebar | Compact Mode, Enable Compact Mode, Hide Tab Bar, Hide Top Bar, Hide Both | They are on/off rows, but the context menu draws marks only for `Checkable`, never for `Toggle`, so on and off look the same | read |
| [x] | Site panel > extension | On All Sites | Looks like a choice; clicking only closes the menu (`SiteMenuAction::Nothing`) | read |

## 3. Rows with no icon

The rule (IconGuide.md, "Menus"): every row at a menu's top level has an icon; inside a submenu, a group has icons on
every row or on none.

### Top level: these break the rule

| | Menu | Rows |
| --- | --- | --- |
| [x] | Tab | Unsplit Tabs (the icon table knows `split.add` but not `split.unsplit`) |
| [x] | Folder | Move Out of Folder |
| [x] | Page, link, selection | Copy Link to Highlight |
| [x] | Page | Ask Every Chat Site (the Ask row loses its icon when "All" is picked, `menus.rs:1769`) |
| [x] | Text field | Spelling suggestions, No Guesses Found, Ignore Spelling, Add to Dictionary, Languages; Check Spelling when it is off |
| [x] | Video, audio | Loop when it is off |
| [x] | Sidebar | Compact Mode, Move Tabs to Left / Right |
| [x] | Library > space card | Change Name…, Change Icon…, Theme…, Unload Space, Unload All Other Spaces, Clear Unpinned Tabs, Create Space, Delete Space, Space Routing Settings (only Switch to Space has one) |
| [x] | Library > History row | Reopen Page, Open in New Tab, Open in Background Tab, Copy URL, Forget This Page, Forget About This Site |
| [x] | Library > bookmark | Open in New Tab, Open in Background Tab, Open in This Tab, Remove Bookmark |
| [x] | Library > bookmark folder | New Folder Inside, Remove Folder |
| [x] | Library > Media item | Copy |
| [x] | Library > Media tab | Turn Off Media |
| [x] | Library > routing rule | Edit Route, Move Up, Move Down, Delete Route |
| [x] | Library > selected downloads | The queue names |
| [x] | Back / Forward history | Every entry (site icons would fit) |
| [x] | Site panel > `…` | Clear cookies and site data…, Manage Extensions, Add Extensions, All Site Settings |
| [x] | Site panel > `+` | Firefox Add-ons, Chrome Web Store |
| [x] | Site panel > extension | Pin to Toolbar, Move Up, Move Down, Manage Extension, Remove Extension, Report Extension |

The site panel's menus are drawn by their own card (`site_panel.rs:1902`), whose rows have no icon field at all, so
that one needs the field first. Comments in `history.rs:563`, `library_media.rs:422` and `shell_layout.rs:176` still
say their rows leave icons out on purpose; that is the rule from before 2026-12-10.

### Submenus: allowed by the rule at first, then fixed

The audit left these alone, because the rule then allowed a submenu's group to have no icons. The user wants them on
every row, so the rule changed the same day (IconGuide.md, "Menus").

| | Menu | Rows |
| --- | --- | --- |
| [x] | App menu > Bookmarks | Both rows. Bookmark Current Tab had an icon in the context menus' table, which the app menu never read |
| [x] | App menu > History | Clear Recent History…, No recently closed windows, Reopen All Windows |
| [x] | App menu > More Tools, Help and Report | Every row |
| [x] | App menu > Developer | Every row, and its six submenus |
| [x] | Sidebar > Compact Mode | Every row; a check stood in the icon's place on the rows that are on |
| [x] | Tab | Ask, Move to Folder, Move to Space, Move Tab, Send Tab to Device |
| [x] | Page | Ask with its languages, targets and tones; Send to Device; the spelling Languages |
| [x] | Library | Clear history, Move to Queue |
| [x] | Site panel > extension | The extension's own rows and the site access choices |
| [x] | Web chat > account | The accounts, Same as regular browsing |

### Why the tests didn't catch them, and what does now

`every_menu_item_has_an_icon` (`context_menu.rs`) built only the app, tab, folder, space and page menus, each in a plain
state, and the test for commands (`stub/devtools.rs`) only the app menu and one page menu.

Both now go through `every_menu()` in `Libraries/BrowserCore/src/menu_samples.rs`: every menu the core builds, in every
state that changes its rows (several tabs, a split tab, a folder in a folder, a misspelled word with and without guesses,
a link to a highlight, "All" picked in Ask, every kind of download, …). **A menu that is added goes in there.** Three
tests use it:

- `every_menu_item_has_an_icon`: every row, in submenus too. It asks the table the menus themselves draw from
  (`row_icon.rs`); while the app menu had its own way, a row could pass here and show nothing.
- `every_menu_icon_is_drawn`: the icon's name is one the set has.
- `every_menu_row_runs_a_known_command`: a name nobody knows, a bad argument or an enabled row with no command fails.

The site panel's own menus (`site_panel.rs`) are not in the list: they are not `ResolvedMenuItem`s.

## 4. The map: every menu

Every row of these has an icon, in submenus too, and runs a real command. "Clicked" names what was tried in the running
app after the fixes; the rest is covered by the tests above.

| Menu | Opened from | Built by | Clicked |
| --- | --- | --- | --- |
| App menu | Toolbar | `menus.rs` `build_app_menu` | |
| Create New (`+`) | Sidebar | `menus.rs` `builtin_create_new_menu_items` | |
| Tab | Sidebar, essentials, split group, library, page tab | `menus.rs` `build_tab_context_menu` | Close Other Tabs, Move to Folder, Add Route |
| Several tabs | Sidebar selection | `menus.rs` `build_tab_context_menu_for_tabs` | Close 4 Tabs |
| Folder | Sidebar | `menus.rs` `build_folder_context_menu` | New Tab, New Subfolder |
| Space | Sidebar | `menus.rs` `build_space_context_menu` | |
| Sidebar empty area | Sidebar | `shell_layout.rs` `build_sidebar_context_menu` | Opened |
| Page, link, image, media, selection, text field | Page | `menus.rs` `build_page_context_menu` | Copy Image, Open Image; the link's words arrive |
| Extension's own rows on a page | Page | `menus/mod.rs` | |
| Extension button | Toolbar, sidebar | `modules.rs` `build_extension_context_menu` | |
| Extension `…` popup | Extensions menu | `extensions_menu.rs` | |
| Back / Forward history | Right click on the button; `m` in Toolbar mode | `history.rs` `build_history_steps_menu` | Opened |
| Library: History row | Library | `history.rs` `build_history_row_context_menu` | Forget About This Site… |
| Library: History tab | Library rail | `history.rs` `build_history_tab_context_menu` | Clear history > Everything |
| Library: bookmark | Library | `bookmarks.rs` `build_bookmark_context_menu` | |
| Library: bookmark folder | Library | `bookmarks.rs` `build_bookmark_folder_context_menu` | New Folder Inside |
| Library: download | Library | `downloads.rs` `build_download_context_menu_with_queues` | |
| Library: Downloads tab | Library rail | `downloads.rs` `build_downloads_tab_context_menu` | |
| Library: selected downloads | Library | `downloads.rs` `build_queue_picker_menu` | |
| Library: "from page" links | Link grabber | `sections/grabber.rs` | |
| Library: Media item | Library, preview | `library_media.rs` `build_media_context_menu` | Open, Show in Folder, Copy |
| Library: Media tab | Library rail | `library_media.rs` `build_media_tab_context_menu` | |
| Library: space card | Library | `space_routing.rs` `build_library_space_menu` | Delete Space… |
| Library: routing rule | Right click; Vim `m` | `space_routing.rs` `build_route_context_menu` | Opened, and the form's Save |
| Site panel: `…`, `+`, extension | Address bar | `site_panel.rs` | `…` and `+` opened |

Also checked: every one of the 116 view requests has a handler in the window, and the tab, extension, sync and agent
adapters implement every method of their engine traits. The download adapter leaves two at their defaults
(`open_file`, `reveal_in_folder`), and those defaults do the real work.

## 5. What was done

- **Several selected tabs:** the menu acts on all of them, and its rows say how many (`Close 4 Tabs`). A name, and a
  route, are given to one tab at a time, so those two rows are left out. Ctrl+click selects only the tabs clicked: the
  active tab counts when it was clicked too, and then has a ring. Each half of a split view is selected on its own, the
  same way, and Shift+click and Select All take the tabs in the order the sidebar draws them. Send to Device takes web
  pages only, and says so (`Send 4 of 5 Tabs to Device`). These rows show no keys, since the keys act on the active tab.
- **Closing other tabs:** one row, Close Other Tabs, in place of the Close Multiple Tabs submenu. It keeps the clicked
  tab (or the selected ones), whichever tab is current.
- **Asks first** (`ui/confirm.rs`, `stub/confirm.rs`): Clear history, Forget About This Site…, and Delete Space… when
  the space has tabs. Deleting a space moves its tabs to the nearest one, as before; the question says which.
- **Forget About This Site** forgets every page of the site and its cookies and saved data.
- **Copy Image** copies the picture; **a link's words** come from the page (`AutomationRequest::LinkText`) once the menu
  is open.
- **Media** lists the real files of Downloads, Documents, Pictures and Videos (`library_media_folders`); Open, Show in
  Folder and Copy act on the file.
- **Back / Forward and routing rules:** their menus opened by key only; a right click opens them too.

Found while clicking through, and fixed as well:

- A menu stopped at 520px and hid Close Tab behind a scroll arrow in a window with room for it. It takes the window's
  height now, and scrolls only when that is too short.
- Clicking a row with a submenu closed the submenu the pointer had just opened.
- The route form's Save button was pushed off the panel, and its field drew the address too high.
- "Split N Tabs" without the current tab left the old page on screen, as if nothing had happened.
- "Disabled" was listed twice under Spoof User Agent; `no_menu_has_the_same_row_twice` (`stub/devtools.rs`) now fails
  for a row a menu has twice.
