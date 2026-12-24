# Profiles

A profile is a completely separate browser: its own windows, spaces, tabs, history, bookmarks, logins, extensions and
settings. A space is not: it sorts the tabs of one browser. So a new profile is made in the main menu, beside New Window
and New Private Window, and never where spaces are made. It shares nothing until somebody asks for a copy. Only the
choice of a search engine comes along by itself.

## What people see

| Place | What is there |
| --- | --- |
| Main menu (•••) | New Profile, which turns the menu into the naming card. Profiles too, once there are two |
| Sidebar head | The profile's round mark, once there are two. It opens the Profiles panel |
| Command bar | "new profile work" makes one, "Switch to Work" goes to one. A name that is taken only offers the switch |
| Settings → General | Ask at startup, and which profile is the default, once there are two |
| Before the first window | "Pick a profile", or "Open bakery.example in" for a link, if Zendia is to ask |
| A new profile's first tab | Its mark and name, the address field, what can be copied, and the tour |
| Every other empty tab | Its mark in the logo's bowl, a greeting and the address field, also with a single profile |

- **One step to make one.** A name and Enter, or one press on a suggestion. The avatar and the colour come with the name
  (`profiles/look.rs`); the mark opens the choice of both. Without a name it is "Profile 2". A name that is taken opens
  the profile that has it.
- **Avatars** are characters of eight by eight pixels, twelve with six faces each (`profiles/avatar.rs`), such as
  `frog-winking`. They are worked out from their names whenever they are drawn, so there are no pictures to store. Two
  profiles get different characters while there are any left, as an outline is easier to remember than a pattern. Only
  the first letter of the name counts, so the avatar holds still while the rest is typed, and a new name keeps it. The
  picker offers five and "Other avatars", and symbols or the name's letter instead. Profiles that had the letter from
  before there were avatars get one; a symbol stays.
- **The colour picked last is the window's.** A new profile's window opens in the profile's colour. Picking another for the
  profile colours its mark and the space somebody is in, at once. Picking one for the space colours only that space, and
  the mark stays: it tells the profile, whatever the spaces look like. Other spaces, the texture and light or dark are
  never touched. Picked in another profile's window or before Zendia starts, it waits in `picked-colour` in the profile's
  folder until that window comes to the front.
- **The default** is the first profile until somebody chooses another. Using one, or picking one at startup, doesn't
  change it. Deleting it makes the oldest one left the default.
- **Ask at startup** is off until it is turned on, also when a second profile is made. The default is ready for Enter,
  the arrows and h, j, k and l move, and Escape opens nothing.
- **The picker is one tile of glass** (`ui/profiles/startup.rs`, `startup_stage.rs`), after the Windows setup: no title
  bar, and the profile that Enter opens is the disc over the logo's bowl, which has its colour. Pointing at another one
  puts that there; a pointer that rests where the window opens doesn't. Whichever is pressed sinks into the bowl and
  opens, at once with reduced motion. The desktop rounds the window where it does that (Hyprland, Windows); elsewhere
  Zendia does. The bowl is `ui/liquid_glass/bowl.rs`, which the setup draws too.
- **Copying** (`profiles/copy.rs`): settings, extensions, bookmarks and passwords, each by itself, from the profile the
  new one was made from. What that one has none of isn't offered. They are copies: neither profile hears of the other's
  changes. Copied extensions start unpinned, and an extension loaded from a folder stays behind.
- **The search engine** is the one of the profile the new one was made from, as it is at that moment. The welcome asks
  for it, and a new profile doesn't show that. It's Google where nobody chose. One that somebody added comes along with
  its keyword. From then on each profile has its own, saved in the engine's settings (`searchEngine` in
  `Settings.json`).
- **The first tab** goes away for good when a page is opened. The welcome of the very first start isn't shown again: it
  is behind "Show me around".
- **Deleting** asks first, closes the profile's window and removes its folder. In a folder somebody chose with
  `--profile-path`, only what a browser put there is removed. A profile can't delete itself, and the last one stays.

## The empty tab

`ui/profiles/home_tab.rs`: the avatar in the bowl of Zendia's logo, "Good morning", and one search field. Nothing else is on
it on purpose: open tabs, pinned sites and history are in the sidebar and in the address bar already, and people open a
browser to browse. It never asks for anything, a name least of all.

- **The bowl** is the logo's (`bowl_picture`, which the picker before the first window has too), in the profile's colour.
  The avatar sinks into it when the tab opens, no deeper than its face stays clear of the glass.

- **All of it is in the middle** of the page, up and down too. The results of the address bar count as part of it: as they
  open, everything glides up until it is in the middle with them. When they get fewer it waits until they have stayed so
  for a moment, or the bar would move under every letter. Where there's no room for all the results, the bar opens where it
  always does; the field goes away for it all the same, and the rest stays as it is.
- **The avatar looks at the pointer**, and down at the address bar while somebody types. It blinks when the tab opens and
  when it is pressed, and otherwise holds still. One that sleeps or wears sunglasses, a symbol or a letter doesn't look
  round, and nothing does with reduced motion.
- **The field is a button**, of the same glass as the sidebar's address field. The address bar opens in its place
  (`floating_bar_over_field`), whichever way it's opened, so there is one search with one set of results. Where they'd have
  no room, or another pane of a split is in front, it opens where it always does.
- **Pressing the avatar** lifts it out of the bowl and opens the choice of it and of the colour. Escape, or a press
  beside it, closes that.
- **There is one.** A new tab goes to the empty one its space already has (`unused_empty_tab`). Panes of a split, tabs opened
  beside a certain one, and private windows still get their own.
- **It shows** without a tab and on `about:newtab`, which a new pane of a split opens too. Private windows and a new
  profile's first tab have their own, and `about:blank` stays bare, as sites open those. An engine setting that
  has a blank page for new tabs counts as `about:newtab` (`settings::new_tab_url`). Onboarding ends over the empty tab with a
  search field of its own, so this waits until that is closed.

## Which profile a start opens

| Start | Opens |
| --- | --- |
| `--profile NAME`, `--profile-path DIR` | That one |
| `-P`, `--profile-manager` (the launcher's "Pick a Profile") | The picker |
| A link while some profile is open | The window used last. It never asks |
| Anything else while asking is off | The default |
| Anything else while asking is on | The picker when nothing is open, or else the profile used last |
| A restart after an update or a crash | The same profile. It never asks |

A folder given with `--profile-path` that isn't in the list stays out of it. It has an avatar all the same, which goes with
the folder's name, and one that's picked is kept in it (`profile-look.json`).

"Used last" is the time of the file `last-used` in each profile, which its window touches when it comes to the front.

## Arriving at a window

Whoever arrives at a window from another profile's sees whose it is at the top of the page, in the middle, for two
seconds (`ui/profiles/arrival.rs`), with vim mode on or off: profiles may share a colour, so the window's doesn't tell.
It says so once for each arrival, always in that place: scrolling doesn't bring it back, and it doesn't follow the
mascot. Between windows of one profile, with a single profile, and in fullscreen it says nothing.

## Vim mode

In vim mode the window's glass is in the colour of the mode, so it can't tell one profile from another. The mark does.

Settings → Vim Mode → "Window colour in Vim mode" (`vim.window_colour`, `window_colour=` in `vim.conf`) lets the glass
keep the space's colour instead. The mascot shows the mode either way. While the colour of the space or of its profile is
being picked, the window shows that colour whatever the setting says. An amber tile under the colours warns that vim mode
hides it, and "Keep my colour" changes the setting there (`ui/vim/colour_warning.rs`).

## How it works

- `profiles.json` in the configuration folder lists the profiles with their looks, the default and whether to ask. Every
  change reads it again under a lock (`ProfilesRegistry::update`), as each profile's browser is a process of its own.
- A profile's folder has `zendia/` for our files and `engine/` for the engine's.
- `UI/Freya/src/profile_windows.rs` goes to a profile: it starts Zendia with `--profile-path`. If that profile is open,
  the new process hands over the address `https://zendia.invalid/show?token=…` and ends, and the open window comes to
  the front. On Wayland that takes an activation token from the window that was pressed (`wayland_dnd/activation.rs` in
  our freya-winit).
- The picker runs before the browser. A process has one event loop, so Zendia starts itself again with the chosen
  profile.
- `new-profile.json` in a profile's folder says that it is new, and from which one it was made.

## Trying it

- `cargo run --bin zendia-gallery -- --section profiles`, with `--state home-tab` for the empty tab. Its profiles are real ones in a temporary folder.
- `ZENDIA_PROFILES_CONFIG_DIR` and `ZENDIA_PROFILES_DATA_DIR` move the list and the profiles. Set both, or a throwaway
  `HOME` with `XDG_CONFIG_HOME` and `XDG_DATA_HOME`: installed copies of Zendia share the usual ones.
