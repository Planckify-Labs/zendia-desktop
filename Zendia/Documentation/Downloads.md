# Downloads: the download manager port

Zendia's downloads become a full download manager. The features and the engine design come from Mister Download
Manager (MDM, github.com/anefzaoui/misterdownloadmanager), combined with yt-dlp (github.com/yt-dlp/yt-dlp). The UI is our
own, built in Freya with Zendia's look and motion. MDM's UI is never ported.

This file is the plan: the decisions, the architecture, the full feature inventory and the phases. Each phase lists
what it must deliver and how it is checked. Every MDM and yt-dlp feature is either in a phase or listed under "Not
ported" with the reason.


Where downloads go (a folder per category, playlists numbered in folders of their own): [Folders.md](Folders.md).

## Decisions

Decided by the user on 2026-12-01.

| Question | Decision |
| --- | --- |
| yt-dlp | **Managed helper**, as MDM does. Zendia installs pinned, signature-checked copies of yt-dlp, ffmpeg, a JavaScript runtime and gallery-dl, keeps them updated and drives them as child processes. yt-dlp looks pages up; our engine downloads the streams. Every yt-dlp feature is exposed. It is not ported to Rust. |
| Who owns page downloads | **The Zendia engine takes them all.** A page's download is handed to our DownloadServer with its cookies, referrer and headers through one Hub seam. Ladybird's `FileDownloader` keeps only what cannot be fetched again (see "Hand-over from the page"). |

The reference copies live outside the tree in `.dlport/ref/` (in `.git/info/exclude`): `mdm/` holds only MDM's
`docs/`, `README.md`, `ROADMAP.md` and `CHANGELOG.md`, and `yt-dlp/` the whole yt-dlp tree.

## Architecture

The design follows `Architecture.md`: the browser core owns state and commands, Freya only draws and keeps view state,
and work that touches the untrusted network runs in its own sandboxed Rust process.

```
                         ┌──────────────────── UI process ────────────────────┐
  page download ──Hub──► │ BrowserCore: downloads model, queues, scheduler,  │
  (seam: offer +         │ categories, rules, grabber, settings, commands,   │
   cookies)              │ events, persistence (profile/downloads/*.json)    │
                         │ Freya: library Downloads, dialogs, popovers, arc  │
                         └────────────┬──────────────────────┬────────────────┘
                                      │ zendia-service IPC   │
                                      ▼                      ▼
                     DownloadServer (one)           TorrentServer (one, lazy)
                     engine: HTTP(S), FTP(S),       librqbit session, RSS,
                     planner, workers, resume,      blocklists, trackers
                     limits, sites, grabber reads,
                     helper supervision ──► yt-dlp, ffmpeg, deno/node, gallery-dl, 7-Zip
                                            (children, own work folders)
```

| Part | Where | Owns |
| --- | --- | --- |
| `Libraries/DownloadEngine` (`zendia-download-engine`) | Library | One download over HTTP(S)/FTP(S): probe, segment planner, workers, part file, resume state, host limits, speed limiter, naming, checksums, disk preflight, DNS, proxy and PAC, adapter binding, TLS, cookies per download, site modules, folder and hub listings, remote ZIP, repair. Pure where it can be, no UI types. |
| `Libraries/DownloadHelpers` (`zendia-download-helpers`) | Library | Helper installs (pinned, verified, updated), process supervision, yt-dlp resolve, stream and piece downloads through the engine, parts, playlists, covers, galleries. |
| `Libraries/DownloadExtract` (`zendia-download-extract`) | Library | Safe archive extraction and tests: zip, tar, gz, xz in process; 7z and RAR through an installed 7-Zip. |
| `Libraries/DownloadProtocol` (`zendia-download-protocol`) | Library | The serde messages between the UI process and DownloadServer/TorrentServer, versioned. |
| `Libraries/DownloadLab` (`zendia-download-lab`) | Dev library and binary | An HTTP Range server and FTP/FTPS server with a request log and fault injection, plus fake sites (Drive, MediaFire, Rapidgator, LuluStream, Hugging Face, GitHub, folder trees, ZIPs), for tests and benchmarks. |
| `Services/DownloadServer` (`zendia-download-server`) | Process | Runs downloads and helpers. Sandbox: network, the download folders it is given, its state folder, and exec of the helper folder only. |
| `Services/TorrentServer` (`zendia-torrent-server`) | Process | The librqbit session. Started on first torrent. Sandbox: network, its download folders and state. |
| `BrowserCore::downloads` | Library module | The list, every download's settings, queues, scheduler, quotas, categories, file-type rules, site rules, grabber packages, RSS feeds, accounts (handles only; secrets stay in the keychain), and all `download.*` commands and events. Persists to the profile. |
| `UI/Freya/src/ui/downloads/` | View | Every new surface (see "Surfaces"). Existing library Downloads section, download arc and toolbar indicator are extended, not replaced. |

### Process rules

- The UI process never opens a socket to a download server. DownloadServer and TorrentServer never touch the window.
- A DownloadServer crash fails no download for good: the core restarts it and resumes every download that was running
  from its resume state. Same for TorrentServer.
- Secrets (debrid tokens, site passwords, archive passwords) live in the system keychain (Secret Service, Keychain,
  Credential Manager). The core reads one when a download needs it and passes it to the server for that download only.
- Helpers run as DownloadServer's children, each in its own writable work folder with TEMP pointing there. They are
  killed with their process group when DownloadServer stops.

### Hand-over from the page

Upstream's `WebContentPage::did_start_download`, `view_download_url` and the page context menu's "Save link as" create
downloads in Ladybird's `FileDownloader`. The seam (one listed in `FORK.md`, thin C++, the Hub's `HubClient`/`HubServer`
IPC):

1. Before `FileDownloader` adopts a navigation's response, the Hub sends `zendia_download_offered(view_id, url, method,
   referrer, suggested_filename, total_size, mime_type, is_private, cookie_header, user_agent, request_headers)` to the
   UI process, if the UI asked for offers (`zendia_set_download_offers(bool)`), and cancels the navigation's request.
2. The core decides by the capture rules (file types, sites, sizes, keys held). Taken: DownloadServer starts it again
   from byte 0 with the same cookies, referrer and User-Agent. Declined: the core answers
   `zendia_download_declined(offer_id)` and the Hub falls back to `FileDownloader` as upstream does.
3. Downloads that cannot be fetched again stay with `FileDownloader`: POST responses, `blob:` and `data:` URLs, and
   renderer-owned downloads. They are mirrored into the same list from the Hub's `download_added/updated/removed` events,
   so the person sees one list. Such rows can pause, resume and cancel through the Hub's existing calls, and say they are
   saved by the page.
4. `zendia_cookies_for_url(url) -> String` gives DownloadServer and yt-dlp the browser's cookies (a `Cookie` header, or
   a Netscape cookie file for yt-dlp), so sites that need a sign-in work without "cookies from browser".

If the offer's re-request comes back different (another size or validator, an HTML page instead of the file), the core
re-offers the URL to `FileDownloader` through `view_download_url` and marks the row.

## Feature inventory

`MDM` names the MDM doc a feature is described in (in `.dlport/ref/mdm/docs/`). `yt` names a yt-dlp option group. The
phase column says where it is built.

### Engine (MDM `ARCHITECTURE.md` "Engine", `connections-and-speed.md`, `adding-downloads.md`)

| Feature | Phase |
| --- | --- |
| Probe: size, ranges, validators (ETag, Last-Modified), file name (Content-Disposition, URL, MIME) | D1 |
| Dynamic segmentation: when a connection frees up, split the largest remaining part in half; a pure planner tested by random simulation | D1 |
| Workers: one HTTP/1.1 connection each, reused across segments; slow workers dropped and their part re-split; stall watchdog | D1 |
| Positional writes into a sparse `<name>.zdl.part`; rename into place after the size check; file date from the server (option) | D1 |
| Resume state `<name>.zdl.json` written atomically; resume with `If-Range` and an overlap check; `FileChanged` when the server's file changed | D1 |
| Learned per-host connection limits (a host that refuses more connections is remembered) | D1 |
| Speed limiter: per download, global, by token buckets; changes take effect live | D1 |
| Retries with backoff; error kinds a person can act on (refused, not found, expired link, disk full, TLS, DNS, timeout) | D1 |
| Single-stream downloads (no size, no ranges) and endless ones (radio, camera feed) with "Stop and keep" | D1 |
| Redirects and pages that lead to the file by themselves (meta refresh waiting pages); HTML error page detection | D1 |
| File naming: sanitize, length limits per file system, duplicates (`name (1).ext`), extension from MIME | D1 |
| Disk preflight: will it fit, file system limits (FAT32 4 GiB), free space checks while running | D1 |
| Checksums: MD5, SHA-1, SHA-256, SHA-512, CRC32; verify on finish when a hash is known, or by hand | D1 |
| Cookies per download kept as a browser keeps them across its redirects | D1 |
| User-Agent: the browser's own; site rules may override | D1 |
| Proxy: HTTP, HTTPS, SOCKS4/5, system proxy, PAC script, per-site proxy | D2-net |
| DNS: system, custom server, DNS over TLS, DNS over HTTPS; dead addresses must not stall new connections | D2-net |
| Network adapter binding with a kill switch (VPN only: stop when the adapter goes away) | D2-net |
| TLS: system and Mozilla roots, a clear error for an untrusted certificate | D2-net |
| Browser-like retry when a site's bot check refuses the engine's connection. Zendia's version fetches once through Ladybird's own RequestServer, which is a real browser connection. | D2-net |
| FTP, FTPS explicit and implicit, through the same planner (`REST` + `RETR`, `SIZE`, `MDTM`, pooled sessions) | D2-net |
| Site modules: Google Drive (files, confirm pages, Docs exports, shared folders), MediaFire, Rapidgator (fresh link from the source tab), LuluStream (form posts), gofile, archive.org nodes; refreshing expired addresses from the origin page | D4-sites |
| Server location: the answering address, its country and flag (DB-IP Lite, looked up locally) | D3 |
| Mark of the web on finished files (Windows Zone.Identifier; `com.apple.quarantine` on macOS; `user.xdg.origin.url` xattr on Linux) | D3 |

### Managing downloads (MDM `download-list.md`, `queues-and-scheduler.md`, `options.md`, `adding-downloads.md`)

| Feature | Phase |
| --- | --- |
| Add URL with Download File Info (name, size, category, folder, description, start now or later, connections, checksum, login) | D3 |
| Download Later; Start; Pause; Resume; Stop; Stop and keep; Redownload; Delete (entry, or entry and file); Delete all completed | D3 |
| Duplicate address handling: ask, add numbered, resume the existing, open the existing | D3 |
| Batch download: numbered files from a pattern (`file[001-120].jpg`, letters, step, padding) | D3 |
| A list of links: paste, from a text file, from the clipboard (on demand, and watching the clipboard as an option) | D3 |
| Drag and drop of links and files onto the window and the downloads panel; dragging finished files out to other apps | D3 |
| Categories (built-in by file type and the person's own: name, extensions, folder), filters (status, category, time), search | D3 |
| Columns of information per row: size, status, time left, speed, date added, last try, description, server location | D3 |
| Properties: address, referrer, folder, name, description, login, connections, checksum; move or rename (deferred until finished when running) | D3 |
| Verify checksum by hand | D3 |
| Queues: several, each with N downloads at once, order, start/stop, move between queues | D3 |
| Scheduler: start and stop times, days, once or daily, retries for failed, actions when the queue is done (open, sound, exit Zendia, sleep, hibernate, shut down) | D3 |
| Wake the computer to run a queue (rtcwake / systemd timer on Linux, Task Scheduler on Windows, `pmset` on macOS) | D3 |
| Download quota: no more than N MB every H hours | D3 |
| Site rules: User-Agent, headers, connections, browser-like connection, proxy, by site pattern | D3 |
| Site logins: user and password per site pattern (HTTP Basic/Digest, FTP) in the keychain | D3 |
| One download's own settings (connections, speed limit, proxy, headers) | D3 |
| When a download finishes: notification, sound, open, open folder, test archive, extract, run a command, add to Media | D3 |
| Notifications held while a full-screen app or presentation runs | D3 |
| Progress on the taskbar and dock icon | D3 |
| Import and export: list of addresses to a text file, other managers' export files | D3 |
| Find in the list | D3 |
| Keyboard shortcuts for every command (standard and vim profiles) | D3 |
| Preview pane: a picture's or video's preview, a ZIP's contents, file info | D3 |
| Segment map: each connection's part and progress drawn live | D3 |

### Link grabber and archives (MDM `link-grabber.md`, `adding-downloads.md`)

| Feature | Phase |
| --- | --- |
| Links of the current page (from the Automation World), of selected text, of a list file, of the clipboard | D4 |
| Packages: links grouped by name pattern, each with a folder, ticked or not; filters by type and size; looking links up (size, name, online) before adding | D4 |
| Folders: FTP folders (MLSD, LIST) and web server listings, breadth first, depth and size limits, as a package tree | D4 |
| Hugging Face models, datasets and folders at a revision; GitHub releases and tags, with published SHA-256 | D4 |
| Google Drive shared folders | D4 |
| Click'n'Load 2 listener on 127.0.0.1:9666 (limits, asks first) | D4 |
| Only some files out of a ZIP on a server (remote table of contents, ranged reads, CRC check) | D4 |
| Extract when finished: zip, tar, gz, xz, 7z and RAR (7-Zip), split archives, archive passwords (list tried in order), delete archive after | D4 |
| Test archives when finished; re-download only the damaged ranges of a ZIP (repair) | D4 |

### Video and media (MDM `video.md`, `galleries.md`; yt-dlp all option groups)

How it works for people using Zendia (what opens, and when): [Video.md](Video.md).

| Feature | Phase |
| --- | --- |
| Helpers: yt-dlp, ffmpeg, a JS runtime (deno or node, for YouTube challenges), gallery-dl, 7-Zip; pinned versions, signature or digest checks, auto-update with rollback, or the person's own copies | D5 |
| Look a page up (`yt-dlp -J`): title, formats, thumbnails, subtitles, chapters, duration, live state | D5 |
| Choose quality: a few clear choices plus an "every format" list; audio only; video only; container | D5 |
| Streams downloaded by our engine with segmented connections; HLS and DASH pieces downloaded by our engine; merged with ffmpeg | D5 |
| Live streams: record from now or from the start; stop and keep | D5 |
| Sound language, a cover for audio files, subtitles (languages, auto-generated, format, embed or beside), chapters (embed, split) | D5 |
| Download a part (from time to time), cut at keyframes or exactly | D5 |
| Playlists and channels: listed as they come, ticked, ranges, newest only, a download archive so a channel's new videos only | D5 |
| Sign-in: the browser's own cookies for the site (seam 4); video passwords; netrc | D5 |
| Media servers that can't be reached swapped for the next one listed | D5 |
| A page's own declared video when yt-dlp has no reader for the site | D5 |
| yt-dlp `Video Format Options`: format selector and sort, prefer free formats, multistreams, merge format, check formats | D5 |
| yt-dlp `Video Selection`: size, date, views, match filters, age limit, max downloads, break on existing | D5 |
| yt-dlp `Post-Processing`: extract audio (format, quality), remux, recode, embed subs/thumbnail/metadata/chapters/info json, parse and replace metadata, split chapters, remove chapters, convert subs and thumbnails, fixup, exec after | D5 |
| yt-dlp `SponsorBlock`: mark or remove categories, chapter titles, API server | D5 |
| yt-dlp `Filesystem`: output templates, restricted names, trim names, write description, info json, comments, playlist metafiles, mtime | D5 |
| yt-dlp `Thumbnail` and `Internet Shortcut` options | D5 |
| yt-dlp `Download Options`: concurrent fragments (our engine), fragment retries, skip unavailable fragments, rate limit, throttled rate, sections, HLS as MPEG-TS, playlist order (random, reverse, lazy) | D5 |
| yt-dlp `Network`, `Geo-restriction`, `Workarounds`: proxy (ours), impersonation targets, source address, geo bypass and verification proxy, extra headers, sleeps between requests | D5 |
| yt-dlp `Extractor Options` and `Authentication`: extractor args, retries, dynamic MPD, client certificates, Adobe Pass (MSO) | D5 |
| yt-dlp `General`: live from start, wait for video, mark watched, plugin folders, config files as presets | D5 |
| Galleries through gallery-dl: a gallery's pictures, "get the new pictures later" | D5 |
| Media on this page and images on this page (detected in the tab); a quality button over videos in pages | D5 |

### Torrents (MDM `torrents.md`, `torrent-security.md`)

| Feature | Phase |
| --- | --- |
| Magnet links and `.torrent` files (opened, dropped, captured from pages); choose files, rename, folder | D6 |
| Progress, peers, trackers, pieces, files; pause, resume, recheck, remove with or without files | D6 |
| Download in order (sequential, for playing while it downloads); file priorities | D6 |
| Seeding: ratio and time limits; upload and download limits per torrent and global; changes live | D6 |
| DHT, PEX, LSD, uTP, UPnP port mapping, listening port, bind address or adapter | D6 |
| Tracker policy (which trackers may be contacted), a public tracker list, IP blocklists, safe file names | D6 |
| RSS feeds with auto-download rules (match, exclude, episode filter) | D6 |

### Accounts (MDM `debrid.md`, `options.md` "Accounts", "Sites Logins")

How it works for people using Zendia: [Accounts.md](Accounts.md).

| Feature | Phase |
| --- | --- |
| Debrid accounts (Real-Debrid, AllDebrid, Premiumize, TorBox, Mega-Debrid) through their official APIs; links unlocked; torrents through the service; per-link "download directly instead" | D7 |

### Reaching downloads from outside (MDM `command-line.md`, `ai-assistants.md`, `aria2-rpc.md`, `remote-control.md`, `server.md`, `browser-integration.md`)

How it works for people using Zendia: [Automation.md](Automation.md).

| Feature | Phase |
| --- | --- |
| Capture rules: which page downloads Zendia's engine takes (file types, sites, minimum size), keys to force or skip, "files the browser would open" | D2 |
| Context menu entries: download link, download all links (grabber), download video, download image; "Download with…" options | D4 |
| Command line: `zendia --download <url> [--folder] [--queue]`, `zendia-download-cli` for headless downloads with progress and JSON output | D8 |
| Automation API: every `download.*` command and event reachable by agents (AgentServer MCP tools), plugins and extensions (Module API) | D8 |
| aria2 JSON-RPC server (HTTP and WebSocket, secret token, Host and Origin checks), so aria2 front ends drive Zendia | D8 |
| Remote control: a paired phone or computer on the LAN adds and controls downloads over HTTPS (pairing codes via SPAKE2, device tokens, self-signed certificate, mDNS discovery, send to device) | Dropped (user, 2026-12-04) |
| Headless server mode: DownloadServer and the core without a window, the remote page served | Dropped (user, 2026-12-04) |

## Surfaces (Freya)

New UI is ours, in Zendia's look (glass, the theme in `ui/theme`, the library section in the screenshot the user sent on
2026-12-01). Every surface has motion: open and close, list rows entering and leaving, progress that eases rather than
jumps, the segment map filling, state changes (pause, done, failed) that cross-fade, hover and press, drag feedback.
The download arc from the page to the library button already exists (`ui/page/download_arc.rs`) and is reused for every
new start, including grabber packages and videos.

| Surface | Kind | Phase |
| --- | --- | --- |
| Library Downloads section: rows with progress ring, speed, time left, server flag; filters (status, category, queue, type, time); search; multi-select; context menu | Extended | D0, D3 |
| Download details popover: segment map, connections, speed graph, server, checksum, log; Stop and keep | New | D1, D3 |
| Add download dialog (URL, Download File Info, batch pattern, link list) | New | D3 |
| Properties sheet and Move/Rename | New | D3 |
| Queues and Scheduler panel | New | D3 |
| Downloads settings pages in Settings: general, file types and categories, save to, connections, proxy and DNS, adapter, site rules, site logins, accounts, sounds and notifications, archives, helpers, torrents, remote and RPC | New | D2 to D8 |
| Link grabber panel: packages tree, filters, lookups | New | D4 |
| Video panel: formats, quality chips, subtitles, chapters, part, playlist list, post-processing | New | D5 |
| Quality button over page videos and the "Media on this page" list | New | D5 |
| Torrent add dialog and torrent details (files, peers, trackers, pieces) | New | D6 |
| RSS feeds panel | New | D6 |
| Remote pairing sheet | Dropped | — |
| Toasts for started, finished, failed, held notifications | Extended | D3 |

## Phases

Phases run as coding-agent runs, from the briefs in `DownloadsBriefs/` (start with its `README.md`). D0 lands first;
that README says which phases then run in parallel. Each phase ends with a review and a QA pass in the real window.

| Phase | Scope | Depends on |
| --- | --- | --- |
| D0 Foundations | Crates and processes above (empty but building); `DownloadProtocol` v1; DownloadServer spawned and supervised by the UI like AgentServer; BrowserCore `downloads` model grown to the full shape (segments, queue, category, connections, speeds, errors, origin, kind: http, ftp, video, torrent, page); persistence; the stub stays for the gallery only; a single-connection HTTP download end to end from the address bar and from a page link; the Hub seam (offers, cookies, fallback, mirroring `FileDownloader`) with `FORK.md` updated; the lab server's basic Range serving | - |
| D1 Engine | Every "Engine" row tagged D1, with unit tests (planner by random simulation) and lab tests with faults (drops, slow connections, wrong ranges, changed file); details popover with live segment map | D0 |
| D2-net Network | Every row tagged D2-net; capture rules and their settings page | D0 |
| D3 Managing | Every "Managing downloads" row and the D3 engine rows (geo, mark of the web); their surfaces | D1 |
| D4 Grabber, archives, sites | Grabber and archive rows; D4-sites rows | D1, D2-net |
| D5 Video | Every "Video and media" row | D1 |
| D6 Torrents | Every "Torrents" row | D0 |
| D7 Accounts | Debrid accounts | D1, D6 |
| D8 Outside | Command line, automation, MCP tools, aria2 RPC (remote control and headless dropped) | D3 |
| QA | Every row of this inventory checked in the real window against the lab server and real sites; a benchmark against `curl` and Ladybird's `FileDownloader` on the lab server | All |

### Acceptance for every phase

- `Zendia/Meta/zendia.py check` passes (fmt, clippy, tests), and `Meta/fork-surface.sh` passes.
- New logic has tests: pure functions by unit tests, the engine by lab-server tests, commands by BrowserCore tests.
- Every new surface is in the gallery (`Meta/zendia.py gallery`) with its states, clicked through in one run, and
  checked in the real window under Xvfb (`FREYA_RENDERER=software`), with screenshots in the phase report.
- The phase report lists every inventory row it covered, how it was verified, and anything left.

## Not ported

| MDM part | Reason |
| --- | --- |
| The egui UI, its themes, theme files, icon sets, renderer choice, Mesa offer, interface scale, fonts, pixel layouts | UI. Zendia's UI is Freya (user, 2026-12-01). |
| The browser extension and its native messaging host | Zendia is the browser: capture is native (Hand-over from the page, capture rules, context menus, video button). |
| The Android app, phone layouts, phone browser and its ad blocker | Zendia is desktop only (user, 2026-11-24). Zendia has its own content blocking. |
| The notification area icon and its panel, global show/hide hotkey, floating drop target box | Window-manager furniture for a separate app. The browser's window, its downloads panel and keyboard shortcuts cover them. |
| Its self-updater and crash reporter | Zendia's own updates and crash reports are separate, browser-wide work. |
| Its 87 translation catalogs | Zendia's interface language is browser-wide work; new strings go through it when it exists. |
| The website | Not a feature. |
