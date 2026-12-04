# D6: Torrents

After D0. Can run in parallel with D1 to D5: it owns `Services/TorrentServer` and `BrowserCore` `downloads/torrents.rs`
and `downloads/rss.rs`; shared files only get additions.

## Read

MDM: `docs/torrents.md`, `docs/torrent-security.md`, `docs/options.md` (torrent parts), `docs/troubleshooting.md` "A
magnet link takes a long time". Plan: the "Torrents" rows.

## Build

- `Services/TorrentServer` with `librqbit` (Apache-2.0; use the crates.io release, no forks), one session started on
  the first torrent, sandboxed (network, its download folders, state). Its own protocol messages in
  `DownloadProtocol` (`torrent` module).
- Add: magnet links (from pages via the D0 seam offering `magnet:` navigations and `.torrent` responses, the address
  bar, the clipboard, Add download), `.torrent` files (open, drop). Metadata fetch with progress for magnets. Choose
  files, rename (single-file torrents and files inside), folder, start paused, sequential.
- Running: progress, speeds, peers (address, client, flags, speeds), trackers (status, peers, next announce), pieces
  map, files (progress, priority, skip). Pause, resume, recheck, force announce, remove with or without files (delete
  only files this torrent created).
- Limits: per torrent and global upload and download, changing live; seeding ratio and time limits, then stop or
  remove.
- Network: DHT, PEX, LSD, uTP, UPnP/NAT-PMP port mapping, listening port, bind to the chosen adapter (D2-net's
  setting), encryption preference.
- Security: tracker policy (contact all, only HTTPS, only listed), add a public tracker list (fetched, cached, setting),
  IP blocklists (P2P/PeerGuardian text, gzip; fetched and refreshed), file names made safe for this system.
- RSS feeds: fetch every N minutes, rules (match, exclude, episode filter `S01E01-S01E10`, smart episode filter so the
  same episode is taken once, category, folder), history of what each rule took, all in the core with tests.

## UI

Torrent add dialog (metadata loading state, file tree with sizes, ticks, rename inline), torrent rows in the library
(seeding state, ratio), torrent details (tabs: Overview, Files, Peers, Trackers, Pieces; the pieces map fills live),
RSS feeds panel (feeds, items, rules editor), Torrents settings page. All with motion.

## Check

A local tracker and two seeds in the lab (librqbit can seed; script it) so tests run offline: download a multi-file
torrent, sequential order, pause and resume, recheck after corrupting a piece, ratio limit stop, blocklist blocks a
peer. Real: an Ubuntu or Debian ISO magnet for one minute (do not finish it), screenshots. RSS rule tests on saved
feeds.
