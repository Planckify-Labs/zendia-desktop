# Performance

What we measure, how, and where Zendia stands. On 2026-12-22 we recorded it, fixed what stood out, and recorded it
again. Compare later changes with `Tests/Performance/Results/2026-12-22-after-fixes.json`; the state before the fixes is
in `2026-12-22-baseline.json` beside it.

## Measuring

```sh
Zendia/Meta/zendia.py build
Zendia/Tests/Performance/perf.py install ~/zendia-perf/copy
Zendia/Tests/Performance/perf.py run --prefix ~/zendia-perf/copy --out after.json            # about 6 minutes
Zendia/Tests/Performance/perf.py compare Zendia/Tests/Performance/Results/2026-12-22-after-fixes.json after.json
```

- Name suites to run only those: `size startup ui page memory idle engine`.
- `engine` also needs `--speedometer DIR`, a checkout of `github.com/WebKit/Speedometer`, branch `release/3.1`.
- Leave the machine alone while it runs. A build, or even a search through the source, shows in the start-up numbers.
- Use the same power profile as the baseline (`power-saver`, on mains). `compare` warns when it differs.
- `compare` lists only changes larger than the noise between runs of the same build; `--all` lists everything.
- For a small change, keep an install of the old build and measure old and new in turns. What else the machine does
  moves the numbers more from one hour to the next than most changes do.

It needs `kwin_wayland`, `dbus-daemon`, `unshare` and Python's `gi`. Everything happens on a hidden desktop: KWin with a
virtual 1600x1000 screen at 60 Hz, drawing on the real GPU, with its own keyboard, mouse, session bus and throwaway
profiles, and no internet. It touches neither your desktop nor your profile.

The numbers come from Zendia itself: `ZENDIA_PERF_LOG=<file>` makes it log start-up marks, each frame, key times (never
which key) and page frames (`UI/Freya/src/perf.rs`). Without the variable nothing is logged.

## Before and after the fixes

Commit `b693833ac4b` plus the performance log, without and with the fixes. Ryzen 7 8845HS, Radeon 780M, 12 GB, Linux
7.3.7, `power-saver`, on mains. New profile, vim mode off, no extensions, ad blocking off. Medians.

### Starting, quitting and size

| | Before | After |
| --- | --- | --- |
| Warm start: engine ready | 139 ms | **116 ms** |
| Warm start: first frame | 264 ms | 241 ms |
| Warm start: answers a key | 314 ms | 291 ms |
| Cold start: first frame | 850 ms | 808 ms |
| Start of the engine when no settings portal answers | 858 ms | **102 ms** |
| Quitting, until the process is gone | 2342 ms | **134 ms** |
| Installed size | 749 MB | **464 MB** |

### UI response

"Answer" is from the key to the first new frame, "slowest frame" the UI's work in it. A frame has 16.7 ms at 60 Hz.

| Action | Answer | Slowest frame |
| --- | --- | --- |
| Open the command palette | 12 -> 15 ms | 13 -> 15 ms |
| Search in the palette | 13 -> 15 ms | 9 -> 14 ms |
| Open the new-tab bar | 9 -> 12 ms | 11 -> 11 ms |
| Open the app menu | 11 -> 13 ms | 12 -> 13 ms |
| Open the library | 16 -> 15 ms | 14 -> 13 ms |
| Toggle compact mode | 12 -> 13 ms | 12 -> 11 ms |
| Switch tabs | 15 -> 14 ms | 13 -> 12 ms |

Late frames are at most 1 % before and after, and moving over the sidebar runs at 60 fps.

Searching in the palette of a browser that has just started, 66 keys on each build, measured in turns:

| | Before | After |
| --- | --- | --- |
| Keys with a frame over 16.7 ms | 15 | **8** |
| Answer, median / 90th percentile | 10.5 / 27.4 ms | 10.8 / **17.9 ms** |
| Slowest first frame | 33 ms | **23 ms** |
| UI work for a key | 66 ms | **44 ms** |

### Left open, pages and memory

| | Before | After |
| --- | --- | --- |
| Palette left open: CPU, of one core | 12 to 20 % | **8.6 %** |
| Palette left open: GPU | 7 to 10 % | **4.4 %** |
| Palette left open: frames a second | 19 to 32 | 14.5 (the text cursor's fade) |
| App menu left open: frames a second | 22 | **0** |
| Nothing open, or a page: frames a second | 0 | 0 |
| Loading a frame inside a page | 21.3 ms | **15.0 ms** |
| Key in a page to the screen | 14.3 ms | 13.2 ms |
| Loading a 250 KB page from this machine | 145 ms | 148 ms |
| Speedometer 3.1, two runs | 9.2, 9.2 | 9.3, 9.1 |
| Memory: nothing open / 10 tabs / 9 closed again | 338 / 894 / 386 MB | 337 / 875 / 390 MB |

## What was fixed

1. **Open glass never stopped drawing.** Pieces of glass that read their background out of step kept asking for each
   other's extra frame. All of them now read in the same catch-up frame, and then the window rests
   (`ui/liquid_glass/adapt.rs`).
2. **Half the installed size was debug data.** `zendia.py package` strips it. The symbol tables stay, for crash reports.
3. **The Hub crashed on every quit.** `MediaSessionPlatformBackendInUI` used the application after it was gone, which
   took 1.3 s of backtrace and core dump and skipped the rest of the shutdown. The other second was librqbit's fixed
   pause, now skipped when there are no torrents. `live_hub_exits_cleanly_with_a_media_session` guards it.
4. **The palette was slow the first time it took a new height**, since the maps of the glass's edge were computed for
   every pixel. The flat middle is skipped and big maps are drawn on two threads (`maps.rs`): 28 to 8 ms at the
   palette's size, byte for byte the same. Glass also reads its background in one request to the GPU instead of up to
   nine.
5. **Start-up waited for the desktop's settings.** It now waits at most 100 ms, and tells the Hub of a later answer.
6. **The page runtime was compiled anew for every frame of a page.** It is over half a megabyte. A process now compiles
   it once (`html/zendia_worlds.rs`).

One trade: glass that rests has to read its background again in the first frame after a key. An ordinary key in the
palette therefore costs 2 to 5 ms more than before, still within a frame at 60 Hz. On a 120 Hz screen it can take one
refresh more.

## What was no problem

- **Network processes that outlive their tabs.** Ladybird keeps a site's process for 60 s in case it is needed again
  (`idle_site_request_server_timeout`). 5 s after closing the tabs 5 were left, after 65 s only the 2 in use.
- **Late frames while typing.** Most were the text cursor beginning to fade some time after a key. The harness now
  counts a gap only if the UI was working in it.
- **Speedometer's `TodoMVC-jQuery`** takes 690 to 770 ms in any run, and the other tests much less. Its profile is flat:
  the largest function has 3.7 %. A better score needs a faster engine, not one fix.

## How far to trust it

- Runs of the same build differ by about 2 % for warm starts, settling times and quitting; by up to 26 % for cold and
  first-ever starts; by a few ms for answers; and by up to 40 % for single Speedometer tests. `NOISE_BY_UNIT` and
  `noise` in `perf.py` hold the limits.
- Before the fixes, how often open glass redrew depended on how far out of step its pieces were, so it differed per run.
- The baseline was recorded again after the harness learned to count swapped memory and to tell late frames from pauses.
- The compositor is KWin, not Hyprland, and "on screen" means handed to the compositor: the display's own delay is not
  in it.
- Not measured yet: extensions and ad blocking, long sessions, video, downloads, touchpad gestures, vim mode, battery
  drain, macOS and Windows.
