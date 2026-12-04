# D2-net: Network, FTP and capture rules

After D0, in parallel with D1 (separate worktree). You own `Libraries/DownloadEngine/src/{net,dns,proxy,tls,ftp}/`
and implement the `Connector` trait D1 writes in `src/connect.rs` (if it is not there yet, write it yourself with
exactly this signature: `async fn connect(&self, host: &str, port: u16, tls: TlsMode) -> Result<Box<dyn Stream>>`, and
say so in the report).

## Read

MDM: `docs/connections-and-speed.md` "Site rules", "Through your VPN only", "The DNS"; `docs/options.md`
"Connection", "Proxy / Socks", "Sites Logins"; `docs/adding-downloads.md` "FTP and FTPS"; `docs/troubleshooting.md`
the two HTTPS sections; `docs/browser-integration.md` "What it takes", "Files the browser would open", "Keys to force
or prevent capture". Plan: rows tagged D2-net and the capture rules row.

## Build

- **Proxy**: none, system (env vars, GNOME/KDE settings via the portal, Windows and macOS system proxy), HTTP, HTTPS
  (CONNECT), SOCKS4, SOCKS4a, SOCKS5 with auth; PAC scripts (fetch, evaluate in a small JS interpreter such as `boa`,
  cache, `FindProxyForURL` with the standard helpers). A per-site proxy from site rules.
- **DNS**: system resolver; a custom server; DNS over TLS; DNS over HTTPS (`hickory-resolver`). Happy Eyeballs between
  IPv4 and IPv6; a dead address is skipped quickly and remembered briefly so new connections do not stall on it.
- **Adapter binding and kill switch**: bind every socket to a chosen network interface (Linux `SO_BINDTODEVICE`, macOS
  `IP_BOUND_IF`, Windows interface index); when the interface goes away or loses its address, pause every download
  with a clear reason instead of falling back to another route. Watch interface changes.
- **TLS**: rustls with the system roots plus Mozilla's (`webpki-roots`); errors that say which: untrusted issuer,
  expired, name mismatch, no roots on this system.
- **Browser-like retry**: when a site's bot check refuses the engine (403/503 with a challenge page), fetch once
  through Ladybird itself: the core asks the Hub to download that URL in a hidden view or through `FileDownloader`,
  with the page's cookies. Then adopt the result if the server allows ranges, else let the Hub finish it as a page-owned
  download. Document the flow in the report.
- **FTP and FTPS** (`suppaftp` or your own, with rustls): explicit `AUTH TLS` and implicit (990), passive and active,
  `SIZE`, `MDTM`, `REST` + `RETR` per segment on pooled control sessions, so the planner and workers of D1 drive FTP
  like HTTP. Logins from site logins.
- **Site rules and site logins** in the core: by host pattern, a User-Agent, extra headers, connection count, proxy,
  browser-like connection, login (secret in the system keychain via `keyring` or Secret Service, the core holds only a
  handle). Passed in the download spec.
- **Capture rules** in the core: whether a page download is taken by the engine (on by default for everything but
  types the browser displays itself), file types always taken or never taken, sites never taken, minimum size,
  Alt+click forces, Shift+click skips (pick keys free in `standard.toml`). The D0 seam's offer handler applies them.

## UI

Settings pages (Settings, a new "Downloads" group): Connection (connections per download, retries, timeouts),
Proxy and DNS, Network adapter (list of adapters, the kill switch), Site rules (list with add/edit sheet), Site logins,
Capture. They use the controls in `ui/settings/controls.rs` and its motion.

## Check

Lab tests: SOCKS5 and HTTP proxy (run a tiny proxy in the lab), PAC selection, DoH against a local resolver, an
interface going down under binding (a dummy interface or a network namespace), FTP and FTPS downloads with segments
and resume (extend the lab with an FTP server; `libunftp` is MIT/Apache). Real window: settings pages, screenshots;
capture rules visibly route a page download to the engine or to the page.
