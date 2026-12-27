# Liquid glass across the UI

Since 2026-12-06 every surface of Zendia's UI is liquid glass, with glass's motion. This document says what is glass,
which building block makes it, and the rules a new surface follows. The material itself is in `LiquidGlassPort.md`,
its motion in `LiquidGlassMotion.md`, and the reasons behind the rules in `LiquidGlassResearch.md`.

The main window stays glass over the desktop everywhere, as it already was (`LiquidGlassPort.md`, "In the
browser"), including the sidebar and tab list that the research would have left plain: the user decided so.

## Building blocks (`ui/kit/liquid.rs`, `ui/kit/selection_plate.rs`)

| Block | What it is | Use it for |
| --- | --- | --- |
| `surface_glass(radius)` | Regular glass, fixed corners, *elevated* (a floating surface's shadow floor, so its edge reads over a white page) and *not flipping* (its content keeps the theme's colours) | Every menu, popover, panel, dialog, toast, card that floats |
| `.elevated(false)` on it | The same glass without the floating shadow | Glass inside the chrome: the toolbar's URL field, the active tab's plate, sidebar cards, pills |
| `chip_glass()` | Small Default glass that flips light and dark with what's behind it | Floating glass whose content is `GlassText` / `GlassIcon` |
| `use_liquid_press(enabled)` + `.attach(rect, Some(feedback))` + `.lift(corners)` | A control's press as glass answers one: it lifts into glass while held (lit under the pointer, grows up to 16%, stretches along a drag), and springs back past rest | Every clickable control: icon buttons, toolbar buttons, chips, pills, rows |
| `SelectionPlate::new(Some((top, height)), colour)` | A highlight that glides from row to row on glass's selection spring, stretching with its speed | Menus and lists with a highlighted row |
| `PopupPresence` | Popups grow out of where they were opened on `MORPH_OPEN` (bounce 0.15) and go back on `MORPH_CLOSE`; the glass in them materializes with them through `GlassPresence` | Every popup (it is the default) |
| `use_interactive_feedback` | Hover and press colours; its `scale()` now runs on glass's press and release springs | Anything that had it; unchanged API |
| `KitSwitch`, `KitSlider` | The glass switch (the thumb swells into a clear lens while held, can be dragged, springs across with a bounce and a gel stretch) and glisse's slider (the thumb lifts into a lens over the magnified track, rubber-bands, glides after a throw) | Every switch and slider |

What the material gained for this (`ui/liquid_glass/glass.rs`):

- `GlassPresence` (`use_provide_glass_presence`, `use_inherited_presence`): glass inside something that comes and goes
  materializes with it. **Never fade a glass's parent with `opacity`**: Freya draws a faded element into a layer of
  its own, where the backdrop filter finds nothing to frost. Use `.presence(t)` on the glass instead, as the
  helpers do.
- `Glass::pressed_by(press)`: the control owns the pointer and moves itself; the glass only lights and flexes.
- `Glass::presence(f32)`, `Glass::flips(bool)`, `Glass::elevated(bool)`.
- `InsideGlass` / `use_inside_glass()`: a control can tell it stands on glass. The neutral `Pill` is glass on its own
  and a fill inside glass (never glass on glass).
- Large glass that keeps its scheme over content of the other brightness (a light menu over a black page) thickens
  its tint so what's on it keeps its contrast; Clear glass dims instead.
- `Glass::frosts_ui(true)`: glass laid over the window's own glass (a context submenu opened back over its menu when
  there is no room beside it) frosts what the window drew under it through its backdrop filter, without rim
  refraction, instead of the picture behind the window. That picture does not hold the menu, whose rows would read
  sharp through the tint (found 2026-12-11). Each context menu level also sits 64 layers above the one it opened
  from (`MENU_LEVEL_LAYER_STEP`), or the menu's rows would paint over the submenu (paint order is depth).

### Freya traps met here

- **Paint order is depth.** A glass face is drawn four levels below the element that holds it, so glass laid
  *under* a control's content goes in a wrapper at `UNDER_CONTENT` (`Layer::Relative(-5)`), which puts the face at
  the control's own background layer. Without it the glass covered the active tab's title and a pressed button's
  icon.
- **One handler per event.** `LiquidPress::attach` sets pointer down, global move and global up; the control's size
  is measured by `lift`'s own `on_sized`, so controls keep theirs (toolbar anchors, menu anchors).
- **Absolute children don't take part in `spacing`**, so the lift layer doesn't move a control's content.

## Tuning after the first live look (2026-12-06, the user's feedback)

- **Like the main window, not a white card.** Floating glass keeps 45% of its variant's tint (`SURFACE_CLARITY`)
  and frosts at 10px, so at the default transparency it is a light wash of about the window's 0.45, showing the
  colours behind it. Over content of the opposite brightness, even if only a part of it is, its tint rises only to 0.66
  (0.76 for dark glass), enough for its text.
- **It bends at the rim.** glisse stops bending glass above 80,000 px² (a browser guard), so menus, panels and the
  URL bar only frosted. They now bend too, and large frosted glass draws a *rim band*: within its bevel (at most
  36px) the lens bends a barely softened backdrop, fading through a soft mask into the frosted body, so what's
  behind is refracted and sharp at the edge (`paint_backdrop_filtered`, `rim_band_mask`).
- **Sheets that cover text** (the agent's Instructions) keep a full tint and a 22px frost: they must hide what's
  under them.
- **Colours.** Zendia's primary is the Normal mode's green (`#c3e88d`, deepened to `#3d7a1f` on light pages), the
  secondary the Explorer mode's orange (`#ffc777` / `#9a6410`): the theme's `accent` and `accent-secondary` roles,
  palette `primary`, `secondary`, `on-primary`. The theme's mode roles, the About ring, onboarding's mode colours and
  the Vim hint labels follow the mascot's mapping (Normal green, Insert pink, Explorer orange, Toolbar blue). Pink
  stays only as Insert's colour and in content.
- **`PressLift`** (`ui/kit/liquid.rs`): the press lift as a child component, for controls built in loops; a
  transparent layer over the control takes the press and the glass is drawn under its content. `full_box(padding)`:
  Freya lays absolute children inside the parent's padding, so every lift and plate reaches back out by it (the
  active tab's plate was inset before).
- **Library**: keeps its original layout (no glass cards around the body or the rail: the user found them wrong).
  The selected rail tile is marked by one lens of glass that glides between tiles (`SelectionPlate::glass`), and
  every row, rail tile and footer button lifts when pressed.
- The site panel's ≡ menu and the identity popup were missed by the first pass (no shadow to find them by); both are
  glass now, the menu with the gliding highlight. The folder header draws the set's filled `folder`, its layers
  animating open, instead of an inline outline drawing.

## Every popup moves (2026-12-06, the user's feedback: menus "just jump")

- **Opening:** `surface_glass` pops in when it's mounted (`Glass::pops_in`): it materializes while growing from 90%
  on `MORPH_OPEN`, a little past full size and back. Glass inside a `PopupPresence` moves with the popup instead.
- **Closing:** a popup mounted only while open stays mounted, inert, while its glass dematerializes:
  `use_last_some` (context menu, `<select>` dropdown) or `use_glass_linger(open)` (sidebar popovers, folder popup,
  the space form's profile menu), with `.shown(open)` on the glass. The site panel's ≡ menu goes through
  `PopupPresence`. Nothing fades a whole overlay with `opacity` any more.
- **Context menu icons:** items show the set's icon for their command (`menu_item_icon`): new tab, window, private
  window, copy link/image, download, save, split, Glance, screenshot, page source, back, forward, reload, video,
  full screen, picture in picture, translate. The edit group (cut, copy, paste, select all) stays without, as the
  icon guide's section 5 says; so do Inspect Element and Report Website Issue (no interface meaning fits).

## Sizing the press glass (2026-12-06, a bug the user hit)

An absolute child of an auto-sized parent is laid out against the parent's *available* space, not its size, so a
lift glass sized by percent or by `ctx.parent` stretched down the rest of a list when an auto-height row was pressed.
Now the glass is sized from a measurement:
- `LiquidPress::attach` measures the control itself (keeping any size handler it had, through
  `freya_core`'s handler map) and `lift_in` sizes the glass in px.
- `PressWrap` wraps an auto-height row: it measures itself, takes the press as it bubbles up (buttons inside keep
  working) and draws the glass under the row. `PressLift` is only for fixed-height controls.
- Plates (`full_box`) are only used where the control's height is fixed (tab rows, essential tiles).
- **A wrapper takes over everything that places its control:** `PressWrap` carries the control's `position`,
  `layer` and `margin`, and its width and height *whatever they are* (a variable may hold a percentage), while the
  control fills it. A wrapper that left them on the control put an absolutely placed control (the panel's slide
  handle) into the flow and resolved percentages against itself; that moved the handle to the bottom of the page.
  `PressLift` is gone: every press lift is `PressWrap` or `LiquidPress`.
- Selection glass (the active tab's plate, an essential's, the Library rail's lens) is `optical`: it keeps its own
  faint tint, since the transparency setting, which thickens surfaces, turned it into a grey slab.

## Two more layout traps (2026-12-06)

- **Glass's outer edge takes no room.** The darkened edge and Clear glass's local dimming used to be an extra element
  sized from the glass's measured size; on glass sized by its content that element widened the glass a little every
  frame. They are shadows of the glass's face now (Freya draws shadows outside an element without laying them out).
- **A right-anchored popup isn't wrapped in `PopupPresence::inline`**: once its spring settled, it was placed against
  the wrong edge (the Agents panel's new-agent menu showed up off to the left first). Such a popup moves with its
  glass instead (`pops_in`, `use_glass_linger`, `.shown(open)`). Every other inline popup is left-anchored.
- **The main window looks the same focused or not**: with window glass, "grey out inactive windows" no longer
  replaces the space's or the vim mode's colour, and the window's glass, rim and sheen don't change on focus loss
  (the user's choice).

## What is glass now

| Area | Surfaces |
| --- | --- |
| Menus | App menu, context menus (every level, with the gliding highlight), extensions menu and its row menu, `<select>` popup (gliding highlight), web chat accounts menu, sidebar popovers and overflow, folder popup |
| Address bar | The floating URL bar and command palette (gliding highlight in the results), site panel and its remove dialog, bookmark panel (accent lens gliding in its folder tree, tree and spaces list opening on the morph springs, location menu popping in with a gliding highlight), clear-data dialog, the toolbar's URL field (glisse's field glass, lightening on hover and focus, focus ring kept) |
| Bookmarks | The library's bookmark manager (`Bookmarks.md`): gliding lens on the folder shown, rows that lift and glide to new places, a dragged bookmark carried as glass with a drop line or an accent lens on the folder under it, the glass editor popover, Undo toasts |
| Vim | Which-key (materializes with its entrance), pickers, typed-keys pill, window-mode pane chips, region picker banner |
| Page | Find bar, split pane chips and the tab handle nub, hovered-link status, Glance's buttons, the download box, the video download button (Clear glass over dark video, Regular over light) and its quality menu, the screenshot tool (below) |
| Chrome | Toasts (tinted with Zen's toast colour so their white text reads in both themes), tooltips (small glass that flips, materializing instead of fading), the compact sidebar sliding over the page, the floating window controls, the dock pills, scroll-to-active pill, sidebar media card, notification card, tab drag ghost and hover preview, the active tab's plate (materializes on the new tab, dissolves on the old) |
| Panels | Every side panel (agent, agents, web chat) springs in on `MORPH_OPEN` as glass; the agent's model card and submenu, agent and permission pickers, dictation consent and listening cards, follow button, agents roster card |
| Windows | Settings and Page Info are glass windows over the desktop like the main window: the sidebar is the window's glass, the content a whiter frost pane, with the window's rim and sheen |
| Dialogs | About, share confirm and receive, space creation and its pickers, gradient editor, extension popup, library media preview, space routing and spaces pickers, download dialogs and popovers (`GlassPanel`) |
| Onboarding | Everything on its stage: the drop, and what parts from it, is one piece of field glass ([Onboarding.md](Onboarding.md)) |
| Controls | Every icon button, toolbar button, chip, pill, checkbox and row lifts into glass when pressed; switches and sliders are glass controls |

Icons: empty states and large file-type icons are duotone (`IconGuide.md` section 3); everything small stays mono.

Content stays content: confirmation cards inside panels, settings cards, the agent conversation and web pages are
not glass (glass never sits on glass, and content is never glass).

## The screenshot tool and fill colours (2026-12-06, the user's feedback)

- **Screenshot tool** (`ui/page/screenshot.rs`): the Firefox port's flat `#2b2a33` boxes and cyan button are gone.
  Selecting: the page dims, what to do sits on a `surface_glass` card with Cancel, and "Save visible" / "Save full
  page" are tiles on a glass panel at the top right. A region: its size in a glass chip, ✕ / Copy / Download on a
  glass capsule bar under it. A preview: a full-tint, 22px-frost sheet (as the agent's Instructions) covers the page,
  and the shot sits on it with 14px corners, a hairline and a shadow, headed by "Screenshot", the page title and the
  size; a full-page shot scrolls inside the rounded frame under a scrollbar that floats over its edge. Its buttons
  (`ShotButton`, `ShotTile`) are capsules that lift into glass when pressed; Download is the theme's accent. On the
  sheet they stand straight on the glass (never glass on glass). **Trap:** glass paints over its siblings, so
  whatever shows on a sheet is the glass's child, not a sibling after it.
- **It moves in and out** (`SHOT_IN` 220ms, `SHOT_OUT` 240ms): every glass piece materializes and dematerializes
  through `.presence(t)`, its wrapper settling from 94%; the dim, outlines and handles fade (none of them hold glass).
  Esc, Cancel, ✕, and the end of Copy or Download all go through one `close` that keeps the session until the motion
  has played (`ScreenshotTool::closing`; `open` clears it, so reopening mid-close keeps the new session).
- **Its buttons keep their press glass in their own capsule** (clipped): a pressed button grows up to 16% and follows
  the pointer, and in a bar of buttons 6px apart it ran into the next one. Pressed, a plain button's own tint fades so
  only the glass shows.
- **Trap: `spawn` belongs to the component whose handler runs.** The capture wait was spawned from the "Save visible"
  tile's press; the tile unmounts the moment capturing starts, which cancelled the wait and left the spinner up for
  good. Work that outlives the control goes through `spawn_in_scope(.., scope)` with the owner's `current_scope_id()`.
- **Fills take vivid colours** (`fill_roles` in `ui/theme/mod.rs`): the light scheme deepens the palette so text in
  it stays legible, which turned small filled marks olive, brown and murky green. The window controls' dots and the
  Slide panels' sticks take the dark scheme's tones in both schemes, pulled 15% toward the light ones on light.
  Sticks keep their panel's colour at full strength (an agent's own colour as it is) with a glow of it and a hairline
  rim, light on dark glass and dark on light; a running agent's pulse dips only to half.

## Side panel headers (2026-12-16, regrouped 2026-12-23)

The agent, Agents and web chat panels share one header button, `PanelHeaderButton` (`ui/panels/mod.rs`): a 26px
circle, muted ink at rest, a soft wash under the pointer, the press lift, green when its popover is open. Buttons that
belong together sit in one capsule (`panel_header_group`, 32px); `.alone(size)` gives a button a disc of its own, for
Close and for starting something new.

There is no line under a head. What scrolls there dissolves into the glass, as the tab list's rows do: wrap the scroll
view in `SoftScroll` (`ui/liquid_glass/scroll_edge.rs`). Its edges reach 28px (`SOFT_EDGE`) and only while something
is past them, so a list at rest is whole. Whatever scrolls a thing into view has to stop `SOFT_EDGE` short of the
edge, or it lands in the fade. The web chat's page is a card instead, with the panel's own radius on its top corners
(`ResolvedDockPanel::radius`, 26 floating, 10 docked). While an agent works, a light glides along under its head
(`WorkingHeaderBeam`), on no line.

The layout switch and the button that swaps sides (`DockLayoutControls`) are one such capsule, and the chosen layout sits under a lens of green-tinted glass that
glides between choices (`SelectionPlate::horizontal`); it turns orange while Split has fallen back. The lens and its
icon take Zendia's green from the theme as set (`fill_roles`, the deepened tone for the icon on light glass), because
inside glass the accent role is the glass's own ink. The pictures show the panel on its own side (`float-left`,
`panel-left`, `panel-beside-left` when docked left), and the side button is `swap-sides`, not an arrow that reads as
Back.

The agent panel's head has two rows: the agent's capsule (its logo, its name, and what it is doing in words, in the
agent's colour while it works), a new chat and Close; under them, where else to go and how the panel sits.

An agent panel with nothing in it yet shows `ui/agent/home.rs`: `AgentHero`, a card with the agents' logos overlapping,
a title and what they do, over control tiles that start something (`PagePrompts` for the page, `StartAgentTiles` for a
run). A floating panel's corners are 26 (`FLOAT_RADIUS`), so the tiles in it sit concentric.

## Control tiles (2026-12-22)

Every panel of downloads is laid out as Control Center is: the details of a download and of a torrent, Properties,
Download Video, Add download, Add torrent, the archive password and Click'n'Load. Each is tiles with an icon disc, a
name and the state in words, on one sheet of glass. The tiles are fills, never glass on glass.

| Block | What it is | Use it for |
| --- | --- | --- |
| `Tile` (`ui/kit/tile.rs`) | A plain rounded plate, radius 20, `TILE_GAP` apart | Grouping fields or a drawer's content |
| `ControlTile::switch(..)` | A tile that is on or off. Its disc fills with green and its icon plays once when it comes on | A choice of yes or no, in place of a labelled switch |
| `ControlTile::new(..).opens(open)` | A tile with up and down chevrons that opens a drawer (`Reveal`) under its row. `.stacked()` puts the disc over the words | Details most people never need. One drawer of a panel is open at a time |
| `IconDisc` | The disc on its own: off, on, busy (amber), danger, solid | The head of a panel |
| `PickTiles` | One of a few choices as tiles, with a green plate that glides to the chosen one | Up to about six choices with a line of detail each |
| `PickRow` | A list row with a round tick. `.partly(true)` shows a dash, `.indent(..)` starts it further in | Picking several from a long list or a tree |
| `Segmented` | Two to five words in a capsule | Switching what a panel shows |
| `FillSlider` (`ui/kit/tile_slider.rs`) | The tall slider of Control Center: it fills from below, stretches past its ends, and takes the arrow keys | A few steps of more and less |
| `RangeSlider` | A strip with two handles and marks between them | A part of something with a length |
| `RoundAction`, `CapsuleButton` | A round button with its name under it; a capsule with an icon and a detail | A panel's actions. One of them is `primary` |
| `HeightGlide` (`ui/kit/height_glide.rs`) | A box that glides to its new height when what it shows becomes something else, and its glass with it | A menu or panel that turns into another page, as the main menu does into the naming card ([Profiles.md](Profiles.md)) |
| `SteadyCenter` (`ui/kit/steady_center.rs`) | Holds a centred panel's top in place while a drawer opens, and moves it up only to stay in the window | Every centred panel with a `Reveal` in it |
| `Sheet`, `SheetHead`, `sheet_inside`, `sheet_foot` (`ui/downloads/sheet.rs`) | A panel in the window's middle: its glass, its head (disc, title, facts, close), its tiles that scroll, and its foot | Every centred panel of downloads |
| `Notice` | A disc, what is wrong or worth knowing, and the words that explain it | An answer that stands in the way |
| `Ghosts` | Empty tiles that breathe, in the layout that is coming | While something is asked for |
| `AddressList` | Numbered addresses by file name, with their site. It draws only what is seen | Any number of addresses |
| `CategoryChoices`, `FieldRow`, `WellField`, `FolderField` (`ui/downloads/fields.rs`) | The category grid, and the fields of a form in a tile | Forms |

- **Green is for on and chosen**, amber for paused or waiting, red for failed. Everything else is neutral, and the one
  main action is ink on glass (white on dark, black on light).
- **State is written**, never only coloured: "On", "Whole video", "Not checked".
- **On light glass the plates are an ink wash**: a white wash over a white page can't be seen.
- **The buttons stay put.** A panel's content scrolls when the window is short; its footer doesn't.
- **The main button is always the next step.** Add download says Check, then Download; it never sits there doing nothing.
- **A panel takes the keyboard** while it is open (`use_takes_keys`, which `use_openings` calls). Without it Enter opens
  the row behind the panel and Escape closes the library too.
- **A popover stays where it opened**, even when what is done in it moves its row.
- Siblings on one layer have no fixed paint order: what lies on a picture needs a `Layer::Relative` of its own.

## Settings (2026-12-23)

Settings are control tiles too, after the iPhone's Focus and Connectivity: `ui/settings/tiles.rs` has a page's blocks and
`ui/settings/controls.rs` the rows. The window is one sheet of glass; the list of pages is a tile on it, and so is
everything on a page.

| Block | What it is | Use it for |
| --- | --- | --- |
| `PageHead` (`section_heading`) | The card a page opens with: white discs that fan out, each a thing the page sets, then its name and one sentence. An action sits in its corner | The top of every page, once |
| `subsection_heading` + `settings_group_section` | A name over a group of tiles | Every group. Groups are 24 apart, tiles `TILE_GAP` |
| `SettingTile::new(key, icon, name).detail(..)` | One yes or no of the settings catalog as a `ControlTile`. It reads and sets the setting by its key | Any switch that has a key. Without one, `ControlTile::switch(..).detail(..)` |
| `tile_grid(width, tiles)`, `tile_row(tiles)` | Tiles two by two, or one under the other in a narrow window; tiles sharing a row | Every group of tiles |
| `PickSetting` | One of a few as tiles with an icon and a line each | A choice that changes how the page or browser works |
| `SettingsChoiceRow` | Words in a capsule (`Segmented`), or `ChoiceChip`s where they don't fit | A small choice in a card |
| `settings_card(rows)` | A tile that holds rows: `action_row`, `row_with_words`, `SettingsToggleRow::icon(..)`, `site_line`, `field_line` | Things with buttons, lists, fields |
| `state_tag(word, tone)` | A word with a dot in the state's colour; neutral ones have no dot | "On", "Current", "Failed" beside a name |
| `quiet_note(text)` | Small words with no plate | What is worth knowing about the group above |

- **A tile for a switch, a card for a list.** A page is not a column of checkboxes: `SettingsCheckboxRow` is only for
  picking things from a list, as in the print dialog.
- **The search is part of the list of pages**, and each page's row ends with its state where one word can say it.
- **Remove and Delete are red words on a plain capsule.** The capsule turns red under the pointer.
- **Narrow pages** (down to about 290 px): `PageHead` moves its action under the words, `PickSetting` becomes a list, and
  the tags of a row go under its name.
- **A surface that provides its own ink reads the theme with `use_raw_theme`.** With `use_theme` it reads that ink back on
  its next render, and Settings stayed light when the scheme was set to dark.
- A tile with a key that is not in the catalog would do nothing: `every_tile_reads_and_sets_a_setting` checks them all.

### The space colour picker

`ui/spaces/gradient_generator.rs`. A wheel in place of the dotted pad: it is painted with `color_from_pad_position`, so a
dot that is put somewhere gets the colour under it. (One made from a hex value keeps its place.) It follows the first dot's kind (a pastel page has a pastel wheel, monochrome a grey
one). Light and dark are at its left, and what can be done with the dots at its right. Under it are the ready-made colours,
the textures, and two `FillSlider`s with `.live(true)`, which change the window as they are pulled.

- The arrow keys move the first dot once the wheel was clicked or tabbed to, and a right click removes one. The mouse's wheel turns the pages of colours, and
  over the textures it sets how strong the texture is; a swipe there goes through the textures.
- Texture goes up to 100%. The old dial went round, so its full turn was none again; a slider has a top.

## Adding a surface

1. A floating surface: `surface_glass(radius)` around its content; drop its background, border and shadow; move its
   `position`, `layer`, `offset` and `scale` to a wrapper; turn its `opacity` into `.presence(..)`. Colours for what
   the same component puts on it come from `use_surface_theme()`, not `use_theme()`.
   Look at it over the sidebar too, on a real graphics card: the window is see-through there, and glass has to take the
   place of what it frosts (`BlendMode::Src`, `OverDesktop::Seen`), or that shows through it sharp.
2. Inside the chrome rather than floating: `.elevated(false)`.
3. A control: `use_liquid_press`, `.attach(..)` and `.lift(..)` first among its children.
4. A list with a highlight: a `SelectionPlate` first in the box its rows are laid out in, rows without their own
   highlight fill.
5. Check it in the gallery in both themes, over the busiest backdrop, and pressed.

## The RemainingPort pass (2026-12-09)

- **`Pressable`** (`ui/kit/pressable.rs`): a clickable built from plain rects gets the kit's feedback around it: the
  hover wash (over the control, so it shows on opaque fills too), the pressed tint and the glass press lift.
- **`use_glass_linger_list`** (`ui/kit/liquid.rs`): `use_glass_linger` for a stack (toasts, sharing cards): a leaving
  item keeps its place, flagged `false`, while its glass (`.shown(flag)`) dematerializes.
- **No hand-made hover flags** on buttons: a `use_state` set in pointer over/out jumps instead of fading and has no
  press glass; use `use_interactive_feedback` (and hand it to `attach`).
- **`MorphPopup`** (`ui/kit/morph_popup.rs`): a panel opened from a button morphs out of it and back, as the
  gallery's menu (`GlassGroup` with `out_of`, surface glass): a shape on the button grows into the panel's shape, then
  the panel lands with its content (its own glass not popping in); closing reverses it. Every address bar popup
  uses it: the site panel, translation panel, bookmark panel, password and autofill prompts, permission prompt and
  sharing popover. Its content measures itself (`on_height`) so the shape lands on the panel's real size. `GlassGroup::surface(true)` draws `surface_glass`'s material.
- **An overlay's root that is `interactive(No)` makes everything in it inert** (Freya): the sync popover's Sign in
  and the fullscreen notice's Exit button were dead. Make the root interactive while something in it is open.
- **Split view resizing** frosts every pane with its site's icon in the middle, on the morph springs (blur 26 and a
  42% wash of the surface colour; the user chose this over a lighter frost and over a clear domed-lens veil). It is a
  plain backdrop frost and tint, not glass: glass draws its rim and lens maps on the CPU for each size, and a pane being
  resized has a new size every frame (a veil made of them made the drag lag); glass whose size changes every frame for
  long is the same trap.
- **Glass sliders take Zendia's green** (the Normal mode's, deepened on light glass), not glisse's blue.
- **A row with a `Size::flex` child needs `.content(Content::Flex)`**, or Freya places its other children wrong (the
  Sync settings avatar was drawn over the button row below).

## QA (2026-12-06)

- Gallery: all 276 states screenshotted in dark and light under Xvfb before and after; no panics (the five Library
  → Spaces states that panicked before, on a duplicate sibling key, were fixed along the way). Key states compared
  side by side.
- Gestures driven with XTEST in the gallery: a held switch lifts its thumb into a lens and toggles on release; a
  dragged slider lifts into the lens over the magnified track; the context menu's highlight lands on each hovered
  row.
- The real browser (release build, isolated profile, a local test page with a colourful header, coloured cards, text
  and a black section) under Xvfb with the software renderer: URL bar, command palette, context menus over the
  header and over the black section, app menu, which-key, site panel, in light and in dark (switched through the
  palette's "Switch to Dark Mode"). Over Xvfb there is no compositor, so the window's own see-through glass shows the
  black root behind it; on Hyprland it shows the blurred desktop.
- `cargo clippy -p zendia --all-targets` clean, `cargo fmt --check` clean, icon check clean, 162 unit tests pass.

Not checked here: GPU rendering and the compositor's blur on real hardware, and frame timing with many glass
surfaces open at once (each is one backdrop filter; adaptive glass reads back its backdrop at most every 80ms).
