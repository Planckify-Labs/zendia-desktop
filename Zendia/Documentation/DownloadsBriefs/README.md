# Download manager briefs for coding agents

These briefs build the download manager that `../Downloads.md` plans. Each phase is one agent run (agy, or any coding
agent): paste `00-preamble.md`, then the phase's brief.

| File | Phase |
| --- | --- |
| `00-preamble.md` | Rules every run follows: what to read, the references, the process and state rules, motion, the report |
| `D0-foundations.md` | Crates, DownloadServer, the core's download model and persistence, the Hub hand-over seam, one real download end to end |
| `D1-engine.md` | Segment planner, workers, resume, host limits, speed limiter, retries, checksums, details popover with the segment map |
| `D2-network.md` | Proxy, PAC, DNS, adapter binding and kill switch, TLS, browser-like retry, FTP and FTPS, site rules and logins, capture rules |
| `D3-managing.md` | Add dialog, batch, lists, categories, properties, queues, scheduler, quota, finish actions, taskbar progress, server location |
| `D4-grabber-archives-sites.md` | Link grabber, folders, Hugging Face and GitHub, Click'n'Load, remote ZIP, extraction, archive tests and repair, site modules, context menus |
| `D5-video.md` | yt-dlp, ffmpeg, JS runtime and gallery-dl as managed helpers; streams through our engine; every yt-dlp option group; page video button |
| `D6-torrents.md` | TorrentServer on librqbit, torrent details, limits, seeding, trackers, blocklists, RSS rules |
| `D7-accounts.md` | Debrid accounts |
| `D8-outside.md` | Command line, automation and MCP tools, aria2 JSON-RPC, remote control, headless |
| `QA.md` | The whole inventory checked in the real window, hostile input, benchmark |

## Order

| Step | Runs (parallel within a step) |
| --- | --- |
| 1 | D0 |
| 2 | D1, D2-net, D6 |
| 3 | D3 (a and b), D4 (a and b), D5 (a and b) |
| 4 | D7, D8 (a and b) |
| 5 | QA |

Parallel runs each use their own git worktree and Xvfb display numbers, and share `CARGO_TARGET_DIR` with the main
checkout (`../AgentGuide.md` "Builds and caches"). Where a brief says it can be split into a and b, give each half the
same brief and tell it which half it owns.

## The working folder

`.dlport/` at the repo root is git-excluded and holds what the runs read and write:

- `ref/mdm/`: Mister Download Manager's docs. `ref/yt-dlp/`: yt-dlp's full tree.
  `ref/user-downloads-panel.png`: the Downloads panel as it looks today.
- `reports/<phase>.md`: each run's final report. `shots/<phase>/`: its screenshots.

To recreate `ref/` on another machine: clone github.com/anefzaoui/misterdownloadmanager and copy only its `docs/`,
`README.md`, `ROADMAP.md` and `CHANGELOG.md` to `ref/mdm/`, then delete the clone. Clone github.com/yt-dlp/yt-dlp into
`ref/yt-dlp/`.

## Before step 1

The main checkout has uncommitted agent and dictation work in `BrowserCore` and `UI/Freya`. Commit it first, or start
D0's worktree from a commit that has it, so D0's changes to `model.rs`, `commands.rs`, `events.rs` and `stub.rs` merge
cleanly.
