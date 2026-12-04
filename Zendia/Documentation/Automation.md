# Downloads from outside the window

## Command line

- `zendia --download <address> [--folder FOLDER] [--queue QUEUE] [--later]` adds a download to the Zendia that is
  running (or starts one). Several `--download` may be given. A magnet link opens the torrent dialog, or goes to your
  debrid account when Settings say so.
- `zendia-download-cli get <address>... [-o FOLDER] [-c CONNECTIONS] [--name NAME] [--json]` downloads without a
  window, with Zendia's engine. Stopped (Ctrl-C), the same command goes on where it was. `video <address> [-q best|1080p|720p|480p|audio]`
  downloads a video through yt-dlp (Zendia's own copy, or one on `PATH`). `--json` prints progress and the end as one
  JSON object a line. Exit codes: 0 done, 1 a download failed, 2 a wrong command line, 130 interrupted.

## Agents and AI assistants

Zendia's agents, and AI assistants connected to them over MCP, can list your downloads, add one (a video in a chosen
quality too), look a video up, and pause, resume, cancel, retry or remove a download. Removing one asks you first; the
file stays. **Settings → Downloads → Automation → Let agents list, add and control downloads** turns this off.

## aria2 RPC

Programs made to send downloads to aria2 (AriaNg and other web front ends, browser add-ons, scripts) can send them to
Zendia: **Settings → Downloads → Automation → Answer aria2's JSON-RPC** (off by default). It listens on this computer
only, at `http://127.0.0.1:6800/jsonrpc` (and `ws://` for its notifications), and every call needs the secret token
shown there (**Copy secret**, **New secret**). A web page may call it only from an origin you list under **Web pages
allowed**. `aria2.addUri` adds a download (its `dir` and `out` options are the folder and the name); the status, pause,
resume, remove and statistics calls work on Zendia's downloads; a download's `gid` is its number in hexadecimal.
`addTorrent` and Metalink are not supported: send a magnet link with `addUri`.
