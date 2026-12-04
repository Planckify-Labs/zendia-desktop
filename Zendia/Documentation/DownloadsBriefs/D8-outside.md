# D8: Reaching downloads from outside

**Decision (user, 2026-12-04): remote control and headless mode are not built.** Zendia is a browser, not a NAS
service; a LAN server with pairing was the largest attack surface for little use. Build the command line, automation
(MCP and plugins) and aria2 RPC (off by default, loopback only). QA marks the remote and headless rows "dropped".

After D3. Can be split: D8a (command line, automation and MCP, headless) and D8b (aria2 RPC, remote control).

## Read

MDM: `docs/command-line.md`, `docs/ai-assistants.md`, `docs/aria2-rpc.md`, `docs/remote-control.md`,
`docs/server.md`, `docs/automation-api.schema.json` (as a description of what an automation API covers; write our own
schema). Plan: the "Reaching downloads from outside" rows. Also `Zendia/Services/AgentServer/src/tools.rs` and
`Libraries/ModuleApi` for how agents and plugins call commands.

## Build

- **Command line**: `zendia --download <url>... [--folder D] [--queue Q] [--start|--later]` hands the URLs to a running
  Zendia (the existing single-instance channel) or starts one. `zendia-download-cli` (a small binary): headless
  downloads with progress (`get`, `resume`, `list`, `pause`, `video`, `torrent`), `--json` output, exit codes. It uses
  DownloadServer directly when no Zendia runs.
- **Automation**: every `download.*` command and event reachable by agents and plugins with permissions:
  AgentServer MCP tools (`downloads_list`, `downloads_add`, `downloads_control`, `downloads_video_lookup`), Module API
  contributions for plugins, a capability that the person grants.
- **aria2 JSON-RPC** (off by default): HTTP and WebSocket on 127.0.0.1:6800, `token:` secret, Host and Origin checks,
  the `aria2.*` and `system.*` methods aria2 front ends use (addUri, addTorrent, addMetalink, remove, pause, unpause,
  tellStatus, tellActive, tellWaiting, tellStopped, getGlobalStat, changeOption, changeGlobalOption, getVersion,
  multicall, listMethods) and the `onDownload*` notifications. Map to our commands. Test with AriaNg.
- **Remote control** (off by default): an HTTPS server on the LAN with a self-signed certificate, pairing by a short
  code shown in Zendia using SPAKE2 (so the code never crosses the network), device tokens (revocable list), mDNS
  discovery, a small responsive web page (served from our own files, our own design) to add and control downloads,
  "send to device" between two Zendias. Every request becomes a command with the device's permissions.
- **Headless**: `zendia --headless-downloads` runs the core and DownloadServer without a window and serves the
  remote page (a server or NAS use); a sample systemd unit and Dockerfile in `Zendia/Meta/`.

## UI

Remote settings page (on/off, pairing sheet with the code and a countdown ring, paired devices with revoke), aria2
RPC settings (port, secret with copy, allowed origins), Automation permissions page. Motion as elsewhere.

## Check

CLI tests (exit codes, JSON), aria2 RPC tests against its documented answers plus a session with AriaNg, MCP tool
tests in AgentServer, pairing tests (wrong code fails, token revocation), real: a phone or a second browser on the
LAN pairs and adds a download (if no device is available, a second headless Zendia does).
