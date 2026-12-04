# D0: Foundations

One run, in the main checkout or one worktree. Every other phase builds on this, so keep the shapes general.

## Goal

A real download goes end to end through our own stack: a link in a page, or a URL given by command, is downloaded by
`zendia-download-server` over one HTTP connection. It shows live in the library's Downloads section and the download
arc, survives a restart of Zendia (resumes), and can be paused, resumed, cancelled, retried, opened and removed. The
stub keeps serving sample downloads in the gallery only.

## Build

### 1. Crates and processes (empty where later phases fill them, but building)

Add to `Zendia/Cargo.toml` `members` and `[workspace.dependencies]`:

- `Libraries/DownloadProtocol` (`zendia-download-protocol`): serde messages, versioned (`PROTOCOL_VERSION`), carried as
  `zendia-service` frames. Requests from the core: `Start { id, spec }`, `Pause`, `Resume`, `Cancel`, `Remove`,
  `SetLimits`, `Shutdown`. Events from the server: `Probed`, `Progress { id, received, total, speed, segments, connections }`,
  `StateChanged`, `Finished { path, size, digest? }`, `Failed { kind, message, retryable }`. `DownloadSpec` carries URL,
  method, referrer, cookie header, User-Agent, extra headers, target folder, file name or "choose", connections,
  speed limit, checksum, `kind` (http, ftp, video, torrent, page), private flag. Design it for later phases: segment
  table snapshots, per-download options and site rules are fields that start empty.
- `Libraries/DownloadEngine` (`zendia-download-engine`): this phase only needs probe (HEAD or a ranged GET with
  fallback), a single-connection GET written to `<name>.zdl.part`, a resume state file `<name>.zdl.json` written
  atomically (write temp, fsync, rename), resume with `Range` + `If-Range`, rename into place, and file naming
  (Content-Disposition `filename*`/`filename`, URL path, MIME extension, sanitizing, `name (1).ext` for duplicates).
  Pick the HTTP client (reqwest with rustls, or hyper) with D1 in mind: D1 needs one real TCP connection per worker,
  HTTP/1.1 only, and its own DNS and proxy.
- `Libraries/DownloadHelpers`, `Libraries/DownloadExtract`: crate skeletons with a lib doc comment saying what will
  live there (D4, D5), nothing else.
- `Libraries/DownloadLab` (`zendia-download-lab`): a test server (library plus a small binary) serving files with Range
  support, ETag/Last-Modified, a request log, and these faults by query string: drop after N bytes, slow (bytes/s), no
  ranges, wrong `Content-Range`, file changed between requests, 503 with Retry-After. Used by tests now and by every
  later phase.
- `Services/DownloadServer` (`zendia-download-server`): a `zendia-service` process like `Services/AgentServer`. It
  handshakes, locks its sandbox (`Libraries/Sandbox`: network allowed, write access only to the folders the core
  passes at init plus its state folder), runs downloads on a tokio runtime and streams events. Progress events are
  throttled (about 4 per second per download).
- `Services/TorrentServer`: skeleton only (D6).

### 2. Core: `Libraries/BrowserCore`

- Grow `model::Download` to the full shape the plan needs, keeping every field the current UI reads: `kind`, `origin`
  (page URL and tab, if any), `referrer`, `category`, `queue`, `connections` (asked and active), `segments` (start, end,
  received), `speed`, `eta`, `error { kind, message, retryable }`, `checksum`, `added_at`, `finished_at`,
  `owner` (`Engine` or `Page` for the ones Ladybird keeps, see 4), `description`. `DownloadStatus` gains `Queued`,
  `Probing`, `Verifying`, `WaitingToRetry`.
- A `downloads` store persisted in the profile folder (`downloads.json`, atomic writes, versioned with migration), loaded at
  start. Unfinished engine downloads restart as paused, or as running if they were running and the setting
  `downloads.resume_on_start` (default true) says so.
- A real backend path. Where the stub handles `download.*` today, route to a `DownloadBackend` trait. The stub
  implementation keeps the sample behaviour (gallery). The real one talks to DownloadServer through the UI process's
  supervisor (step 3). Add the commands `download.add { url, folder?, filename?, start }` and
  `download.add_from_page { tab, url, referrer }`, with descriptors, parsers and tests.
- Keep `DownloadStarted`/`DownloadUpdated`/`DownloadRemoved` events; progress updates reuse `DownloadUpdated`.

### 3. UI process: `UI/Freya`

- `UI/Freya/src/downloads.rs`: supervise `zendia-download-server` as `agents.rs` does for AgentServer (spawn, handshake,
  restart with backoff after a crash, then resume what was running), and bridge its events into the core.
- The page context menu's "Save link as" and "Download image" entries, and a new "Download link" entry, call the new
  commands. The palette gets "Download URL...".
- The library Downloads section and download arc show real downloads with no visual change except: a row now eases its
  progress ring and text instead of jumping, and a new row slides in, a removed one collapses out. Look at the
  screenshot the user sent (`.dlport/ref/user-downloads-panel.png`, if present) and the current section: same look.

### 4. The Hub seam (upstream files, thin C++)

Implement "Hand-over from the page" from `Downloads.md`:

- `Services/Hub/HubServer.ipc`: `zendia_set_download_offers(bool enabled)`, `zendia_answer_download_offer(u64 offer_id,
  bool taken)`, `zendia_cookies_for_url(URL::URL url) => (String cookie_header)`.
- `Services/Hub/HubClient.ipc`: `zendia_download_offered(u64 offer_id, u64 view_id, URL::URL url, String method,
  Optional<String> referrer, ByteString suggested_filename, Optional<u64> total_size, Optional<String> mime_type,
  WebView::IsPrivate is_private, String cookie_header, String user_agent)`.
- In `Libraries/LibWebView/WebContentPage.cpp` `did_start_download` (and the `view_download_url` path): when offers are
  enabled and the request was a GET over http(s), offer it, end the navigation's request, and do not adopt. If the
  UI answers `taken = false`, start the same URL through `FileDownloader::start_download` as upstream would. POST,
  `blob:`, `data:` and renderer-owned downloads are never offered.
- Add the Hub's existing `download_added`/`download_updated`/`download_removed` and `pause_download`/`resume_download`/
  `cancel_download` to `Libraries/HubProtocol/messages.txt`, and mirror those downloads into the core with
  `owner: Page`, so the person sees one list.
- Keep the C++ minimal and in upstream's style. List every file in `Zendia/FORK.md` under a new "Downloads hand-over
  (seam)" heading. This phase needs one upstream build (`Zendia/Meta/zendia.py build`, without `--skip-upstream`)
  after the C++ change; say so in the report.

## Check

- Unit tests: naming, resume state round trip and migration, protocol serde, command parsing.
- Lab tests (engine and server, no UI): full download; drop after N bytes then resume with `If-Range`; file changed
  between requests fails as "file changed"; no-ranges server restarts from 0; 503 with Retry-After waits and retries.
- Real window under Xvfb, with the Hub and `zendia-download-lab` serving a 200 MB file slowly: click a link to it in a
  page; see the arc and the row; pause, resume; kill `zendia-download-server` and see it come back and continue; quit
  Zendia mid-download, start again, see it resume; finish; open it; remove it. A `blob:` download (a page that builds
  one) lands in the same list as a page-owned row. Screenshots of each step.
- Gallery: the Downloads section states still render from the stub.

## Report extras

The protocol messages, settings keys, file formats and the backend trait, so D1 to D8 can build on them.
