# D3: Managing downloads

After D1. The biggest UI phase. It can be split into two parallel runs: D3a (adding, list, properties, categories,
finish actions) and D3b (queues, scheduler, quota, wake). D3b owns `downloads/queues.rs`, `downloads/scheduler.rs` and
the Queues panel. D3a owns the rest. Shared files (`commands.rs`, `events.rs`, `model.rs`) only get additions.

## Read

MDM: `docs/adding-downloads.md`, `docs/download-list.md`, `docs/queues-and-scheduler.md`, `docs/options.md` "General",
"File types", "Save to", "Downloads", "Sounds", `docs/keyboard-shortcuts.md`, `docs/guide-*.md`,
`docs/connections-and-speed.md` "Where the server is", "When a download finishes", "Speed Limiter". Plan: the
"Managing downloads" rows, and the server location and mark of the web rows.

## Build (core)

- Add with Download File Info: probe first, then show name, size, type, category, folder, server; start now, later,
  or into a queue. Duplicate address handling (ask, number, resume existing, open existing).
- Batch pattern parser (`[001-120]`, `[a-z]`, step, padding, several ranges) with tests. Link lists from text, file,
  clipboard; a clipboard watcher (setting, off by default) that offers links of watched types.
- Categories: built-in by extension (Compressed, Documents, Music, Programs, Video, Images, Other) and user ones, each
  with extensions and a folder; the save-to rule picks the folder by category. Filters by status, category, queue,
  time, type; search across name, URL, description.
- Properties, move and rename (deferred until finished when running), delete entry or entry and file (trash where the
  system has one), delete all completed, redownload.
- Queues: any number; each with N at once, its order, start and stop; the main queue and "download later".
- Scheduler: per queue start time, stop time, days, once or daily, retry failed N times, when done: nothing, notify,
  sound, quit Zendia, sleep, hibernate, shut down (with a 30 s cancellable warning). Wake the computer to run a queue
  (Linux: `rtcwake` via a systemd timer with `WakeSystem=`, or tell the person what it needs; Windows Task Scheduler
  with wake; macOS `pmset schedule`). The scheduler runs in the core on a timer and survives restarts.
- Quota: no more than N MB every H hours, per queue.
- Finish actions per download and as defaults: notify, sound, open, open folder, test archive and extract (D4
  hooks), run a command (with the path as an argument, never through a shell), add to Media.
- Notifications held while a full-screen app is in front (Freya window full screen, or the system says so) and shown
  after.
- Progress on the taskbar and dock (Unity LauncherEntry D-Bus on Linux, `ITaskbarList3` on Windows, dock tile badge on
  macOS), a thin native seam in the UI process.
- Import and export: addresses to and from a text file; import other managers' exports (plain lists, `.ef2`).
- Server location: the answering IP from the engine, its country from DB-IP Lite (ship the data under
  `Zendia/Base/res/geo/`), shown with a flag (bundle flag-icons).
- Mark of the web on finished files (Windows Zone.Identifier ADS, macOS quarantine xattr, Linux
  `user.xdg.origin.url`/`user.xdg.referrer.url`).
- Every action a command with a keyboard shortcut in `standard.toml` where it makes sense, and `vim.toml` entries.

## UI

- Library Downloads section: categories and queues in the filter popover (it exists, extend it with motion), multi-select
  (click, Shift, Ctrl, keyboard), bulk actions bar that slides up, columns of info on hover or expanded rows, server flag,
  preview of a selected finished file (image, video frame, ZIP contents from D4, file info).
- Add download dialog (URL, then the info step morphing into place when the probe answers; batch and list modes as tabs).
- Properties sheet, Move/Rename, Verify checksum sheet.
- Queues and Scheduler panel (a library section or a side panel; pick what fits the library nav and say why).
- Settings pages: General downloads, File types and categories, Save to, Notifications and sounds, Speed limiter.
- Toasts for started (if the library is closed), finished, failed, and held ones released.
- Drag links onto the window or the Downloads panel to add; drag finished rows out as files (the vendored
  `freya-winit` has drag and drop for files; check what it supports for dragging out and report).

## Check

Unit tests for the batch parser, categories, scheduler time math (DST, days), quota windows, duplicate rules. Real
window: every surface and state, a queue started by the scheduler at a time one minute ahead, the quota stopping a
queue, a finished download notification held during full screen. Screenshots and a short screen recording (a series of
frames) of the add dialog motion.
