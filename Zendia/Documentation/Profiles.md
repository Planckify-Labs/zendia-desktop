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

- **One step to make one.** A name and Enter, or one press on a suggestion. The symbol and the colour come from the name
  (`profiles/look.rs`); the mark opens the choice of both. Without a name it is "Profile 2". A name that is taken opens
  the profile that has it.
- **The mark is the profile, the glass is the space.** A profile's colour is only on its mark. Its first space starts in
  that colour, and is changed like any other space's.
- **The default** is the first profile until somebody chooses another. Using one, or picking one at startup, doesn't
  change it. Deleting it makes the oldest one left the default.
- **Ask at startup** is off until it is turned on, also when a second profile is made. The default is ready for Enter,
  the arrows and h, j, k and l move, and Escape opens nothing.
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

## Which profile a start opens

| Start | Opens |
| --- | --- |
| `--profile NAME`, `--profile-path DIR` | That one |
| `-P`, `--profile-manager` (the launcher's "Pick a Profile") | The picker |
| A link while some profile is open | The window used last. It never asks |
| Anything else while asking is off | The default |
| Anything else while asking is on | The picker when nothing is open, or else the profile used last |
| A restart after an update or a crash | The same profile. It never asks |

"Used last" is the time of the file `last-used` in each profile, which its window touches when it comes to the front.

## Vim mode

In vim mode the window's glass is in the colour of the mode, so it can't tell one profile from another. The mark does,
and whoever arrives at a window from another profile's sees whose it is beside the mascot for two seconds.

Settings → Vim Mode → "Window colour in Vim mode" (`vim.window_colour`, `window_colour=` in `vim.conf`) lets the glass
keep the space's colour instead. The mascot shows the mode either way. While the colour of a space is being picked, the
window shows that colour whatever the setting says.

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

- `cargo run --bin zendia-gallery -- --section profiles`. Its profiles are real ones in a temporary folder.
- `ZENDIA_PROFILES_CONFIG_DIR` and `ZENDIA_PROFILES_DATA_DIR` move the list and the profiles. Set both, or a throwaway
  `HOME` with `XDG_CONFIG_HOME` and `XDG_DATA_HOME`: installed copies of Zendia share the usual ones.
