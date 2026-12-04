# QA: the whole download manager

After every phase is merged. Do not write features; file what you find.

## Read

`Zendia/Documentation/Downloads.md` (all), every phase report in `.dlport/reports/`, MDM's `docs/` for expected
behaviour, `AgentGuide.md` "Verifying".

## Do

1. Walk the "Feature inventory" row by row in the real window (Xvfb, `FREYA_RENDERER=software`), against the lab
   server, its fakes and the real sites the phase briefs named. For each row: pass, fail (steps, expected, actual,
   screenshot), or not testable here (why).
2. Every surface in both themes, every state, motion checked as frame series (open, close, rows in and out, progress
   easing, state cross-fades). Anything that jumps instead of moving is a finding.
3. Crash and restart: kill DownloadServer and TorrentServer mid-work; quit Zendia mid-work; power-cut simulation (kill
   -9 everything) then start: nothing lost, everything resumes.
4. Hostile input: a server sending a wrong range, an endless redirect loop, a huge header, a ZIP bomb into extract, a
   torrent with `../` names, a playlist of 10,000 items. Nothing crashes the UI; limits hold.
5. Benchmark on the lab server (1 GiB loopback; 50 ms latency; 1% loss): Zendia vs `curl` vs `aria2c -x16` vs
   Ladybird's `FileDownloader`. Table in the report.

## Report

`.dlport/reports/QA.md`: the inventory table with results, the findings ranked, the benchmark, screenshots.
