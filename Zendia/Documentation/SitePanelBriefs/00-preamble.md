# Shared preamble for every site panel run

Paste this first, then the brief.

You are working on Zendia, a Ladybird fork with a Rust/Freya UI, in
`/home/cstralpt/cgx-translation-research/ladybird` (or the git worktree you were started in; then use the same paths
inside it). You are finishing one part of the site panel port: the popover that opens from the sliders button at the
end of the address bar.

## The bar

The user wants the port **identical to the old Zendia** in behaviour, look and text: "byte to byte identical features,
make sure nothing left". The old Zendia is a Firefox/Zen fork. Every difference from it is a defect unless
`Zendia/Documentation/SitePanelParity.md` lists it under "Approved differences". Do not invent features, wording or
layout; read them off the fork.

## Read first, fully

1. `Zendia/Documentation/AgentGuide.md`: rules, Freya 0.5.4 traps, builds and caches, the full verification routine,
   reporting. Everything in it applies.
2. `Zendia/Documentation/SitePanelParity.md`: the whole document. "The fork, control by control" is the target; your
   brief names the `SP-` rows you own.
3. `Zendia/Documentation/Architecture.md`: "Design rules", "Processes", "Where state lives".
4. The panel as it is now: `UI/Freya/src/ui/chrome/address_bar/site_panel.rs`, `Libraries/BrowserCore/src/site_info.rs`,
   and the site commands in `Libraries/BrowserCore/src/commands.rs` and `stub.rs` (search `Site`).

## The fork

Everything about the old fork is inside the repo, in the git-excluded `.sppanel/ref/` at the root of the main checkout
(`/home/cstralpt/cgx-translation-research/ladybird/.sppanel/ref/`; a worktree run uses that absolute path):

- `fork/`: the old Zendia build itself (release 0.2.0b). Its Firefox UI sources are in `fork/browser/omni.ja` and
  `fork/omni.ja` (zips; unzip them into your own scratch folder and read `chrome/browser/content/browser/`,
  `modules/` and `localization/en-US/`).
- `shots/`: reference shots of the fork, dark theme, 1600×1000. The parity doc names them (`18-permissions-dark.png`
  and so on).
- `tools/`: drives the fork live on a virtual display: start it, run chrome JavaScript in it, click, type, take shots.
  Read `tools/README.md`. Use it whenever a shot or the source does not settle a question, and for the side-by-side
  check. Use your own `FORK_DISPLAY`, `FORK_MARIONETTE_PORT` and control port if another run might use the defaults.

The Zen and Zendia sources of the fork are in `/home/cstralpt/zendia/src/`. The site panel is
`src/zen/urlbar/ZenSiteDataPanel.sys.mjs`; the parity doc's "Evidence" table lists every other file.

## Rules for this work

- Touch only `Zendia/`, except the upstream files your brief names. Every upstream file you change gets an entry in
  `Zendia/FORK.md` with the reason, and `Zendia/Meta/fork-surface.sh` must pass. New Hub messages go through
  `Libraries/HubProtocol/messages.txt`. Keep each upstream seam generic and small.
- No git commands that change history or the index (no commit, add, stash, reset, checkout). The user commits.
- Freya is 0.5.4. Read its API from `~/.cargo/registry/src/*/freya*-0.5.4/`, not from memory. Call hooks only at the
  top of `render`, never in helper functions.
- The core owns state. Site permissions, exceptions, bookmarks and extension order live in `Libraries/BrowserCore`.
  Freya keeps view state only (open, hovered, cursor). Every action is a typed command with a `CommandDescriptor`;
  every change reaches views as an event that `BrowserModel::apply_event` applies.
- Every surface gets the fork's motion: open and close, hover and press scales, cross-fades. Use the helpers in
  `UI/Freya/src/ui/kit` (`PopupPresence`, `use_interactive_feedback`, `StaggeredRow`) and the fixed overlay levels in
  `ui/theme/mod.rs`. Hover uses `on_pointer_over`/`on_pointer_out`.
- Icons come from Zendia's own set (`Documentation/IconGuide.md`): ask for a meaning, and draw a missing one in
  `Meta/icons/interface.py`. The Zen placeholders this brief once copied were replaced on 2026-12-05.
- Text is the fork's, word for word, including capitalisation and ellipses. The parity doc quotes it; the ftl files
  in the fork and in `omni.ja` have the rest.
- The panel's vim navigation (`on_global_key_down` in `site_panel.rs`) lists the panel's controls as slots. Keep it in
  step with anything you add or remove.
- Build with `CARGO_INCREMENTAL=0`, always `--skip-upstream` unless your brief says an upstream build is needed. Never
  delete build caches. If the disk gets tight, stop and say so in your report.
- Tests: core logic and commands get BrowserCore tests; view logic that can be pure gets unit tests.

## Verify

Follow `AgentGuide.md` "Verifying" in full. Then put the port and the fork side by side for every state your brief
covers: the same page, the same clicks, both themes. Take a shot of each on both sides and look at them together.
A difference you cannot fix goes in the report with both shots.

## Report

End with a report, as `AgentGuide.md` "Reporting" says, that also has:

- a table of every `SP-` row your brief owns: done, partly done (what is missing), or not done (why);
- the upstream files you changed and the `FORK.md` entries;
- screenshots under `.sppanel/shots/<brief>/` in the main checkout's root, port and fork side by side, each named for
  its state;
- the report itself saved as `.sppanel/reports/<brief>.md` in the main checkout;
- what later briefs must know: new commands, events, Hub messages, model fields, settings keys.

Then update `Zendia/Documentation/SitePanelParity.md`: strike through the rows you finished and add ✓, as
`VimParity.md` does.
