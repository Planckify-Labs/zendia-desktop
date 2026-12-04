# D1: The engine

After D0. Can run in parallel with D2-net (separate worktrees). D1 owns `Libraries/DownloadEngine/src/` except
`net/`, `dns/`, `proxy/`, `tls/` and `ftp/`, which D2-net owns. The seam between you: D2-net provides a
`Connector` trait (`async fn connect(&self, host, port, tls) -> Result<Box<dyn Stream>>`) that your workers use; until it
lands, use a plain tokio connector behind the same trait. Agree on it by writing it first in `src/connect.rs`
(D1 creates it; D2-net implements it).

## Read

MDM: `docs/ARCHITECTURE.md` "Engine", `docs/connections-and-speed.md` (all), `docs/adding-downloads.md` "Add URL",
"Download File Info", `docs/troubleshooting.md` "A download says Error", "Damaged", "starts over instead of resuming",
"Downloads are slow". Plan: `Downloads.md` "Engine" rows tagged D1.

## Build

- **Planner** (`planner.rs`, pure, no I/O): a segment table over `[0, size)`. When a worker is free, give it the
  largest remaining unclaimed range; if none, split the largest in-progress range at the midpoint of what is left
  (respect a minimum segment size, e.g. 256 KiB, and the host's connection limit). Workers that finish early take over;
  a slow worker's remainder is split. Test it by random simulation: thousands of runs with random speeds, failures and
  limits; invariants: no byte fetched twice except the overlap check bytes, no byte missed, every run terminates.
- **Workers**: one HTTP/1.1 connection each (keep-alive, reused across segments). A ranged GET per segment;
  `Content-Range` validated; positional writes (`pwrite`/`seek_write`) into a sparse part file (create sparse on
  Linux/macOS/Windows). Each worker reads its first bytes a little before its start and checks they match what is on
  disk (overlap check), so a server serving a different file is caught.
- **Stall and slow detection**: a worker with no bytes for N seconds is restarted; one far below the median is dropped
  and its part re-split, while above the connection count the host allows.
- **Host limits** (`hosts.rs`): when a host refuses an extra connection (429, 503, reset, connection refused), lower its
  learned limit; remember per host for the session and persist it in the server's state folder.
- **Limiter**: token buckets per download and one global, shared by every worker; a change applies within a second.
- **Retries**: classified errors (`fault.rs`): which are retryable, with backoff and a cap; `WaitingToRetry` status
  with the time of the next try; Retry-After honoured.
- **Resume state**: the segment table, validators, URL, final URL, size, saved atomically every few seconds and on
  pause. Resume uses `If-Range`; a changed file fails as `FileChanged` unless the person chooses "start over".
- **Single stream and endless**: no size or no ranges means one connection, written in order. Endless streams (radio,
  camera) report "endless" and support `download.stop_keep`, which finishes the file with what arrived.
- **Redirects and waiting pages**: follow redirects (keep the cookie jar of the download, RFC 6265 rules), a
  `<meta http-equiv="refresh">` waiting page, and detect an HTML error page where a file was expected.
- **Naming** (extend D0): file system limits (255 bytes, Windows reserved names, FAT32), extension from MIME when the
  name has none.
- **Disk preflight**: free space before start and while running (pause with a clear error when full); FAT32 4 GiB
  limit; the part file pre-allocated sparse.
- **Checksums** (`verify.rs`): MD5, SHA-1, SHA-256, SHA-512, CRC32, computed while writing where possible, else after;
  a mismatch is the `Damaged` status. The command `download.verify { id, algorithm, expected }`.
- **Protocol and core**: segment table snapshots in `Progress`; new statuses; `download.stop_keep`,
  `download.verify`, `download.set_connections`, `download.set_speed_limit`, global limit commands.

## UI

- Download details popover from a row (click the row's chevron or the context menu "Details"): the live segment map
  (a bar per connection filling, a fresh split animates as the bar splitting), active connections, current and average
  speed, a small speed graph of the last minute, validators, final URL, errors and retries log, "Stop and keep" for
  endless downloads. It opens with the popover motion other library popovers use.
- Rows show `WaitingToRetry` with a countdown, and `Damaged`.

## Check

- The planner simulation tests and lab tests: 8 connections on a fast file finish with the same SHA-256; a slow
  worker is replaced; the server allowing only 2 connections ends with a learned limit of 2; drop mid-segment then
  resume; changed file; endless stream stopped and kept; disk full (use a small tmpfs); checksum mismatch.
- A speed comparison on the lab server (1 GiB, loopback, and with 50 ms added latency via the lab's delay fault):
  Zendia vs `curl` vs Ladybird's own `FileDownloader`. Put the numbers in the report.
- Real window: the details popover live during a download, screenshots.
