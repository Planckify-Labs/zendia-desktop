# Site panel briefs for coding agents

These briefs finish the site panel port that `../SitePanelParity.md` describes. The panel's own content was fixed
directly on 2026-12-02 (the `SP-` rows marked done there). What is left is here, one agent run per brief (agy, or any
coding agent): paste `00-preamble.md`, then the brief.

| File | Covers |
| --- | --- |
| `00-preamble.md` | Rules every run follows: what to read, the fork as the target, how to drive the fork, the report |
| `S0-panel-check.md` | The live side-by-side check of the panel fixes made on 2026-12-02, and fixing what it finds |
| `S1-site-controls.md` | Per-site permission store for all 21 kinds, persisted and enforced where the engine can; Tracking Protection exceptions in the content blocker; rows for permissions in use; reader view availability and active state (SP-15, SP-19, SP-20, SP-21, SP-60, SP-61) |
| `S2-extension-menu.md` | The extension tile's right-click menu: the extension's own items, site access, Move Up/Down, Report, the Remove confirmation (SP-24 to SP-28) |
| `S3-bookmark-panel.md` | The add/edit bookmark panel and the "Saved to bookmarks" toast (SP-02, SP-40) |
| `S4-screenshots.md` | The screenshot tool: select, element hover, region, visible and full page, preview, copy, download (SP-52) |
| `S5-page-info.md` | The Page Info window with its four tabs, opened by "More" and "All Site Settings" (SP-08, SP-50, SP-64) |
| `S6-clear-data.md` | The clear cookies and site data confirmation and the per-domain clearing seam (SP-51, SP-62) |
| `S7-identity-popup.md` | The identity popup opened by the security pill, with the TLS seam (SP-16, SP-30, SP-63) |
| `QA.md` | Every row of `SitePanelParity.md` checked against the fork, side by side |

## Order

| Step | Runs (parallel within a step) |
| --- | --- |
| 0 | S0 (done by Claude on 2026-12-02; run it again only if the panel changes before S1) |
| 1 | S1, S2, S3, S4 |
| 2 | S5, S6 (S5's Permissions tab reads S1's store; S5's Security tab has S6's "Clear Cookies and Site Data" button, so S5 leaves a call to S6's command) |
| 3 | S7 ("More information" opens S5's Security tab) |
| 4 | QA |

Parallel runs each use their own git worktree and Xvfb display numbers, and share `CARGO_TARGET_DIR` with the main
checkout (`../AgentGuide.md` "Builds and caches"). S1 and S2 both touch `stub.rs`, `commands.rs` and `events.rs`:
keep those edits additive (new match arms, new variants at the end of their groups).

## The working folder

`.sppanel/` at the repo root is git-excluded:

- `ref/fork/`: the old Zendia build (hard links to `~/.local/opt/zendia/zendia`, so it takes no extra disk).
- `ref/shots/`: the fork's reference shots. `ref/tools/`: the tools that drive the fork (`ref/tools/README.md`).
- `reports/<brief>.md`: each run's final report. `shots/<brief>/`: its screenshots.

Everything a run needs is in the repo, so a sandboxed agy instance (which sees only the launch folder, `~/zendia` and
cgx-webext) has it all. To recreate `ref/` on another machine: `cp -al ~/.local/opt/zendia/zendia .sppanel/ref/fork`,
and copy `~/zendia-reference-shots/site-panel/` to `ref/shots/` with its `tools/` moved to `ref/tools/`.

## Before you launch

- **The tree must build.** Run `cargo build -p zendia` in `Zendia/` first; if it fails outside these briefs' files
  (another run's half-done work), finish or fix that first.
- **Disk.** `/home` was 98 % full. Each worktree run adds build output to the shared target; check `df -h /home`.
- **Commit first** (or start worktrees from a commit that has it): the panel fixes and these docs are uncommitted on
  `dev`, and S1 to S7 build on them.

## Launching a run

From the repo root, one run per brief (see `../AgentGuide.md` and the agy notes for worktree runs):

```sh
cat Zendia/Documentation/SitePanelBriefs/00-preamble.md Zendia/Documentation/SitePanelBriefs/S1-site-controls.md > /tmp/s1.txt
AGENTPOD_SANDBOX=none CARGO_HOME=$HOME/.cargo RUSTUP_HOME=$HOME/.rustup CARGO_INCREMENTAL=0 \
  ~/.local/bin/agy1 --dangerously-skip-permissions --model "Gemini 4 Carbon (High)" --output-format stream-json \
  -p "$(cat /tmp/s1.txt)" > .sppanel/reports/S1.log 2>&1 &
```

The final report is `grep '"event":"result"' .sppanel/reports/S1.log | jq -r .result`; a stopped run resumes with
`-r <conversation id>` from the log's `init` event.
