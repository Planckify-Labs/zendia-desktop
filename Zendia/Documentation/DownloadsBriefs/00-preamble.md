# Shared preamble for every downloads phase

Paste this first, then the phase brief.

You are working on Zendia, a Ladybird fork with a Rust/Freya UI, in
`/home/cstralpt/cgx-translation-research/ladybird` (or the git worktree you were started in; then use the same paths
inside it). You are building one phase of the download manager port.

## Read first, fully

1. `Zendia/Documentation/AgentGuide.md`: rules, Freya 0.5.4 traps, builds and caches, the full verification routine,
   reporting. Everything in it applies.
2. `Zendia/Documentation/Downloads.md`: the plan, and `Zendia/Documentation/DownloadsBriefs/README.md` for the order of
   phases and the working folder. Your phase's rows in "Feature inventory", "Surfaces", "Phases" and
   "Acceptance for every phase".
3. `Zendia/Documentation/Architecture.md`: "Design rules", "Processes", "Where state lives", "Sandboxing".
4. What earlier download phases built: `git log --stat -15 -- Zendia/Libraries/Download* Zendia/Services/Download*
   Zendia/Services/TorrentServer Zendia/Libraries/BrowserCore/src/downloads*`, then those files.

## References

- MDM's user documentation is in `/home/cstralpt/cgx-translation-research/ladybird/.dlport/ref/mdm/` (`docs/*.md`,
  `docs/ARCHITECTURE.md`, `README.md`, `ROADMAP.md`, `CHANGELOG.md`): what MDM does and how it is designed.
- yt-dlp's full tree is in `/home/cstralpt/cgx-translation-research/ladybird/.dlport/ref/yt-dlp/`.

## Rules for this work

- Touch only `Zendia/`, except files the phase brief names. Every upstream file you change gets an entry in
  `Zendia/FORK.md` with the reason, and `Zendia/Meta/fork-surface.sh` must pass. `Libraries/HubProtocol/messages.txt`
  may get the messages the brief names.
- No git commands that change history or the index (no commit, add, stash, reset, checkout). The user commits.
- Freya is 0.5.4. Read its API from `~/.cargo/registry/src/*/freya*-0.5.4/`, not from memory.
- The core owns state: the download list, queues, settings and rules live in `Libraries/BrowserCore`. Freya keeps view
  state only. Every action is a typed `download.*` command with a `CommandDescriptor`. Every change reaches views as
  an event that `BrowserModel::apply_event` applies.
- Network, disk and helper work runs in `Services/DownloadServer` (or `Services/TorrentServer`), never in the UI process.
- Every new surface gets motion: open and close, rows entering and leaving, progress that eases, state changes that
  cross-fade, hover and press feedback, drag feedback. Use the existing animation helpers in `UI/Freya/src/ui/kit` and
  the timings of nearby surfaces. Floating UI uses the fixed overlay levels in `ui/theme/mod.rs`. Hover uses
  `on_pointer_over`/`on_pointer_out`.
- Build with `CARGO_INCREMENTAL=0` and always `--skip-upstream` unless the brief says the upstream build is needed. Never
  delete build caches. If the disk gets tight, stop and say so in your report.
- Tests: pure logic gets unit tests; engine behaviour gets tests against `zendia-download-lab` (the lab server) with
  faults; commands get BrowserCore tests.

## Report

End with a report, as `AgentGuide.md` "Reporting" says, that also has:

- a table of every inventory row of your phase: done, partly done (what is missing), or not done (why);
- the upstream files you changed;
- screenshots under `.dlport/shots/<phase>/` (in the main checkout's root, git-excluded), each named for its state;
- save the report itself as `.dlport/reports/<phase>.md` in the main checkout;
- what the next phase must know: new commands, events, protocol messages, settings keys, file formats.
