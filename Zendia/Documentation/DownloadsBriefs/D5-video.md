# D5: Video and media (yt-dlp)

After D1. Can be split: D5a (helpers manager, resolve, streams and pieces, live, parts, playlists, galleries) and D5b
(the video panel, every yt-dlp option group as settings and per-download choices, page media button, Media on this
page). Both use `Libraries/DownloadHelpers`; D5a owns its `src/`, D5b only adds `src/options/` (the option model and
its mapping to yt-dlp arguments).

## Read

MDM: `docs/video.md` (all), `docs/galleries.md`, `docs/guide-video-from-page.md`, `docs/browser-integration.md`
"Media on this page", "The download button over videos", `docs/troubleshooting.md` "A video won't download". yt-dlp:
`.dlport/ref/yt-dlp/README.md` (all of "USAGE AND OPTIONS", "FORMAT SELECTION", "OUTPUT TEMPLATE", "MODIFYING
METADATA", "EXTRACTOR ARGUMENTS"), `yt_dlp/options.py`, `yt_dlp/YoutubeDL.py` (`process_info`, format selection),
`yt_dlp/downloader/{hls,dash,fragment}.py`, `yt_dlp/postprocessor/`. Plan: every "Video and media" row.

## Build

- **Helpers manager**: yt-dlp (the standalone `yt-dlp_linux`/`yt-dlp.exe`/`yt-dlp_macos` release), ffmpeg and ffprobe
  (Linux and Windows: BtbN's builds or the system's; macOS: a trusted static build or the system's), a JS runtime for
  YouTube challenges (deno preferred, node accepted; detect the system's first), gallery-dl, and 7-Zip detection for
  D4. Pinned versions in a manifest in `Zendia/Base/res/helpers.toml`; verify yt-dlp against its `SHA2-256SUMS` and
  that file's GPG signature with yt-dlp's published key (embed the public key; use a small pure-Rust OpenPGP check such
  as `pgp`, MIT/Apache); verify the others by pinned digests. Install into the profile's `helpers/` folder. Update
  check (daily, setting), install side by side, switch only after a successful self-test (`--version` and one resolve
  of a lab page), roll back on failure. The person can choose their own copies instead.
- **Supervision**: helpers run as DownloadServer's children, in their own process group, each in a work folder with
  TEMP/TMP there; output parsed line by line (`--progress-template` with JSON, `--print` for paths); killed on cancel;
  network through our proxy settings (`--proxy`), and through the chosen adapter (a local relay proxy in DownloadServer
  bound to the adapter).
- **Resolve** with `yt-dlp -J --no-download` (and `--flat-playlist` for lists): title, formats, thumbnails, subtitles
  (manual and automatic), chapters, duration, live state, playlist entries as they arrive.
- **Choices**: a few clear quality picks (best, 2160p, 1440p, 1080p, 720p, 480p, audio only best, audio MP3/M4A/Opus)
  computed from the formats, plus every format; codec and container preferences; the sound's language; subtitles
  (languages, auto, format, embed or beside); chapters (embed, split); a part (from time to time; fast cut at keyframes
  or exact re-encode); cover for audio files from the thumbnail; SponsorBlock mark or remove.
- **Streams through our engine**: for direct HTTP formats, take the chosen format URLs and headers from yt-dlp's JSON
  and download them with D1's segmented engine, then merge with ffmpeg (`-c copy`). For HLS and DASH, download the
  fragments with our engine (parallel, retries, skip unavailable fragments if allowed), decrypting AES-128 HLS
  fragments, then concatenate or remux. Fall back to letting yt-dlp download (`--downloader` native) for protocols we
  do not handle (RTMP, websocket, ISM, F4M, live chat), and say which in the details popover.
- **Live**: record from now or from the start (`--live-from-start`), "Stop and keep", wait for scheduled streams.
- **Playlists and channels**: listed lazily as they come, ticked, ranges, reverse, newest N, a per-channel download
  archive so "get new videos" fetches only new ones (a command and a scheduler hook from D3).
- **Sign-in**: cookies from the browser for the page's site via the D0 seam, written to a private temp Netscape cookie
  file for that run only and deleted after. Video passwords and netrc entries from site logins. Adobe Pass MSO.
- **Server failover**: a media server that cannot be reached is swapped for the next one the format lists.
- **Declared video fallback**: when yt-dlp has no reader for the site, use the page's own `<video>`/`<source>`/HLS
  manifest found by the Automation World.
- **Every yt-dlp option group** (README "USAGE AND OPTIONS"): model each option as typed settings with defaults and a
  per-download override, mapped to arguments in one tested function. Groups: General (live from start, wait for video,
  mark watched, plugin dirs, presets), Network (impersonate targets list, source address, socket timeout), Geo
  (bypass, verification proxy, xff), Video Selection (size, date, views, match filters, age, max downloads, break on
  existing/reject), Download (concurrent fragments, retries, rate and throttled rate, sections, HLS as MPEG-TS, buffer
  and chunk size, playlist order), Filesystem (output template with a preview, restrict/trim names, write description,
  info json, comments, playlist metafiles, mtime, cache), Thumbnail, Internet Shortcut, Verbosity (only what a person
  needs: a log view), Workarounds (headers, sleeps, legacy connect, no check certificates with a warning), Format
  (selector and sort with a builder, prefer free, multistreams, merge format, check formats), Subtitles, Authentication
  (netrc, video password, client certificates, MSO), Post-Processing (extract audio, audio format and quality, remux,
  recode, postprocessor args, embed subs/thumbnail/metadata/chapters/info json, parse and replace metadata, xattrs,
  concat playlist, fixup, exec after, convert subs and thumbnails, split and remove chapters, force keyframes),
  SponsorBlock (mark, remove, chapter title, API), Extractor (retries, dynamic MPD, HLS split discontinuity, extractor
  args with known keys per extractor). Unsafe ones (`--exec`, `--enable-file-urls`, `--no-check-certificates`) need an
  explicit confirmation and are never set by sites or plugins.
- **Galleries** through gallery-dl: a gallery's pictures as one package, "get the new pictures later" (its archive file).
- **Media on this page**: the Automation World reports `<video>`, `<audio>`, `<img>` and HLS/DASH requests (via the
  network hook) of the tab; a list in the site panel, and a quality button that fades in over a playing video (in the
  page's isolated world, not page script reachable), opening the video panel at its formats.

## UI

Video panel (resolve state with a skeleton shimmer, thumbnail, title, quality chips that morph the size estimate, an
expandable "every format" table, subtitles, chapters with a part range slider on a timeline, post-processing toggles,
SponsorBlock categories, output name preview), playlist list (rows streaming in), Helpers settings page (versions,
update, own copies, self-test), Video defaults settings page (every option group, grouped, searchable), the page
video button, Media on this page list. All with motion.

## Check

Unit tests for format picking, argument mapping (every option), output template preview, cookie file writing and
cleanup. Lab: an HLS and a DASH stream served by the lab (write the playlists), AES-128 HLS, a fragment that fails.
Real sites (small, public): a YouTube video (needs the JS runtime), a Vimeo video, a SoundCloud track, a playlist with
three items, a live stream for 30 seconds then stop and keep, a gallery on Wikimedia Commons. Speed: one YouTube 1080p
video through our engine vs yt-dlp's own downloader, in the report.
