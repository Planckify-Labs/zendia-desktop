# D4: Link grabber, archives and site modules

After D1 and D2-net. Can be two parallel runs: D4a (grabber, folders, hubs, Click'n'Load, remote ZIP, context menus)
and D4b (`Libraries/DownloadExtract`, archive tests and repair, site modules in `DownloadEngine/src/sites/`).

## Read

MDM: `docs/link-grabber.md` (all), `docs/adding-downloads.md` "Google Drive links", "Only some files from inside a
ZIP", `docs/options.md` "Archives", `docs/ARCHITECTURE.md` "Engine" (the parts on `sites/`, folders, hub, remote ZIP,
repair), `docs/browser-integration.md` "Right-click", "Images on this page". Plan: grabber and archive rows, D4-sites
rows, the context menu row.

## Build

- **Grabber**: links of the current tab, of the selection, of a list file, of the clipboard. Page links come from the
  Automation World (`Libraries/Automation/src/automation_world.js`: add a `collectLinks` that returns href, text,
  type hints, image and media sources). Packages grouped by name (split archives `.part1.rar`, `.7z.001`, `.r00`
  together; same stem), each with a folder and ticks; filters by type and size; "look up" probes links in parallel
  (size, name, online) with a cap on concurrent probes.
- **Folders**: FTP folders (MLSD, else LIST) and HTTP index pages ("Index of"), breadth first, with depth, folder and
  file limits; entries must be plain names inside the folder (no `..`, no other host, no query). A package tree
  mirroring the folders.
- **Hugging Face and GitHub**: models, datasets, folders at a revision (resolve to a commit, page through the tree
  API, `Link: rel=next`), GitHub releases and tags; paths validated as plain relative names; file addresses built from
  repo, commit and path, never taken from the answer; the published SHA-256 becomes the checksum. Hugging Face token
  from site logins, sent only to Hugging Face's own hosts.
- **Google Drive** files (confirm pages, virus-scan warning, Docs/Sheets/Slides exports), shared folders; **MediaFire**,
  **Rapidgator** (fresh link from the origin tab when an address expires), **LuluStream** (form posts with a growing
  pause and a cap), **gofile**, **archive.org** storage nodes. Each a module with pure parsing functions tested on saved
  sample pages you write yourself, and lab fakes for end-to-end tests. Expired addresses are refreshed from the origin
  page at most once per expiry.
- **Click'n'Load 2**: a listener on 127.0.0.1:9666 (off by default, setting), `/flash/addcrypted2` (AES-128-CBC with
  the key from the `jk` function: evaluate it with the same small JS interpreter D2-net uses), `/flash/add`; size
  limits; Host and Origin checks; every package asks the person before it is added.
- **Remote ZIP**: read the end of a ZIP on a server (EOCD, ZIP64), list entries, download the chosen ones with one
  ranged request each, inflate stored and Deflate entries, check CRC-32, write through the extractor's safe writer.
  Parsers are pure, bounded (table size, entry count, name length) and refuse overlapping entries. Add a `cargo fuzz`
  target for the parser.
- **Extraction** (`DownloadExtract`): zip, tar, tar.gz, tar.xz, gz and xz unpacked by our own code; 7z and RAR handed to
  the 7-Zip program found on the system (find `7z`, `7zz`, `7za`); split archives; password list tried in order (keychain); safe paths (no
  absolute, no `..`, no links out of the folder, a staging folder then move); delete the archive after (option).
- **Archive tests** when finished (zip in process, others with `7z t`); a damaged ZIP's broken entries become ranges to
  fetch again: the download goes back to a part file with only those ranges left (repair), then verifies.
- **Context menus**: link: "Download link", "Download link to...", "Add all links to grabber"; image: "Download
  image"; page: "Download all links", "Download all images"; selection: "Download links in selection". Keep Ladybird's
  own entries and order (`UI/Qt/ContextMenus.cpp`) and add ours as a group after them.

## UI

Link grabber panel (packages tree with expand/collapse motion, checkboxes, filters, lookup states per row as a
shimmer then the size), ZIP preview list, extraction progress on the row, archive password sheet, Archives settings
page, Click'n'Load ask sheet.

## Check

Fuzz the ZIP parser for 10 minutes. Lab tests for each site fake, folders (hostile and huge trees), HF and GitHub fakes
(gated repo, hostile paths, wrong digest, rate limits), remote ZIP (ZIP64, overlapping, no ranges), extraction of
hostile archives (zip slip, symlinks). Real window: grab links from a real page with many links (Wikipedia list page),
an FTP folder from the lab, a GitHub release (real, small one), screenshots.
