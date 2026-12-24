# Performance

What we measure, how, and where Zendia stands. On 2026-12-22 we recorded the first baseline and fixes; on 2026-12-25 we
ran a full-stack startup, memory, high-refresh, and UI optimization pass and recorded before and after again. Compare
later changes with `Tests/Performance/Results/2026-12-25-after-optimizations.json`; its baseline is in
`2026-12-25-baseline.json`, and the earlier 2026-12-22 pair stays beside them.

## Measuring

```sh
Zendia/Meta/zendia.py build
Zendia/Tests/Performance/perf.py install ~/zendia-perf/copy
Zendia/Tests/Performance/perf.py run --prefix ~/zendia-perf/copy --out after.json            # about 6 minutes
Zendia/Tests/Performance/perf.py compare Zendia/Tests/Performance/Results/2026-12-25-after-optimizations.json after.json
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

## 2026-12-25: Full-stack optimization pass

Base commit `70dbee71ed5`, before (`2026-12-25-baseline.json`) and after (`2026-12-25-after-optimizations.json`). Ryzen
7 8845HS, Radeon 780M, 12 GB, Linux 7.3.7, `power-saver`, on mains. Virtual 1600x1000 at 60 Hz (KWin), new profile, vim
mode off, no extensions, ad blocking off. Medians.

### Starting, quitting and size

| | Before | After | Delta |
| --- | ---: | ---: | ---: |
| First-ever start: first frame | 692.1 ms | **527.4 ms** | −23.8% |
| First-ever start: answers a key | 872.6 ms | **552.2 ms** | −36.7% |
| Cold start: engine ready | 335.4 ms | **221.9 ms** | −33.8% |
| Cold start: window created | 561.7 ms | **384.1 ms** | −31.6% |
| Cold start: first frame | 626.3 ms | **435.1 ms** | −30.5% |
| Cold start: answers a key | 818.0 ms | **449.1 ms** | −45.1% |
| Cold start: longest stall | 165.5 ms | **0.0 ms** | −100.0% |
| Warm start: Hub spawned | 45.6 ms | **37.2 ms** | −18.4% |
| Warm start: engine ready | 181.1 ms | **76.9 ms** | −57.5% |
| Warm start: window created | 296.0 ms | **211.1 ms** | −28.7% |
| Warm start: first frame | 349.1 ms | **252.2 ms** | −27.7% |
| Warm start: answers a key | 411.9 ms | **260.3 ms** | −36.8% |
| Warm start with page: first frame | 340.6 ms | **260.1 ms** | −23.6% |
| Warm start with page: page shown | 453.0 ms | **378.8 ms** | −16.4% |
| Quitting: services stopped | 109.2 ms | **23.0 ms** | −78.9% |
| Quitting: Hub stopped | 119.4 ms | **33.1 ms** | −72.3% |
| Quitting: process ended | 134.1 ms | **51.7 ms** | −61.5% |
| Installed size | 472.5 MB | 472.9 MB | +0.1% |

### UI response

| Action | Answer | Slowest frame | Notes |
| --- | --- | --- | --- |
| Open the command palette | 18.7 -> 17.6 ms | 17.8 -> 16.0 ms | done 793.6 -> **702.8 ms** (−11.4%) |
| Search in the palette | 19.0 -> **13.4 ms** | 18.0 -> **12.0 ms** | keys over 16.7 ms: 70.37% -> **3.70%** (−94.7%) |
| Type in the palette | 18.6 -> **11.7 ms** | 17.7 -> **10.7 ms** | done 30.0 -> **12.1 ms** (−59.9%) |
| Open the new-tab bar | 10.8 -> 13.3 ms | 15.0 -> **11.8 ms** | done 809.1 -> **710.6 ms** (−12.2%) |
| Open the app menu | 14.2 -> 14.4 ms | 21.0 -> **16.2 ms** | late frames 4.62% -> **2.48%** (−46.2%) |
| Open the library | 23.7 -> 21.1 ms | 22.2 -> 21.2 ms | |
| Toggle compact mode | 17.9 -> 16.3 ms | 15.7 -> 16.2 ms | done 313.4 -> **235.2 ms** (−24.9%) |
| Switch tabs | 17.2 -> 16.1 ms | 15.6 -> 13.8 ms | p95 work 6.68 -> **4.21 ms**, late frames 0.21% -> **0.0%** |
| Open a new window | created 59.8 -> **42.3 ms** | first frame 75.8 -> **48.9 ms** | −35.4% first frame |
| Hover sidebar | 60.5 -> **61.5 fps** | 7.1 -> **4.7 ms** | −33.4% slowest frame |
| UI stalls over 50 ms / longest stall | 1 -> **0** | 206.7 -> **0.0 ms** | −100.0% |

### Left open, pages and memory

| | Before | After | Delta |
| --- | ---: | ---: | ---: |
| Empty: total RAM / Zendia UI / VRAM | 339.5 / 86.0 / 95.1 MB | **304.4 / 77.8 / 63.2 MB** | −10.3% / −9.5% / **−33.5%** |
| Empty: processes | 11 | **6** | −45.5% |
| 10 tabs: total RAM / Zendia UI / VRAM | 910.7 / 96.4 / 297.4 MB | **861.1 / 83.3 / 206.5 MB** | −5.4% / −13.7% / **−30.6%** |
| 10 tabs: processes | 30 | **23** | −23.3% |
| 9 tabs closed: total RAM / `net` / VRAM | 404.8 / 57.3 / 99.4 MB | **326.7 / 17.6 / 89.7 MB** | **−19.3%** / **−69.2%** / −9.7% |
| 9 tabs closed: processes | 21 | **7** | **−66.7%** |
| Idle (empty / page): wakeups per second | 30.9 / 25.6 | **22.2 / 18.9** | −28.2% / −26.2% |
| Palette left open: CPU (of one core) | 8.9 % | **1.5 %** | −83.1% |
| Palette left open: wakeups per second | 167.5 | **42.5** | −74.6% |
| Palette left open: GPU busy | 4.54 % | **0.58 %** | −87.3% |
| Palette left open: frames per second | 15.3 | **1.9** | −87.6% |
| Page scroll: frames per second | 59.20 fps | **59.81 fps** | +1.0% |
| Page load: DCL / Load | 157.8 / 159.1 ms | **120.2** / 160.9 ms | −23.8% / +1.1% |

### What changed in 2026-12-25

1. **Pipelined boot and zero Frame-1 stalls.** Graphical Hub launches defer spawning `Compositor` and `RequestServer`
   (and delay the 24-hour automatic filter-list check by 60 s) until right after `hub_initialize` replies, overlapping
   helper start-up with window and GPU creation (`LibWebView/Application.cpp`, `Services/Hub/Operations.cpp`). In the
   UI, `open_initial_tabs_once` always runs off the UI thread (with a post-adoption display-metadata re-sync),
   pre-Hub OS permission/geolocation probes run concurrently with GPU probing, `DESKTOP_SETTINGS_WAIT` is zero, Wayland
   DMA-BUF GPU info is cached across probe and Vulkan init, `runtime::prewarm()` overlaps profile loading with window
   creation, and all five child helper services (`DownloadServer`, `TorrentServer`, `SyncServer`, `AgentServer`,
   `ExtensionServer`) start lazily on demand.
2. **High-refresh frame pacing (>60 Hz) and zero-copy frames.** Implemented native Windows `DwmFlush()`, removed double
   VSync waits when ANGLE/GL swap interval is active, lowered skipped-frame retry (`250 -> 8 ms`) and fence polling
   (`2 -> 1 ms`), widened `display_id` to `u64` (preserving Win32 `HMONITOR`), switched `EventLoop::compute_deadline` to
   the display's actual refresh rate, enabled triple-buffered backing stores for presented views on all platforms, and
   eliminated per-frame CPU pixel copies via `Arc<Mapping>` (`SharedCpuFrameImage`) and a reusable GPU upload stage.
3. **LiquidGlass GPU shaders and UI hot paths.** Replaced CPU SDF maps with analytical GPU SkSL (`RIM_SKSL` 4-strip edge
   draws and `BEZEL_LENS_SKSL`), added byte-bounded LRU caches (`MAPS`, `FACES`, `FIELDS`, `PICTURES`,
   `BACKDROP_FILTERS`), replaced the 60 fps text-field caret fade loop with a 530 ms blink timer, added a zero-alloc
   ASCII fast path in `fuzzy_score` with pre-filter scoring in `query_palette`, and removed redundant `Vec` clones in
   `FloatingAddressBarCard` and History.
4. **Engine, VRAM, and extension memory bounds.** Tightened LibGC growth/budget ceilings (`Heap.cpp`), lowered default
   per-renderer memory pressure limits (`ProcessManager.cpp`), capped per-site `RequestServer` instances to 8 with a 5 s
   idle timeout (`Options.h`), trimmed Compositor D3D12 retained heaps (`256 -> 64 MiB`), Skia GPU resource caches
   (`96 / 256 -> 64 MiB`), hidden-tab backing-store retention (`10 s / 5 min -> 5 s / 30 s`), and spare tile budgets,
   and cut `ExtensionServer` / `cgx-webext` footprint via compact `Box<str>` storage (`serde_json/raw_value`), 64 KiB
   regex DFA caps, lazy on-disk `DiskZip`/`DiskDir` package reads with a 2 MiB LRU, locale-filtered i18n loading,
   250 ms debounced writes, and `malloc_trim` / `_heapmin`.

## 2026-12-22: Initial baseline and fixes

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

- **Network processes that outlive their tabs (2026-12-22 note, later tightened on 2026-12-25).** Upstream Ladybird
  kept an unlimited number of per-site `RequestServer` processes for 60 s after their last client left
  (`idle_site_request_server_timeout`). On 2026-12-25 we capped `maximum_site_request_servers` at 8 and lowered the idle
  timeout to 5 s, reducing `memory.nine_closed.net` from 57.3 MB to 17.6 MB and `memory.nine_closed.processes` from 21
  to 7.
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
