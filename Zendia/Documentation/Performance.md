# Performance

What we measure, how, and where Zendia stands. On 2026-12-22 we recorded the first baseline and fixes; on 2026-12-25 we
ran a seven-round startup, memory, VRAM, high-refresh, UI snappiness, idle-efficiency, Windows zero-copy GPU,
folder/unloaded-tab, post-bugfix/slice-reactivity, and keymap/root-reactivity optimization pass and recorded before
(`2026-12-25-baseline.json`), Round 1+2 (`2026-12-25-after-optimizations.json`), Round 3 (`2026-12-25-round3.json`),
Round 4 (`2026-12-25-round4.json`), Round 5 (`2026-12-25-round5.json`), Round 6 (`2026-12-25-round6.json`), and Round 7
(`2026-12-25-round7.json`). On 2026-12-26 Round 8 made the engine itself faster, on 2026-12-27 Rounds 9–12
overhauled startup, idle memory, GPU shader caches, LiquidGlass morphs, cross-platform reliability, and deep Speedometer
3.1 engine hot paths, on 2026-12-28 Round 13 fixed the 500 MB+ empty / 1 GB+ 2-tab extension & GC/IndexedDB RAM
regression across Linux and Windows without sacrificing features, UI/UX, or Round 12 throughput, and on 2026-12-30
Round 14 fixed the intermittent first-launch freeze/force-close, hardened sandboxing and security across all services,
and cut idle wakeups, Compositor GPU/VRAM usage, and palette keystroke work. Compare later changes with
`Tests/Performance/Results/2026-12-30-round14.json` (or `2026-12-28-round13-ram.json` for extension-profile RAM,
`2026-12-27-round12.json` for Speedometer 3.1 / disk cold-start baselines, and `2026-12-27-round10.json` for PGO+LTO
engine builds); the baseline of the first seven rounds is in `2026-12-25-baseline.json`, and the earlier 2026-12-22
pair stays beside them.

## Measuring

```sh
Zendia/Meta/zendia.py build
Zendia/Tests/Performance/perf.py install ~/zendia-perf/copy
Zendia/Tests/Performance/perf.py run --prefix ~/zendia-perf/copy --out after.json            # about 7 minutes
Zendia/Tests/Performance/perf.py compare Zendia/Tests/Performance/Results/2026-12-27-round12.json after.json
```

- Name suites to run only those: `size startup ui page memory idle engine`.
- `engine` also needs `--speedometer DIR`, a checkout of `github.com/WebKit/Speedometer`, branch `release/3.1`.
  `--ad-blocker XPI` installs uBlock Origin first, which is how most people's Zendia runs.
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

## 2026-12-31: Tabs that play cost what they show

A report from Windows (GitHub issue 20) had YouTube at 27 % CPU and 31 % GPU, and the desktop's window manager at as
much again. There were two causes, neither of them in the page:

1. **The speaker on a playing tab had the window drawn at the display's full rate.** Its waves were an endless
   `use_animation`, and the window is always drawn as a whole. A film of 30 pictures a second therefore cost 60 windows,
   and music cost 60 for nothing. Endless motion now goes through `ui/kit/activity_loop.rs`: icons read the time as they
   are painted, so a page's frames move them for nothing, and a window at rest is drawn 15 times a second for them. The
   media card's notes use it too, and the pulsing dots of the toolbar, the Agents panel and the web chat step at that
   rate.
2. **The media poller never paused.** It asks a tab that plays in the background, or owns a Picture-in-Picture window,
   for its position once a second. But each answer woke it (`on_media_automation_event`), and waking up ended the pause,
   so the UI, the Hub and the page asked and answered as fast as they could. Each view now has its own time to be asked
   again (`MediaPolls` in `hub_adapter/media.rs`), which no wake-up brings forward.

| `perf.py idle` | 0.3.0 | now |
| --- | --- | --- |
| `playing_sound`: windows a second / CPU / GPU | 60 / 27 % / 6.8 % | **14 / 12 % / 2.5 %** |
| `playing_film`: windows a second / CPU / GPU | 60 / 46 % / 10 % | **30 / 35 % / 6.2 %** |
| `playing_in_background`: windows a second / CPU / GPU | 60 / 106 % / 6.6 % | **14 / 14 % / 3.2 %** |
| `playing_in_background`: wake-ups a second | 10,047 | **597** |

CPU is in % of one core. The new build had its UI optimized less than a release (`opt-level=1`), so its CPU is if
anything too high.

`perf.py idle` now has `playing_sound`, `playing_film` and `playing_in_background`. Opening YouTube's home page, signed
out, took about 6 s of CPU time over 4 s, over a third of it on the page's main thread, and nothing stood out. Not
measured: Windows, and pages of people who are signed in.

## 2026-12-31: No freeze at the first start after a reboot

The window froze for 12 to 17 seconds at the first start after the computer's, and the desktop offered to end it. The
fix of Round 14 was for something else. The Hub's main thread, which the UI waits for, did two things it must not do:

- At each start it added up the size of all stored site data, twice, for a number only the Privacy settings show.
- When a page opened a site's IndexedDB databases, it read all of the site's rows. WhatsApp Web can have 686,000.

Both are read on a thread now, large values stay on the disk until a page asks for them, and the indexes take less
memory and are built in one pass. Each site's memory is released once that site rests, not once all do. `Zendia/FORK.md`
has the details ("Site data is read in the background").

Measured with a 1.37 GB database that isn't in the page cache, like after a reboot, on an NVMe disk, without a network:

| What | 0.3.0 | Now |
| --- | ---: | ---: |
| Start with a page to open: its first frame | 17.5 s | **2.1 s** |
| A page opened right after the start froze the window for | 12.5 s | **0.05 s** |
| A site opens 686,000 records: everything else waits for | 32.4 s | **0.02 s** |
| The same: the site has its data after | 33.4 s | **14.6 s** |
| The same: memory of the Hub, at most | 2,983 MB | **1,204 MB** |
| `get()` of one record | 0.07 ms | 0.09 ms |
| `getAll()` of 5,000 records | 56 ms | 105 ms |

Once the site has closed its databases, the Hub is back at 10 MB within 15 seconds. It frees a little at a time, and no
page waited longer than 14 ms for it in three runs. All at once took it 0.9 s.

The last two rows are the price of values that stay on the disk. Four threads that read at once saved 2 more seconds of
the reading, which isn't worth their connections and memory. The numbers are of single runs, not of `perf.py`.
`Zendia/Tests/Engine/big_site_data.py` guards the waiting, and `zendia.py check-engine` runs it.

## 2026-12-30: First-launch freeze fix, security hardening, and idle/VRAM/UI pass (Round 14)

Full-stack stability, security, and efficiency pass across Linux and Windows (`Results/2026-12-30-round14.json`)
preserving all prior Round 1–13 optimizations, visual effects, and LiquidGlass adaptation with zero UI/UX sacrifice.

### `perf.py` verification (`2026-12-30-round14.json` vs `2026-12-28-round13-ram.json` and `2026-12-27-round12.json`)

Same machine (`power-saver`, on mains, virtual 1600×1000 at 60 Hz, scratch install on `/tmp` `tmpfs`). Against Round
12: **21 `BETTER` metrics** and **0 performance/memory/idle `WORSE` metrics**. Against Round 13:

| Metric | Round 12 | Round 13 | Round 14 | Delta (vs R13 / vs R12) |
| --- | ---: | ---: | ---: | ---: |
| Warm start: window / first frame | 71.3 / 85.6 ms | 51.1 / 60.4 ms | **51.9 / 65.4 ms** | +1.5% / +8.3% (**−27.3% / −23.6%**) |
| Warm start with page: first frame / page shown | 159.0 / 277.1 ms | 110.0 / 200.2 ms | **111.3 / 202.2 ms** | +1.1% / +1.0% (**−30.0% / −27.0%**) |
| Quit: process ended | 34.5 ms | 32.0 ms | **30.3 ms** | **−5.4% / −12.3%** |
| UI: `palette_type` frame work median | — | 4.95 ms | **3.99 ms** | **−19.5%** |
| UI: `app_menu_open` / `compact_toggle` / `library_open` answer | — | 8.99 / 7.44 / 8.29 ms | **7.97 / 6.53 / 7.72 ms** | **−11.4% / −12.1% / −6.8%** |
| UI: `new_window.created` / `hover_sidebar.late_frames` | 19.1 ms / — | 14.9 ms / 0.83% | **14.2 ms / 0.0%** | **−4.8% (−25.6%) / −100%** |
| Page: scroll FPS (late frames) | 68.7 fps (0.49%) | 71.0 fps (0.00%) | **71.3 fps (0.00%)** | **+0.5% / +3.8%** |
| Memory: 10 tabs total / Compositor GPU / VRAM (`on_gpu`) | 662.8 / 70.3 / 167.1 MB | 667.7 / 70.6 / 167.1 MB | **655.4 / 52.2 / 156.6 MB** | **−1.8% / −26.0% / −6.3%** |
| Memory: 9 closed total / render / Zendia UI | 263.9 / 117.4 / — MB | 252.2 / 96.9 / 62.0 MB | **248.1 / 94.5 / 57.9 MB** | **−1.6% / −2.5% (−19.5%) / −6.5%** |
| Idle: empty wakeups / page CPU & wakeups | — | 12.7/s / 0.3% & 10.0/s | **7.6/s / 0.2% & 9.7/s** | **−40.2% / −33.3% & −3.0%** |
| Idle: palette open CPU / wakeups / FPS | — / 34.0/s / 1.9 fps | 1.1% / 33.9/s / 1.9 fps | **1.1% / 33.5/s / 1.9 fps** | steady / **−1.2%** / steady |

### What changed in Round 14

1. **First-launch freeze & force-close root-cause fixes**
   (`Zendia/Vendor/freya-winit/src/{drivers/vulkan.rs,drivers/wayland_gpu.rs,wayland_dnd.rs,renderer.rs}`,
   `Zendia/Libraries/BrowserCore/src/{bounded.rs,geolocation.rs}`, `Zendia/Libraries/HubProtocol/src/lib.rs`,
   `Zendia/UI/Freya/src/{lib.rs,main.rs,runtime.rs}`, `Libraries/LibWebView/Application.cpp`).
   Fixed Vulkan/Skia swapchain synchronization and `TRANSFER_SRC_OPTIMAL` vs `COLOR_ATTACHMENT_OPTIMAL` layout UB via
   `surface.wait(&[image_available])` + `flush_surface_with_texture_state(..., PRESENT_SRC_KHR)` with direct
   `render_finished_semaphore` signaling; seeded cached Wayland DRM device info on `gpu-probe-v1.txt` hit; deferred
   `freya-wayland-data-device` thread startup past first window creation and cleared stale `pointer_press_surface`
   handles on window close/leave; bounded GeoClue2 D-Bus (3 s) and startup `os_probes` (250 ms + async late fallback);
   moved `attach_history`/`attach_autofill`/`attach_sync_ids`/`attach_logins` (D-Bus secret store) and
   `session_store::load()` off the UI thread before Frame 1; offloaded blocking service `.start()` calls in global
   tasks; fixed `HubProtocol` timed-out reply desync; raised SQLite `browsing_database_busy_timeout_ms` to 3000 ms;
   and added crash/panic logging.
2. **UI snappiness, zero-copy DnD/Blob, and idle/VRAM efficiency**
   (`Zendia/Libraries/BrowserCore/src/address_bar.rs`, `Zendia/UI/Freya/src/ui/{core_view.rs,chrome/address_bar/floating_bar.rs,chrome/sidebar/tab_row.rs,kit/popup_presence.rs,liquid_glass/{adapt.rs,spring.rs}}`,
   `Zendia/UI/Freya/src/{frames.rs,hub_adapter/gamepads.rs,idle_memory.rs,runtime.rs}`,
   `Zendia/Vendor/freya-winit/src/{lib.rs,renderer.rs,window.rs}`,
   `Zendia/Libraries/Automation/src/automation_world.js`,
   `Libraries/LibCore/ImmutableBytes.{h,cpp}`, `Libraries/LibWeb/{FileAPI/Blob.cpp,Fetch/Infrastructure/HTTP/Bodies.cpp,HTML/DragDataStore.cpp,Page/EventHandler.cpp,Bindings/Rust/src/{file_api/blob.rs,html/{drag_and_drop.rs,drag_data_store.rs}}}`,
   `Libraries/LibWebCommon/{IndexedDB/Backend.{h,cpp},Rust/src/indexed_db/{ffi.rs,backend/mod.rs}}`,
   `Libraries/LibWebView/{Application.{h,cpp},IndexedDBRegistry.{h,cpp},ProcessManager.{h,cpp}}`,
   `Services/Compositor/Rust/src/presenting/mod.rs`).
   Gated `wl_dnd.wake()` in `about_to_wait()` on non-redraw OS window/device events (cutting `idle.empty.wakeups`
   −40.2% to 7.6/s and eliminating ~13.5 spurious wakeups/s during idle palette blinks); parked `zendia-gamepads` on
   `receiver.recv()` when no page polls gamepads (0 wakeups/s); gated stationary LiquidGlass `ProbeState` reads on a
   global `BACKDROP_GENERATION` counter; memoized `FloatingAddressBarCard` queries via `SliceRevs` and added zero-alloc
   ASCII pre-filters + `ShortcutIndex` in `address_bar.rs` (`palette_type.frame_work_median` −19.5%); removed live
   `MutationObserver`/rAF/`setInterval` overlay polling in `automation_world.js`; switched DnD file transfer to zero-copy
   `SharedBytes` and fixed chained `Blob::slice_blob` / `Body` sniff-header pinning; lowered Compositor
   `TIME_HIDDEN_BEFORE_RETIRING_LAST_STORE` from 20 s to 5 s (`memory.ten_tabs.gpu` −26.0%, VRAM −10.5 MB); split
   IndexedDB closed-unload (2.5 s) from open-connection parking (15 s); added 60 s idle retirement for spare WebContent
   processes and debounced post-tab-close UI heap trimming; skipped `session.json` writes for ephemeral unpinned
   background tabs; unmounted inactive tab glass plates after dissolve; and narrowed `core.model().read()` to
   `read_slices(...)` across chrome/settings/agent panels.

## 2026-12-28: Extension, GC, and IndexedDB RAM regression fix (Round 13)

Root-cause diagnosis and cross-platform (Linux + Windows) fix for real-world profiles with extensions growing from
~129 MB (early empty Windows baseline) to 500 MB+ when no page is loaded and 1 GB+ with only 2 tabs open
(`Results/2026-12-28-round13-ram.json`). All Round 12 burst GC throughput budgets (`GC_MAX_GROWTH_FACTOR = 8`,
`GC_MAX_BUDGET_FLOOR_BYTES = 256 MiB`, `COMPILED_SCRIPT_CACHE_SIZE_LIMIT = 32 MiB`) stay intact so active JS/DOM
throughput does not drift.

### Real-world extension-profile RAM (`smaps_rollup` PSS / RSS, virtual desktop, onboarding dismissed)

| Profile scenario | Before (PSS / RSS, procs) | After (PSS / RSS, procs) | PSS delta |
| --- | --- | --- | ---: |
| uBlock Origin only — Empty `about:newtab` | 306.5 / 439.4 MB (8 procs) | **63.7 / 78.0 MB (3 procs)** | **−79.2%** |
| uBlock Origin only — 2 open tabs | — | **418.0 / 574.3 MB (10 procs, 0.0 MB LazyFree)** | — |
| uBlock + Dark Reader (Windows set) — Empty | 384.2 / 605.9 MB (10 procs) | **64.3 / 78.5 MB (3 procs)** | **−83.3%** |
| uBlock + Dark Reader (Windows set) — 2 open tabs | 574.8 / 995.7 MB (14 procs) | **440.5 / 625.8 MB (11 procs)** | **−23.4%** |
| Heavy 6-ext profile + 263 MB IndexedDB — Empty | 1,607.4 / 2,128.1 MB (17 procs, 5 exts) | **72.8 / 87.0 MB (3 procs, 6 exts)** | **−95.5%** |
| Heavy 6-ext profile + 263 MB IndexedDB — 2 tabs | 2,123.6 / 2,851.5 MB (21 procs, 5 exts) | **1,189.1 / 1,513.7 MB (16 procs, 6 exts)** | **−44.0%** |

### `perf.py` verification (`2026-12-28-round13-ram.json` vs `2026-12-27-round12.json`)

Same machine (`power-saver`, on mains, virtual 1600×1000 at 60 Hz, local non-PGO engine build). Note: the scratch
install prefix lived on `tmpfs` (`/tmp`), so `startup.first_ever.*` / `startup.cold.*` reflect RAM-backed page-cache
reads rather than NVMe drops; warm-start, UI, page, memory, and idle suites are directly comparable and show **0 `WORSE`
metrics**.

| Metric | Round 12 | Round 13 | Delta |
| --- | ---: | ---: | ---: |
| Warm start: first frame / answers keys | 85.6 / 92.8 ms | **60.4 / 65.8 ms** | **−29.4% / −29.1%** |
| Warm start with page: first frame / page shown | 159.0 / 277.1 ms | **110.0 / 200.2 ms** | **−30.8% / −27.8%** |
| New window: created / first frame | 19.1 / 21.5 ms | **14.9 / 16.7 ms** | **−21.8% / −22.3%** |
| UI stalls > 50 ms / longest stall | 1 / 50.3 ms | **0 / 0.0 ms** | **−100.0%** |
| Page key-to-screen / scroll FPS (late frames) | 16.1 ms / 68.7 fps (0.49%) | **13.9 ms / 71.0 fps (0.00%)** | **−13.5% / +3.4%** |
| Page load: FCP / DCL / Load | 121.8 / 116.0 / 160.1 ms | **116.0 / 82.5 / 144.3 ms** | **−4.8% / −28.9% / −9.9%** |
| Memory: empty window (total / UI / Hub / VRAM) | 39.8 / 24.2 / 15.6 / 43.2 MB | **36.4 / 24.1 / 12.3 / 43.2 MB** | **−8.6% (Hub −21.5%)** |
| Memory: 10 tabs (total / render / Hub / VRAM) | 662.8 / 492.2 / 15.9 / 167.1 MB | **667.7 / 499.4 / 12.3 / 167.1 MB** | +0.7% (Hub **−22.7%**) |
| Memory: 9 closed (total / render / VRAM) | 263.9 / 117.4 / 87.1 MB | **252.2 / 96.9 / 87.1 MB** | **−4.4% (render −17.5%)** |
| Idle: empty CPU / palette open CPU & FPS | 0.2% / 1.1% & 1.9 fps | **0.1% / 1.1% & 1.9 fps** | **−50% / steady** |

### Root causes & what changed in Round 13

1. **Extension background renderers treated as permanently visible tabs + eager Compositor + duplicate RequestServers**
   (`Libraries/LibWebView/{Application.{h,cpp},EmbedderExtensionBridge.cpp,HeadlessWebView.cpp,RequestServerManager.cpp,ViewImplementation.cpp,WebContentClient.{h,cpp}}`,
   `Services/WebContent/WebContentClient.ipc`, `Services/Compositor/SkiaBackendContext.cpp`).
   Extension background `HeadlessWebView`s previously initialized as `VisibilityState::Visible`, blocking Hub's
   hidden-tab memory reclamation and eagerly spawning `ladybird-gpu` (`Compositor`) even on empty `about:newtab`, while
   each `moz-extension://` / `chrome-extension://` origin spawned its own `ladybird-net` (`RequestServer`) process.
   Background views now start `VisibilityState::Hidden` and skip eager `Compositor` launch (with an on-demand
   `ensure_compositor_connection` IPC if a hidden page ever needs a GPU canvas); extension origins share the browser
   `RequestServer` (cutting 6–7 `ladybird-net` processes down to 2); `EmbedderExtensionBridge::m_read_buffer` shrinks
   after large frames (>64 KiB); and Hub + Compositor trim cold startup pages once idle (Linux `release_program_pages`
   + Windows `SetProcessWorkingSetSize(-1, -1)`).
2. **Deferred extension runtime on viewless `about:newtab` with zero-leak first-navigation wake**
   (`Zendia/Services/ExtensionServer/src/{server,storage}.rs`, `Zendia/Libraries/Service/src/lib.rs`,
   `Zendia/UI/Freya/src/{extensions,hub_adapter,runtime}.rs`).
   When Zendia opens on viewless `about:newtab` without initial web URLs or session restore, `ExtensionServer` keeps all
   metadata, icons, permissions, shortcuts, site rules, and UI state live while deferring >64 KiB `storage.local` /
   static DNR ruleset loading and background renderer spawning, arming preliminary `BeforeRequest` network interest so
   the very first navigation or extension UI action wakes the runtime and briefly holds tab requests until
   `webRequestBlocking` listeners attach (verified 0 ad leaks on first wake navigation with uBlock Origin). Added
   cross-platform `release_unused_heap()` and `release_cold_program_pages()` in `zendia-service` and removed an extra
   startup `saved_session.clone()` in `runtime.rs`.
3. **LibGC Linux `MADV_FREE` (`LazyFree`) retention & burst-safe idle reclamation**
   (`Libraries/LibGC/Heap.{h,cpp}`, `Services/WebContent/{ConnectionFromClient,main}.cpp`).
   Freed GC blocks stayed resident as `LazyFree` (118–337 MB per renderer) until OS memory pressure. After a 2.5 s quiet
   window (`GC_ALLOCATOR_MEMORY_RELEASE_DELAY_MS`), `Heap::schedule_release_of_allocator_memory()` now calls
   `return_freed_blocks_to_system()`, `ak_release_idle_thread_memory()`, `ak_kmalloc_collect()`, and
   `rust_gc_marker_release_unused_helper_memory()`. `ConnectionFromClient::release_memory()` defers premature hidden-tab
   trims while `has_pending_allocator_memory_release()` is active so cold extension compilation is never interrupted
   mid-burst, and hidden renderers now trim read-only program pages on Linux alongside Windows working-set trimming
   (skipping views playing audio).
4. **IndexedDB eager full-table loading in `ladybird-hub`**
   (`Libraries/LibWebCommon/Rust/src/indexed_db/{ffi.rs,backend/{mod,persistence,store,inspection,tests}.rs}`,
   `Libraries/LibWebCommon/IndexedDB/Backend.{h,cpp}`, `Libraries/LibWebView/IndexedDBRegistry.{h,cpp}`).
   Previously, opening any IndexedDB database eagerly materialized every record table into RAM for the lifetime of Hub
   (259.5 MB on a 263 MB DB profile). Records now load lazily on first access, and a 2.5 s idle timer in
   `IndexedDBRegistry` unloads 0-connection storage keys and parks idle open connections' record/index `BTreeMap`s back
   on SQLite (transparently reloading on next transaction/inspection while keeping `usage()` exact), cutting
   `ladybird-hub` on the 263 MB DB profile from 259.5 MB to 15.6 MB empty / 36.2 MB with 2 tabs.

## 2026-12-27: Profile-guided Speedometer 3.1 engine optimization sprint (Round 12)

Deep engine profiling and optimization pass across GC, allocator, strings, JS bytecode/runtime/JIT, HTML parsing, DOM
selector matching, CSS/layout/painting hashing, SVG presentation attributes, Canvas 2D stroking, and Automation World
watching (`Results/2026-12-27-round12.json`). Measured on the local non-PGO/non-LTO C++ engine build (`power-saver`, on
mains, virtual 1600×1000 at 60 Hz).

### Speedometer 3.1 progression (1000 Hz `SIGPROF` + clean 10-iteration runs under `power-saver`)

Note: Under AMD P-state `power-saver` (`EPP=power`), sustained single-core clocks fluctuate by ~6–8% with chassis STAPM
skin temperature (even a tight Python loop varies 24% across 1 s bursts). The cool-start progression on the identical
no-extension Speedometer 3.1 harness measured:

- **Pre-Round-12 local baseline**: `8.627` mean (median `8.669`, peak `8.95`; Sync `2059.8 ms`, Async `780.4 ms`, Total `2840.2 ms`)
- **Wave 1 + 2a**: `8.950` mean (median `8.993`, peak `9.46`; Total `2710.2 ms`, **+3.7%**)
- **Wave 2b**: **`9.067`** mean (median **`9.083`**, peak `9.40`; Sync `1941.0 ms`, Async `733.5 ms`, Total `2674.5 ms`, **+5.1%**; `TodoMVC-jQuery` `374.9 -> 333.3 ms` **−11.1%**, `Charts-observable-plot` `153.1 -> 135.5 ms` **−11.5%**, `Charts-chartjs` `133.4 -> 119.4 ms` **−10.5%**, `Editor-TipTap` `116.9 -> 105.9 ms` **−9.4%**)
- **Wave 3 (multi-selector pruning + `promptTextNodes` + SipHash removal)**: `8.904` cool mean (**`9.23`** pre-STAPM iterations 1–5, peak **`9.78`** / **`9.67`**; `React-Stockcharts-SVG` `290.9 -> 270.7 ms` **−6.9%**, `TodoMVC-WebComponents` `49.3 -> 46.9 ms`, `TodoMVC-Lit-Complex-DOM` `46.3 -> 44.2 ms`)
- **Full `perf.py` (`2026-12-27-round12.json`, warm chassis, with uBlock Origin Lite)**: `engine.speedometer3 = 8.544` median (`8.593` mean, p95 `9.15`, peak `9.29`), with **0 regressions** across all non-engine suites (`size`, `startup`, `ui`, `page`, `memory`, `idle`) and `frames.py` passing (`5 documents and 1 worlds` left after 60 frames).
- **1000 Hz `SIGPROF` hotspot reductions (baseline -> final)**:
  - `GC::Heap::collect_garbage_from_timer`: `2.77%` incl -> **eliminated from top 45** (`Core::Timer::timer_event` `5.99% -> 2.87%` incl, `GC::Heap::run_collection` `4.83% -> 3.14%` incl)
  - `web_dom_parent_node_query_selector`: `3.51%` incl -> **eliminated from top 45**; `DomSubject::walk_compound`: `1.85% -> 0.62%` self (**−66%**)
  - `AK::HashTableIterator<Utf16FlyString>` (`0.45%` self), `HtmlName::equals` (`0.43%` self), `ScannedFragment::scan` (`0.35%` self), `Sip13Rounds` (`0.32%` self), `attribute_value_matches::<u8>` (`0.26%` self), and `ExecutableFeedback::update_value_feedback` (`0.23%` self) -> **all eliminated from top 45**
  - `WorldWrappers::wrapper_for`: `0.31% -> 0.23%` self; `PrimitiveString::create_from_nontrivial_fly_string`: `0.42% -> 0.34%` self

### Non-engine `perf.py` verification (`2026-12-27-round12.json` vs `2026-12-27-round11.json`)

| Metric | Round 11 | Round 12 | Delta |
| --- | ---: | ---: | ---: |
| Cold start: first frame / answers keys | 195.3 / 203.9 ms | 210.9 / 216.7 ms | noise |
| Warm start: first frame / answers keys | 87.9 / 96.7 ms | **85.6 / 92.8 ms** | **−2.6% / −4.0%** |
| Page load: DCL / Load | 148.3 / 160.5 ms | **116.0 / 160.1 ms** | **−21.8% / −0.2%** |
| UI stalls > 50 ms / longest stall | 1 / 52.4 ms | **1 / 50.3 ms** | **−4.0%** |
| Memory: empty window (total / UI / VRAM) | 40.4 / 24.8 / 43.2 MB | **39.8 / 24.2 / 43.2 MB** | **−1.4% / −2.4%** |
| Memory: 10 tabs (total / render / VRAM) | 667.0 / 496.3 / 179.2 MB | **662.8 / 492.2 / 167.1 MB** | **−0.6% / −0.8% / −6.7%** |
| Memory: 9 closed (total / render / VRAM) | 264.8 / 118.1 / 87.2 MB | **263.9 / 117.4 / 87.1 MB** | **−0.3% / −0.6% / −0.1%** |
| Idle: page CPU (total / render) | 0.4% / 0.2% | **0.2% / 0.1%** | **−50% / −50%** |
| Idle: palette open CPU / FPS | 1.2% / 1.9 fps | **1.1% / 1.9 fps** | **−8.3%** |

### What changed in Round 12

1. **GC burst throughput & gap-timer quietness** (`Libraries/LibGC/Heap.cpp`, `AK/kmalloc.cpp`). Restored burst-throughput
   GC budgets (`GC_MIN_BYTES_THRESHOLD = 32 MiB`, `GC_INITIAL_YOUNG_BUDGET = 16 MiB`, `GC_MAX_YOUNG_BUDGET = 32 MiB`,
   `GC_MAX_GROWTH_FACTOR = 8`, `GC_MAX_BUDGET_FLOOR_BYTES = 256 MiB`) while preserving `IdleCollectionPolicy` and
   hidden-tab `release_memory()`, raised `GC_GAP_QUIET_MS` from `2` to `50 ms` (100 ms quiet window so gap GC never
   interrupts active 16–33 ms frames or Speedometer Async gaps), and set `mi_option_purge_delay = 2500 ms` with inlined
   `heap_for_partition()`.
2. **String interning & script compilation caching** (`AK/Utf16StringData.h`, `AK/Utf16FlyString.{h,cpp}`,
   `Libraries/LibWeb/Bindings/Rust/src/html/script_compilation.rs`, `Services/WebContent/ConnectionFromClient.cpp`).
   Added `cached_hash_unchecked()` for hash-table lookups, guarded static-table probes with
   `UTF16_STATIC_STRING_MAX_LENGTH_IN_CODE_UNITS`, fast-pathed short ASCII strings in a single pass, eliminated double
   hashing/lookups on `from_view_with_factory` misses, and raised `COMPILED_SCRIPT_CACHE_SIZE_LIMIT` to `32 MiB` while
   clearing the cache in `release_memory_of_this_thread()` so idle/hidden tabs retain 0 bytes.
3. **JS runtime, bytecode, and JIT** (`Libraries/LibJS/JIT/Rust/src/codegen/speculation.rs`,
   `Libraries/LibJS/Rust/src/{jit_options,ast,parser/mod,utf16}.rs`, `bytecode/{executable,executable_data,feedback}.rs`,
   `interpreter/vm.rs`, `runtime/{accessor,descriptor_array,map,value_traits}.rs`). Added exact unsigned magic-multiply
   strength reduction for constant non-power-of-two `i32` `%` divisors (`lhs >= 0`); tuned JIT tier-up/inlining defaults
   (`200/4/32/400/50`, verified −6.4% main-thread CPU samples vs `400/8/16/250/30`); made `SourcePositions::lines` lazy
   (`OnceLock`); fast-pathed `PropertyLookupCacheEntry::clear_if_it_has_a_dead_cell`, `ExecutableFeedback::update_value_feedback`,
   `Vm::static_property_key`, `NativeAccessorRecords`, `DescriptorArray` binary search, and `Map::Indices` identity
   lookups; packed `Utf16View::hash` into 2×`u64` chunks; and raised `FLY_STRING_CACHE_SIZE` to `4096`.
4. **Multi-selector DOM pruning, Automation World watching, HTML parser, CSS, SVG, and Canvas 2D**
   (`Libraries/LibWeb/Rust/src/css/dom_selector_matching.rs`, `dom/id_map.rs`, `dom/element_core.rs`, `dom/collection.rs`,
   `css/{static_data,computed_values,selector_arena,inline_style_blocks,animation,parser/stylesheet_cache,style/{arrival_walk,component_matching,selector}}.rs`,
   `html/fragment_fast_path.rs`, `layout/{line_builder,svg_formatting_context}.rs`, `painting/{ink_overflow,paint_passes,paint_state,selection}.rs`,
   `Libraries/LibWeb/HTML/Parser/Rust/src/{token,parser,fragment}.rs`, `Libraries/LibWeb/Bindings/Rust/src/{bindings/wrapper,html/zendia_worlds}.rs`,
   `Libraries/LibWeb/Internals/ExtensionWorld.cpp`, `Libraries/LibWeb/SVG/SVGElement.cpp`, `Libraries/LibGfx/Rust/src/path.rs`,
   `Libraries/LibCompositing/Rust/src/display_list/canvas_2d.rs`, `Zendia/Libraries/Automation/src/automation_world.js`).
   Added per-selector `names_in_the_tree` + O(1) `id_map::has_element_with_id_raw` pruning for multi-selector queries,
   subtree-filter skipping across surviving selectors, `FastAttributeMatch::{Exact, Substring, Prefix, Suffix}` (with
   class-token and `id` fast paths), `FastSingleSelector` for `query_subtree`/`matches`/`closest`, and `FastDomQueryPlan`
   + `matches_left_of_covered_subject` for single selectors; switched `automation_world.js` `promptTextNodes()` to
   `SHOW_TEXT` (4) without a JS `NodeFilter` callback and deduplicated `WIDGETS` queries between `watchNewLoaders()` and
   `watchScan()`; eliminated remaining hot SipHash tables/digests with `foldhash` (preserving Latin-1/UTF-16 chunk
   parity in `TextDigest`); replaced linear HTML foreign-name/tag chains with O(1) `match` dispatch and `SmallVec`;
   added zero-copy `ExtensionWorld` evaluation and inline `WorldWrapperBucket::{One, Many}`; added a strict SVG CSS
   `<number>` fast path and separated `D`/`Transform` into `s_geometry_values` so chart coordinates do not evict paint
   attributes; and added a zero-allocation read-only pre-check in Canvas 2D `stroke_path()`.

## 2026-12-27: Eliminating Rounds 8–10 drift, shader/morph overhead, and reliability bugs (Round 11)

Full-stack audit and optimization pass across Rounds 8–10 (`Results/2026-12-27-round11.json`). Same machine and settings
(`power-saver`, on mains, virtual 1600×1000 at 60 Hz, fresh profile, `sync && sleep 2` after install). Medians; note
that Round 11 was measured on the local non-PGO/non-LTO C++ engine build (`size.lib = 247.1 MB`), whereas Round 10 used
the Docker PGO+LTO C++ engine build (`Meta/linux-release/build.sh engine`), which accounts for `page.load` and
`memory.nine_closed.render` (+13.2 MB) staying at non-PGO levels here while packaged PGO+LTO builds retain both.

| | Baseline (Dec 25) | Round 7 | Round 10 (PGO+LTO engine) | Round 11 (local engine) | R11 vs R10 |
| --- | ---: | ---: | ---: | ---: | ---: |
| First-ever start: Hub spawned | 91.5 ms | 76.9 ms | 171.4 ms | **80.7 ms** | **−52.9%** |
| First-ever start: first frame / answers keys | 692.1 / 872.6 ms | 493.4 / 510.1 ms | 373.0 / 383.4 ms | **350.9 / 361.5 ms** | **−5.9% / −5.7%** |
| Cold start: Hub spawned | 85.9 ms | 60.0 ms | 146.9 ms | **59.0 ms** | **−59.8%** |
| Cold start: engine ready / window | 335.4 / 561.7 ms | 210.9 / 327.1 ms | 185.1 / 204.7 ms | **160.7 / 182.2 ms** | **−13.2% / −11.0%** |
| Cold start: first frame / answers keys | 626.3 / 818.0 ms | 378.4 / 392.1 ms | 219.9 / 227.5 ms | **195.3 / 203.9 ms** | **−11.2% / −10.4%** |
| Warm start: first frame / answers keys | 349.1 / 411.9 ms | 166.9 / 174.0 ms | **84.1 / 92.1 ms** | 87.9 / 96.7 ms | +4.5% / +5.1% |
| Quitting: process ended | 134.1 ms | 35.5 ms | 33.1 ms | **30.3 ms** | **−8.7%** |
| New-tab bar open: done (median / p95) | 809.1 / 824.3 ms | 698.1 / 706.0 ms | 855.5 / 1073.5 ms | **705.6 / 709.5 ms** | **−17.5% / −33.9%** |
| Bookmark panel open: answer (p95 first-draw) | — | — | 40.8 ms | **27.4 ms** | **−32.8%** |
| Palette type: answer | 18.6 ms | **6.7 ms** | 8.5 ms | **7.7 ms** | **−9.0%** |
| Hover sidebar: work median / slowest frame | 3.42 / 7.07 ms | 2.62 / 4.23 ms | 2.47 / 4.68 ms | **2.32 / 4.20 ms** | **−6.0% / −10.3%** |
| Page scroll: FPS / late frames | 59.2 fps / 2.25% | 60.9 fps / 7.10% | 73.3 fps / 0.46% | **74.0 fps / 0.00%** | **+0.9% / −100%** |
| Memory: empty window (total / UI / VRAM) | 339.5 / 86.0 / 95.1 MB | 113.0 / 71.0 / 43.2 MB | **39.4** / 24.8 / 43.2 MB | 40.4 / **24.8 / 43.2 MB** | +2.5% |
| Memory: 10 tabs (UI) / 9 closed (VRAM) | 96.4 / 99.4 MB | 77.1 / 89.2 MB | 39.9 / 87.2 MB | **39.6 / 87.2 MB** | −0.8% / +0.1% |
| Idle: empty CPU / palette open FPS | 0.3% / 15.3 fps | 0.1% / 1.9 fps | — | **0.1% / 1.9 fps** | steady |

### What changed in Round 11

1. **Cold-start I/O scheduling and second-instance fast path** (`UI/Freya/src/main.rs`, `read_ahead.rs`). Moved
   `read_ahead::start()` from before `connect_to_hub()` to immediately after `hub_spawned` (running at
   `IOPRIO_CLASS_BE` lowest priority level 7, skipping `FUSE_SUPER_MAGIC` mounts like AppImage `squashfuse`, with
   checked `off_t` math and `EBADF`/`ESPIPE`/`ENOSYS` early exit), and skipped `read_ahead`, `prewarm_gpu_driver`, and
   startup `idle_memory` on second-instance URL handoffs. Cut cold `hub_spawned` by **−59.8%** (`146.9 -> 59.0 ms`),
   first-ever `hub_spawned` by **−52.9%** (`171.4 -> 80.7 ms`), and cold `first_frame` by **−11.2%** (`219.9 ->
   195.3 ms`).
2. **Linux & Windows idle memory safety** (`UI/Freya/src/idle_memory.rs`, `Libraries/LibCore/Platform/MemoryPressureLinux.cpp`,
   `Services/Compositor/SkiaBackendContext.cpp`, `Services/WebContent/ConnectionFromClient.cpp`, `UI/Freya/src/browser.rs`).
   Fixed outward page rounding in `release_program_pages` that risked discarding live writable `.data`/RELRO pages on
   16K/64K Linux ARM64 or `-z noseparate-code` DSOs (`align_up` start / `align_down` `p_filesz` end, clipped against
   every writable `PT_LOAD` and `PT_GNU_RELRO` segment, skipping `DT_TEXTREL` DSOs and `linux-vdso`). Fixed Windows
   multi-window focus tracking (`HashSet<u64>` per window ID + single `Condvar`-parked thread replacing unbounded sleep
   threads), skipped Windows working-set trimming on background tabs actively playing audio, and made Compositor
   `released_compiler` atomic with a `sk_context()` null check.
3. **LiquidGlass adaptation, morph shader specialization, and theme caching** (`UI/Freya/src/ui/liquid_glass/{adapt,field_glass,glass,group}.rs`,
   `ui/kit/{liquid,morph_popup,popup_presence}.rs`, `ui/theme/data.rs`, `ui/chrome/address_bar/floating_bar.rs`).
   Added `TrackExtremes` (`None`/`Darkest`/`Lightest`), zero-allocation `of_row_slices` + `PATCH_SCRATCH`, and 2D 3-row
   `[0.25, 0.5, 0.25]` vertical patch smoothing to eliminate 1-px text scanline aliasing (fixing `new_tab_bar_open.done`
   from `855.5` / p95 `1073.5 ms` down to **`705.6` / p95 `709.5 ms`**). Specialized `GlassGroup` for single-box
   `MorphPopup` frames (`FIELD_ONE` + lightweight `AROUND` pass skipping optics/gradients/inner backdrop fetches + tight
   animated bounds + coincident-box deduplication + mid-morph resize spring lock), slashing first-draw `bookmark_panel_open`
   p95 answer latency from `40.8 -> 27.4 ms` (**−32.8%**). Moved `seen` reads into `LandingPanel`, fixed `ClosingPress`
   stuck global pointer backdrops, wrapped `ResolvedTheme.agents` in `Arc`, memoized `use_surface_theme()` (fast-pathing
   before `use_theme()` when ink is disabled), and scoped `FloatingAddressBarCard` to exact `read_slices`.
4. **GPU driver, shader cache, and ANGLE/Vulkan hardening** (`Vendor/freya-winit/src/drivers/{shader_cache,skia_shaders,gl,vulkan,angle,mod}.rs`,
   `src/{window,renderer,lib}.rs`). Fixed zero-seed FNV-1a checksum (`ZSC2`), cached `build_id`, added filename-only
   `disk_keys` index + bounded write-through pending cache (zero UI-thread `open()` syscalls on misses and zero
   read-after-write misses), deferred pruning 15 s with async hit `mtime` touch and bounded writer queue, interned
   `skia_shaders::Cache` (fixing `Box::leak` per context rebuild), wired shader caching into `OpenGLDriver`, persisted
   Vulkan `VkPipelineCache` on idle purge, drained `EARLY_INSTANCE` when non-Vulkan wins, skipped no-op Vulkan resizes
   and duplicate `device_wait_idle`, fixed ANGLE `bind()` error masking, `EGL_CONTEXT_LOST` stale-singleton cleanup,
   surfaceless-drop assumptions, `gr_context.reset(TEXTURE_BINDING)` over-invalidation, and ANGLE-first recovery on
   `WS_EX_NOREDIRECTIONBITMAP` windows, and eliminated Windows startup redundant redraws and `unseen` phantom frames.
5. **Engine, MediaCapture, Dictation, Automation, Networking, and Importer reliability** (`Libraries/LibWeb/MediaCapture/{MediaRecording,KeptMicrophone,WebMWriter}.cpp`,
   `Libraries/LibMediaCodecs/FFmpeg/FFmpegAudioEncoder.cpp`, `Libraries/LibWebView/{EmbedderExtensionBridge,WebWorkerClient}.cpp`,
   `Zendia/Services/ExtensionServer/src/server.rs`, `Services/RequestServer/Rust/src/curl.rs`, `Libraries/LibWeb/Rust/src/css/{parser/syntax_parser,style_sheet}.rs`,
   `AK/Rust/src/windows_code_memory.rs`, `UI/Freya/src/{dictation,hub_adapter}.rs`, `Libraries/Automation/src/automation_world.js`,
   `Libraries/BrowserCore/src/{site_info,import/ardia,import/mod}.rs`). Fixed MediaRecorder 18.75 s audio truncation
   (`queued_frames` tracking + reusable mix buffer + write-error propagation), `KeptMicrophone` reader/destructor/stage
   races, FFmpeg/WebM null/negative extradata guards, private-browsing extension resource bypass and double body copies,
   RequestServer curl half-closed socket 100% CPU busy-loop, CSS `KEPT_CUSTOM_VALUES` retention on `release_memory`,
   Windows JIT `#[inline(never)]` XMM spill bloat, Dictation `cancel()` background microphone leak and idle process
   linger, `automation_world.js` O(M²) media caching and observer/timer leaks, Ardia folder cycles and redundant DB
   reparsing, and permission prompt lock ordering.

## 2026-12-27: The same speed without the crashes (Round 10)

For the second 0.2.7. The first one crashed every page on Windows: with link-time optimization, the compiler relied on
rules about pointers that the engine doesn't keep, so optimized engines are now built with `-fno-strict-aliasing`
("An engine optimized with a profile" in `FORK.md`). Popups changed too. This round checks that nothing got worse. Before
is the build of Round 9, measured in turns with the new one in the same hour, as cold starts were 30 ms slower for both
than they were that morning. Medians; Speedometer five times with ten iterations each.

| | Before | After |
| --- | ---: | ---: |
| Speedometer 3.1 | **10.8** | 10.6 |
| Cold start: first frame | 225 ms | 220 ms |
| Warm start: first frame | 84 ms | 84 ms |
| Warm start with a page: page shown | 270 ms | 272 ms |
| Memory: empty window | 39 MB | 39 MB |
| Memory: 10 tabs / 9 closed again | 646 / 245 MB | 648 / 244 MB |
| Scrolling a page, best of two | 74 fps | 73 fps |
| A panel out of its button: work per frame | **3.4 ms** | 4.1 ms |
| Stalls over 50 ms in the UI | 0 | 0 |

The 1.7 % of Speedometer is what the safer engine costs. A panel that grows over the sidebar now keeps the window's
transparency, which takes a second shader, and `ui.bookmark_panel_open` measures it from now on.

## 2026-12-27: Half the time to the first frame, a third of the memory (Round 9)

For 0.2.7. Same machine and settings. Medians. Before is the UI of 0.2.6 with the engine of Round 8 for the times, and
0.2.6 as released for the memory. `Results/2026-12-27-round9.json` has the times after.

| | Before | After |
| --- | ---: | ---: |
| First start ever: first frame | 654 ms | **315 ms** |
| Cold start: first frame | 514 ms | **186 ms** |
| Cold start: answers a key | 531 ms | **195 ms** |
| Warm start: window created | 117 ms | **68 ms** |
| Warm start: first frame | 164 ms | **82 ms** |
| Warm start: answers a key | 171 ms | **89 ms** |
| Warm start with a page: page shown | 332 ms | **271 ms** |
| Memory: empty window | 135 MB | **41 MB** |
| Memory: 10 tabs | 726 MB | **652 MB** |
| Memory: 9 of them closed again | 305 MB | **248 MB** |
| First palette after a start: answers | **16 ms** | 21 ms |

The UI thread used to do things at each start that others can do, or that were done the time before:

1. **The files are read ahead** (Linux, `UI/Freya/src/read_ahead.rs`). After a boot, the start waited for hundreds of
   small reads, one after the other. The packager lists the files, and the kernel now fetches them together. It takes no
   more than 128 KB for one request and drops the rest without a word, so files are asked for in pieces of that size.
2. **The graphics driver is loaded on another thread**, once the Hub is spawned. Not before: starting a process waits for
   a library that another thread is loading, and that cost 12 to 18 ms.
3. **The default fonts are looked up on another thread.** Each of the twelve lookups goes through all installed fonts.
4. **The glass shaders are compiled once**, on another thread, and shared by all threads (`SharedShader`).
5. **What Skia makes of its shaders is kept** for the next start, on Linux too (`drivers/skia_shaders.rs` in
   `freya-winit`).

A start does the same as before and looks the same. The fetched files take up to 188 MB of the disk cache, which Linux
gives back when it needs the memory.

**Memory.** Most of the program code a browser has in memory only served its start, and so did LLVM, which AMD's driver
brings along. Three seconds after the start, the UI and the Hub let go of their code (`idle_memory.rs`,
`Core::Platform::release_program_pages`), and the graphics process of the driver's. What is used again comes back from the
disk cache, which makes the first palette 5 ms late, once. On Windows the UI's working set is emptied then, and again when
the browser has been in the background for a minute. It used to be emptied after each change of tabs, which made the
next frames late.

Quitting takes 37 ms before and 34 ms after. Quit times of earlier rounds are too long: the harness looked only every
50 ms whether the process was gone. It now waits for the process itself.

## 2026-12-26: A faster engine (Round 8)

Before is 0.2.6. Both were measured in turns on the machine of the earlier rounds, `power-saver`, on mains. Medians;
Speedometer twice with ten iterations each.

| | Before | After |
| --- | ---: | ---: |
| Speedometer 3.1 | 7.8 | **10.6** |
| Speedometer 3.1 with uBlock Origin | 7.7 | **10.1** |
| Loading a page from this machine: first content | 117 ms | **101 ms** |
| Scrolling a page | 70 fps | 73 fps |
| Key in a page to the screen | 15.3 ms | **13.8 ms** |
| Memory: 10 tabs / 9 closed again | 706 / 282 MB | 700 / 272 MB |
| Warm start: first frame | 163 ms | 162 ms |
| Stalls over 50 ms in the UI | 0 | 0 |

Cold starts came out faster too (525 to 382 ms), but what the disk still had in memory explains part of that. The UI,
idle work and installed size did not change. The graphics process alone, with ten tabs, took 61 and 68 MB before, and 74
and 60 MB after: compare several runs of it.

1. **Our page script watched every change of every page.** It looks for videos, captchas and forms, with observers of its
   own for each. On pages that change a lot that took a fifth of the time. There is one observer now (`followPage` in
   `automation_world.js`): it rests while nothing of interest can have changed, and looks once more before it does. New
   watchers have to go through it. `Tests/Engine/pages/Text/input/{captcha-watch,media-list}.html` guard what it finds.
2. **An observer without a filter made the engine build a set of nodes for each change** (`mutation_observer.rs`).
3. **The engine is compiled as a whole, for what it does most** (Linux packages). `Meta/record_engine_profile.py` records
   which code runs while an instrumented engine opens our test pages and Speedometer, and `Meta/linux-release/build.sh
   engine` uses the newest profile together with link-time optimization. That gave a third more speed, and also in what
   the recording saw least of. Record anew after a merge of Ladybird. "An engine optimized with a profile" in `FORK.md`
   has the steps. Windows gets the same for its Rust code, and link-time optimization for all of it: 10 to 17 % less
   time for JSON, sorting, strings, maps and regular expressions in Wine. The engine for ARM is built as before.
4. **On Windows, compiled shaders are kept for the next start** (`freya-winit/src/drivers/shader_cache.rs`). The first
   popup after each start waited for them. In Wine, drawing with a shader for the first time went from 276 to 31 ms.

No behaviour may change for speed, so each step was checked against 0.2.6: our engine tests (`Tests/Engine/run.py`) pass
with and without the profile. Of Ladybird's 23,743 page tests, 14 fail in the optimized engine, and the same 14 fail in
0.2.6.

The first popup of the first start ever takes one frame of 24 to 52 ms, since the graphics driver compiles its shaders
then. It did before as well. Mesa keeps them, so later starts have no such frame.

What is left is spread thin: the largest function of the engine's main thread takes 1.2 %. JavaScript itself is not the
limit, since Ladybird compiles hot functions to machine code, in our packages too. One thing it could do better: `%` with
whole numbers divides them as floating point, which on this processor is slower than its interpreter (165 to 86 ms for 20
million).

The scrolling test now sends the wheel at 125 steps a second, as a mouse does. At 60 it measured its own pauses. Its
numbers can't be compared with those of earlier rounds.

## 2026-12-25: Full-stack optimization pass (Rounds 1–7)

Base commit `70dbee71ed5`, before (`2026-12-25-baseline.json`), Round 1+2 (`2026-12-25-after-optimizations.json`),
Round 3 (`2026-12-25-round3.json`), Round 4 (`2026-12-25-round4.json`), Round 5 (`2026-12-25-round5.json`), Round 6
(`2026-12-25-round6.json`, after bug-fix commits `20cdf95869b`..`44297899864`), and Round 7 (`2026-12-25-round7.json`,
after bug-fix commits `13dfc72fd92`..`f775ddf0753`). Ryzen 7 8845HS, Radeon 780M, 12 GB, Linux 7.3.7, `power-saver`, on
mains. Virtual 1600x1000 at 60 Hz (KWin), new profile, vim mode off, no extensions, ad blocking off. Medians.

### Starting, quitting and size

| | Baseline | Round 1+2 | Round 3 | Round 4 | Round 5 | Round 6\* | Round 7 | Total Delta |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| First-ever start: first frame | 692.1 ms | 527.4 ms | 541.2 ms | 509.9 ms | 517.3 ms | 344.7 ms\* | **493.4 ms** | **−28.7%** |
| First-ever start: answers a key | 872.6 ms | 552.2 ms | 575.9 ms | 552.0 ms | 553.1 ms | 356.7 ms\* | **510.1 ms** | **−41.5%** |
| Cold start: engine ready | 335.4 ms | 221.9 ms | 220.1 ms | 222.0 ms | 208.4 ms | 50.8 ms\* | **210.9 ms** | **−37.1%** |
| Cold start: window created | 561.7 ms | 384.1 ms | 391.4 ms | 391.2 ms | 341.0 ms | 133.2 ms\* | **327.1 ms** | **−41.8%** |
| Cold start: first frame | 626.3 ms | 435.1 ms | 443.5 ms | 449.8 ms | 392.0 ms | 176.2 ms\* | **378.4 ms** | **−39.6%** |
| Cold start: answers a key | 818.0 ms | 449.1 ms | 468.0 ms | 473.5 ms | 412.6 ms | 184.2 ms\* | **392.1 ms** | **−52.1%** |
| Cold start: longest stall | 165.5 ms | 0.0 ms | 0.0 ms | 0.0 ms | 0.0 ms | 0.0 ms | **0.0 ms** | **−100.0%** |
| Warm start: Hub spawned | 45.6 ms | 37.2 ms | 37.8 ms | 36.9 ms | 18.2 ms | 18.6 ms | **16.3 ms** | **−64.3%** |
| Warm start: engine ready | 181.1 ms | 76.9 ms | 76.9 ms | 78.8 ms | 53.1 ms | 54.3 ms | **52.0 ms** | **−71.3%** |
| Warm start: window created | 296.0 ms | 211.1 ms | 197.4 ms | 205.9 ms | 134.5 ms | 131.1 ms | **123.0 ms** | **−58.5%** |
| Warm start: first frame | 349.1 ms | 252.2 ms | 238.6 ms | 251.1 ms | 177.9 ms | 181.1 ms | **166.9 ms** | **−52.2%** |
| Warm start: answers a key | 411.9 ms | 260.3 ms | 253.5 ms | 264.3 ms | 189.2 ms | 190.3 ms | **174.0 ms** | **−57.8%** |
| Warm start with page: first frame | 340.6 ms | 260.1 ms | 260.4 ms | 290.3 ms | 257.4 ms | 251.3 ms | **224.2 ms** | **−34.2%** |
| Warm start with page: page shown | 453.0 ms | 378.8 ms | 374.4 ms | 414.5 ms | 363.4 ms | 374.9 ms | **347.5 ms** | **−23.3%** |
| Quitting: services stopped | 109.2 ms | 23.0 ms | 17.2 ms | 18.5 ms | 18.6 ms | 17.9 ms | **13.4 ms** | **−87.7%** |
| Quitting: Hub stopped | 119.4 ms | 33.1 ms | 27.4 ms | 28.6 ms | 28.7 ms | 28.0 ms | **23.5 ms** | **−80.3%** |
| Quitting: process ended | 134.1 ms | 51.7 ms | 35.5 ms | 35.8 ms | 35.8 ms | 35.8 ms | **35.5 ms** | **−73.5%** |
| Installed size | 472.5 MB | 472.9 MB | 473.1 MB | 473.1 MB | 473.2 MB | 473.4 MB | 473.6 MB | +0.2% |

*(\*In Round 6, `perf.py run` started right after `perf.py install` before the kernel flushed newly written binary
pages, so `posix_fadvise(FADV_DONTNEED)` left them in RAM — `cold.main` stayed at warm speed `12.3 ms`. Round 7 ran
after pages flushed to ext4 NVMe (`cold.main = 33.4 ms`, matching Baseline/R4/R5), setting new all-time bests on true
cold start (`378.4 ms` vs R5's `392.0 ms`) as well as warm start (`166.9 ms` vs R6's `181.1 ms`).)*

### UI response

| Action | Answer (Base -> R7) | Slowest frame (Base -> R7) | Notes |
| --- | --- | --- | --- |
| Open the command palette | 18.7 -> **11.0 ms** | 17.8 -> **11.6 ms** | **−40.9%** answer (**−14.4%** vs R6), **−34.8%** slowest frame, late frames **0.39%** |
| Search in the palette | 19.0 -> **7.7 ms** | 18.0 -> **6.8 ms** | **−59.6%** answer (**−24.8%** vs R6), **−62.5%** slowest frame; keys >16.7 ms: 70.37% -> **7.41%** (−89.5%) |
| Type in the palette | 18.6 -> **6.7 ms** | 17.7 -> **5.7 ms** | **−63.8%** answer (**−26.4%** vs R6), done 30.0 -> **6.7 ms** (−77.6%), median work **4.84 ms** (**−33.1%** vs R6), **0.0%** late frames |
| Open the new-tab bar | 10.8 -> **6.3 ms** | 15.0 -> **6.9 ms** | **−41.6%** answer (**−37.9%** vs R6), **−53.9%** slowest frame (**−51.7%** vs R6), p95 work **5.65 ms** (**−33.4%** vs R6) |
| Open the app menu | 14.2 -> **10.7 ms** | 21.0 -> **12.6 ms** | **−24.6%** answer (**−9.5%** vs R6), **−40.0%** slowest frame, late frames 4.62% -> **0.36%** (−92.3%) |
| Open the library | 23.7 -> **9.9 ms** | 22.2 -> **10.1 ms** | **−58.0%** answer (**−3.9%** vs R6), **−54.5%** slowest frame, p95 work **8.70 ms**, late frames **0.63%** |
| Toggle compact mode | 17.9 -> **6.4 ms** | 15.7 -> **5.4 ms** | **−64.3%** answer (**−46.2%** vs R6), p95 work **5.46 ms** (**−45.9%** vs R6), slowest frame **−65.3%** (**−52.8%** vs R6) |
| Switch tabs | 17.2 -> **8.2 ms** | 15.6 -> **6.5 ms** | **−52.1%** answer (**−37.6%** vs R6), slowest frame **−58.6%** (**−37.3%** vs R6), median work **2.40 ms** (**−24.7%** vs R6) |
| Open a new window | created 59.8 -> **17.0 ms** | first frame 75.8 -> **22.6 ms** | **−71.5%** created (**−31.3%** vs R6), **−70.2%** first frame (**−24.7%** vs R6) |
| Hover sidebar | 60.5 -> **60.5 fps** | 7.1 -> **4.2 ms** | median work **2.62 ms**, slowest frame **−40.2%** (**−15.5%** vs R6), **0** UI stalls >50 ms (was 206.7 ms) |

### Left open, pages and memory

| | Baseline | Round 1+2 | Round 3 | Round 4 | Round 5 | Round 6 | Round 7 | Total Delta |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Empty: total RAM | 339.5 MB | 304.4 MB | 139.6 MB | 138.5 MB | 119.1 MB | 121.4 MB | **113.0 MB** | **−66.7%** |
| Empty: Zendia UI / Hub / GPU | 86.0 / 40.6 / 56.2 MB | 77.8 / 41.3 / 50.7 MB | 73.3 / 35.2 / 31.1 MB | 72.1 / 35.6 / 30.7 MB | 76.5 / 42.6 / 0.0 MB | 77.2 / 44.2 / 0.0 MB | **71.0 / 42.0 / 0.0 MB** | **−17.5%** / +3.5% / **−100.0%** |
| Empty: VRAM | 95.1 MB | 63.2 MB | 45.4 MB | 45.4 MB | 43.2 MB | 47.2 MB | **43.2 MB** | **−54.6%** |
| Empty: processes | 11 | 6 | 3 | 3 | 2 | 2 | **2** | **−81.8%** |
| 10 tabs: total RAM | 910.7 MB | 861.1 MB | 715.5 MB | 712.7 MB | 689.7 MB | 717.1 MB | **704.0 MB** | **−22.7%** |
| 10 tabs: render / net / hub / UI | 640.1 / 55.9 / 34.0 / 96.4 MB | 640.6 / 48.2 / 36.2 / 83.3 MB | 509.3 / 43.2 / 31.1 / 83.4 MB | 509.8 / 43.1 / 31.1 / 80.6 MB | 486.5 / 43.2 / 31.2 / 81.6 MB | 502.3 / 44.2 / 32.0 / 83.2 MB | **498.9 / 43.2 / 30.8 / 77.1 MB** | **−22.1%** / **−22.7%** / −9.5% / **−20.1%** |
| 10 tabs: VRAM / processes | 297.4 MB / 30 | 206.5 MB / 23 | 206.6 MB / 23 | 205.9 MB / 23 | 181.1 MB / 23 | 173.6 MB / 23 | **169.1 MB / 23** | **−43.1%** / −23.3% |
| 9 tabs closed: total RAM | 404.8 MB | 326.7 MB | 295.9 MB | 293.1 MB | 298.1 MB | 300.4 MB | **286.9 MB** | **−29.1%** |
| 9 tabs closed: `net` / `hub` / `zendia` | 57.3 / 37.1 / 96.8 MB | 17.6 / 40.6 / 83.9 MB | 16.6 / 31.8 / 80.2 MB | 16.3 / 31.9 / 80.0 MB | 16.5 / 32.0 / 84.1 MB | 17.1 / 33.1 / 83.4 MB | **16.4 / 31.6 / 76.5 MB** | **−71.3%** / −14.9% / **−21.0%** |
| 9 tabs closed: VRAM / processes | 99.4 MB / 21 | 89.7 MB / 7 | 89.8 MB / 7 | 89.2 MB / 7 | 89.2 MB / 7 | 85.7 MB / 7 | **89.2 MB / 7** | **−10.3%** / **−66.7%** |
| Idle (empty / page): wakeups per second | 30.9 / 25.6 | 22.2 / 18.9 | 21.0 / 17.6 | 19.5 / 18.3 | 16.6 / 13.6 | 17.0 / 12.4 | **12.6 / 9.6** | **−59.2%** / **−62.5%** |
| Idle (empty / page): CPU (of one core) | 0.3 / 0.2 % | 0.4 / 0.2 % | 0.2 / 0.2 % | 0.3 / 0.2 % | 0.2 / 0.3 % | 0.2 / 0.2 % | **0.1 / 0.2 %** | **−66.7%** / 0.0% |
| Palette left open: CPU (of one core) | 8.9 % | 1.5 % | 1.4 % | 1.4 % | 1.4 % | 1.3 % | **1.0 %** | **−88.8%** |
| Palette left open: wakeups per second | 167.5 | 42.5 | 43.1 | 43.2 | 37.4 | 37.4 | **34.3** | **−79.5%** |
| Palette left open: GPU busy | 4.54 % | 0.58 % | 0.57 % | 0.58 % | 0.52 % | 0.51 % | **0.23 %** | **−94.9%** |
| Palette left open: frames per second | 15.3 | 1.9 | 1.9 | 1.9 | 1.9 | 1.9 | **1.9** | **−87.6%** |
| Page scroll: frames per second / late / script p95 | 59.20 fps / 2.25% / 16.7 ms | 59.81 fps / — / 16.7 ms | 59.47 fps / — / 16.7 ms | 59.50 fps / — / 33.3 ms | 59.86 fps / 12.22% / 16.7 ms | 60.20 fps / 4.42% / 16.7 ms | **60.89 fps / 7.10% / 16.7 ms** | **+2.9%** / 16.7 ms |

### Many folders with many unloaded tabs (25 folders × 20 unloaded tabs = 500 unloaded tabs)

Measured on the same machine (`smaps_rollup` PSS, 3.5 s after startup with `continue_where_left_off: true`, zero loaded
tabs, 3 processes):

| Scenario | Before (R3) `zendia` / Total PSS | After (R4) `zendia` / Total PSS | Overhead Reduction |
| --- | ---: | ---: | ---: |
| Empty (0 folders, 0 tabs) | 88.2 / 156.2 MB | **86.9 / 154.8 MB** | baseline |
| 25 expanded folders × 20 unloaded tabs (no favicons/history) | 146.4 / 214.9 MB (+58.2 MB) | **91.7 / 159.6 MB (+4.8 MB)** | **−91.8%** (−54.7 MB) |
| 25 collapsed folders × 20 unloaded tabs (64 px favicons + 16 KB history) | 162.3 / 230.3 MB (+74.1 MB) | **108.3 / 176.1 MB (+21.4 MB)** | **−71.1%** (−54.0 MB) |
| 25 expanded folders × 20 unloaded tabs (64 px favicons + 16 KB history) | 222.1 / 289.9 MB (+133.9 MB) | **106.1 / 173.6 MB (+19.2 MB)** | **−85.7%** (−116.3 MB) |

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
5. **Round 3 deep RAM, allocator, process, and tab-lifecycle optimizations.** Made empty `about:newtab` tabs truly lazy
   (`view_id: None` in `BrowserCore` / `HubTabAdapter`, waking a Hub view only on first navigation while rendering native
   `HomeTabSurface` over window glass), eliminating `ladybird-zygote`, `ladybird-render`, and `ladybird-net` on empty
   launch (`339.5 -> 139.6 MB`, `11 -> 3` processes, `95.1 -> 45.4 MB` VRAM) and cutting new-window first frame by
   52.4%. Disabled mimalloc eager segment/arena commit and enabled abandoned-page purge on Linux and Windows, made
   `ak_kmalloc_collect()` return freed physical pages immediately (`MADV_DONTNEED` on Linux,
   `SetProcessWorkingSetSizeEx` on Windows), purged zygote temporary CSS parser buffers before `fork()`, released Rust
   per-thread pools during `WebContent::release_memory`, trimmed hidden tabs after 3 s and shared renderers on tab
   close, added `MemoryPressure::Warning` (≤15% available RAM) on Linux and Windows with proactive `TabDiscarder`
   trimming and discarding (`5 min` warning / `1 min` critical), switched defaults to `TabProcesses::PerSite` and
   30-minute inactivity discard, capped disk SQLite page caches at 1 MiB (`PRAGMA cache_size=-1024; temp_store=FILE`)
   with debounced Hub idle trimming, and added UI LiquidGlass/favicon cache purges plus `malloc_trim` / `_heapmin` /
   `SetProcessWorkingSetSize` on focus loss, idle GPU purge, and tab close.
6. **Round 4 UI snappiness, high-refresh pacing, boot, Windows zero-copy GPU, and folder/unloaded-tab RAM.**
   Replaced the 200 ms blocking `mundy::Preferences::once_blocking(AccentColor)` call on window creation with a cached
   preference store updated reactively; added `freya_winit::prewarm_startup()` (overlaps `libvulkan` load on Linux and
   DirectWrite + ANGLE DLL/D3D11 init on Windows with Hub startup), cached `ash::Entry` (`VULKAN_ENTRY`), prioritized
   Wayland-shared DRM modifiers, and cached the decoded window `png_icon()`. Deferred LiquidGlass Frame-1 and
   interactive-resize `canvas.read_pixels()` stalls onto catch-up frames while avoiding catch-up frames on stationary
   sparse wakeups (cutting `palette_type` answer `11.2 -> 8.8 ms`, `palette_search` answer `12.4 -> 10.1 ms`, and
   `palette_type` slowest frame `10.4 -> 7.7 ms` while keeping `idle.palette_left_open` at `1.9 fps` / `1.4%` CPU),
   raised the single-readback budget to 4M pixels with a reusable `READ_SCRATCH` buffer, and lowered
   `SKIPPED_FRAME_RETRY` to `2 ms` for 120–240 Hz displays. Implemented full end-to-end Windows zero-copy D3D12 -> ANGLE
   D3D11 GPU texture sharing (`D3DSharedTextureHandle` NT handles in `LibGfx::SharedImage` and `Compositor` ->
   `ID3D11Device1::OpenSharedResource1` -> `EGL_D3D11_TEXTURE_ANGLE` -> `glEGLImageTargetTexture2DOES` -> Skia
   `borrow_texture_from`), plus ANGLE `ensure_current()` binding caching, native `BGRA8888` CPU staging, and
   incremental `damage_rect` uploads for CPU fallback. Eliminated unloaded folder-tab RAM bloat by storing
   `FaviconImage` deflate-compressed and content-interned at rest (capped at 64 px on arrival, decoded lazily only when
   painted), storing `SessionHistoryBlob` deflate-compressed in a shared `Arc<[u8]>` omitted from UI window projections
   (plus compressed `last_session_file` and post-restore/post-save allocator trims), stripping `deep_tabs` clones and
   collapsed child construction from `FolderGroup`/`FolderHeaderRow`, and adding quantized-viewport virtualization
   across sidebar pinned tabs, folders, expanded folder bodies, and normal tabs (cutting 500 expanded unloaded folder
   tabs from `289.9 -> 173.6 MB` total PSS, `−85.7%` overhead).
7. **Round 5 lazy Compositor, cached GPU probe, parallel FontMgr transfer, zero-unmount `WindowShell`, fused
   LiquidGlass passes, reactive `CoreView` slices, and idle wakeup elimination.** Kept `Compositor` (`ladybird-gpu`)
   deferred on empty graphical launches (`m_browser_options.raw_urls.is_empty()` in `LibWebView/Application.cpp`,
   launching on demand on first view/renderer creation via `ensure_compositor_launched()`), dropping empty RAM to
   **119.1 MB** (`−64.9%`, **2 processes**) and warm first frame to **177.9 ms** (`−49.0%`). Moved
   `freya_winit::prewarm_startup()` to the top of `main()`, transferred a background-constructed `FontMgr` directly
   into `launch_inner()` on Linux and Windows (zero wasted `FcConfig`), and disk-cached Linux DRM/Vulkan probe results
   keyed by GPU PCI/driver/env fingerprint (`gpu-probe-v1.txt`). Tightened Compositor hidden-tab store/tile retirement
   (`5 s -> 1.5 s` / `30 s -> 20 s` / `2.5 s` tiles), triggered `purge_unused_resources_once_idle()` on
   `destroy_context()` with `ak_kmalloc_collect()` after idle Skia purges, and lowered hidden `WebContent` release
   delay (`3 s -> 2 s`), cutting 10-tab RAM to **689.7 MB** (`−24.3%`) and VRAM to **181.1 MB** (`−39.1%`). Stabilized
   `WindowShell` with keyed `side_slot`/`page_card`/`body` slots so toggling Library or Compact Mode never unmounts
   `PageCard` or `SidebarFrame` (`library_open` answer `22.1 -> 10.8 ms`, slowest frame `20.8 -> 9.5 ms`, **−54.5%**).
   Eliminated LiquidGlass's full-backdrop `rim_blur` FBO pass (2-tap inline bevel softening), composed
   brightness+saturation into one `ColorFilter` (inline in `BEZEL_LENS_SKSL` for small glass), quantized
   `BackdropFilterKey`, eagerly pre-compiled SkSL post-startup, and gated `adapt.rs` GPU `read_pixels()` until
   `presence >= 0.98` (cutting `palette_open` slowest frame `14.4 -> 12.0 ms`, `new_tab_bar_open` `11.3 -> 9.1 ms`,
   `app_menu_open` answer `14.6 -> 11.1 ms`, with **0** UI stalls >50 ms). Added 14-domain `SliceMask` reactive slices,
   event-burst coalescing, and single-clone `BrowserCore::model_for_window()` in `CoreView`, migrated always-mounted
   chrome components (`WindowShell`, `TabRow`, `ToastHost`, `WebNotificationHost`, `ExtensionInstallCard`,
   `DevToolsBanner`, `PerformanceMonitorBar`, `DrmNotificationBar`, `FullscreenNoticeLayer`, `SidebarMediaControls`,
   `HomeTab`, theme/glass providers), and added zero-hop `freya_winit::request_redraw_immediate()` for incoming Hub page
   frames. Eliminated idle wakeups from `media_poller` (lazy `Condvar`-parked thread), `freya::prelude::thread`
   `blocking-1/2` desktop probes (cached `OnceLock` + one-shot OS threads + instant Windows/non-Hyprland corner checks),
   GeoClue2 D-Bus fast path, and the 2 s clipboard timer when disabled (`idle.empty` wakeups `30.9 -> 16.6/s`,
   `idle.page` `25.6 -> 13.6/s`).
8. **Round 6 post-bugfix audit, lazy always-mounted overlays, complete chrome `SliceMask` migration, and Frame-1
   layout/I/O fixes.** Audited bug-fix commits `20cdf95869b`..`44297899864`: guarded `start_agent_server()` with
   `AgentAdapter::is_started()` so toggling the Agent panel no longer spawns a throwaway `"zendia-agent-warm"` OS thread
   every time; short-circuited `WindowsDefaultBrowserBackend::check_status()` to skip the `https` registry/assoc lookup
   whenever `http` is not Zendia; guarded `remove_old_downloads()` with `updates.exists()`; and rewrote
   `Meta/packaging/portability.py::remove_build_paths()` into a single combined regex pass with in-memory verification
   (eliminating a full ~470 MB re-read of packaged binaries). Removed an unconditional full `BrowserModel::clone()` on
   every browser event in always-mounted `WindowModeOverlay`, eliminated closed-overlay `standard_key_table()` /
   `build_app_menu()` / `site_extensions` / toolbar-item sorting rebuilds, and lazily mounted 14 window-root overlays
   (`AppMenuOverlay`, `CreateNewOverlay`, `ExtensionsMenuOverlay`, `AboutDialogOverlay`, `SiteDataPanelOverlay`,
   `IdentityPopupOverlay`, `SharingPopoverOverlay`, `BookmarkPanelOverlay`, `TranslationPanelOverlay`,
   `PermissionPromptOverlay`, `PasskeyPromptOverlay`, `PasswordPromptOverlay`, `AutofillPromptOverlay`,
   `ToolbarCustomizerLayer`, `ImportDialogOverlay`, `DefaultBrowserPromptOverlay`) with `.animate_on_mount(true)` on
   `PopupPresence` and `MorphPopup` so first-open spring/morph animations stay 100% identical. Migrated all remaining
   always-mounted chrome components (`ToolbarItemView` with per-item `SliceMask` and early `LocationBar` return,
   `LocationBar`, `WindowControls`, `WindowControlButton`, `TopToolbar`, `FloatingTopBar`, `SidebarFrame` skipping
   `explorer_targets`/`ReportExplorerViewport` while Vim mode is off, `FolderHeaderRow`, `EssentialTile`,
   `EssentialsButton`, `SplitGroupRow`, `SidebarSharingCard`, `SpaceHeader`, `SpaceSwitcher`, `TabRow` / `NewTabRow`,
   `PageArea`, `PagePane`, `PageSurface`, `CrashOverlay`, `GlanceLayer`, `ReaderView`, and all Vim/Page overlays) to
   `CoreView::read_slices(...)`. In `freya-winit/src/window.rs`, initialized `process_layout_on_next_render` from
   `!tree.layout.dirty.is_empty()` to eliminate the redundant Frame-1 double layout pass (`ui.new_window.created`
   `27.5 -> 24.8 ms`, `first_frame` `32.2 -> 30.0 ms`, `compact_toggle` answer `17.8 -> 11.9 ms`, `tab_switch` slowest
   frame `12.9 -> 10.3 ms`, `hover_sidebar` median frame work `3.58 -> 2.28 ms`), and moved Windows `graphics-info.log`
   appends off the UI thread onto a detached `"zendia-gfx-log"` thread.
9. **Round 7 post-bugfix audit (`13dfc72fd92`..`f775ddf0753`), process-wide keymap/command caching, lazy Vim init,
   root `browser_window()` slice reactivity, and idle timer cleanup.** Audited the pointer-lock aiming, 3D WebGL audio
   burst, and feed permalink/video-download commits: cached `pointer_locked_window: Option<WindowId>` in `freya-winit`
   (O(1) fast-path skip for unlocked desktop `DeviceEvent::MouseMotion`) and coalesced raw locked-pointer motion deltas
   per event batch (flushed immediately before mouse buttons, wheels, keys, unlock, and `about_to_wait`, eliminating
   1,000–8,000 Hz gaming-mouse IPC floods with 0 ms added latency); batched `update_idle_timer()` and shrank drained
   burst queues in `Libraries/LibMediaClient/Rust/src/client.rs`; switched `hub_adapter/gamepads.rs` to adaptive wait
   timeouts (`16 / 50 / 100 ms`); attached `FullscreenNoticeLayer`'s `on_global_pointer_move` only when an active
   top-edge notice exists; added `document.pointerLockElement` early-outs, epoch-invalidated `WeakMap` permalink
   caching, single-pass anchor scanning, and incremental `performance.getEntriesByType("resource")` scanning in
   `automation_world.js`; and bounded `video_button.rs` caches at 128 entries. Across the browser hot paths: cached
   `Profile::standard_shared()`, `KeyTable::standard_shared()`, `standard_key_table_shared()` (`Cow<'static, KeyTable>`),
   and `builtin_command_descriptors_shared()` (`OnceLock`, eliminating repeated TOML parsing and 300+ command descriptor
   allocations on startup, `Ctrl+N`, `Ctrl+K`/`Ctrl+L`/`Ctrl+T`, and menu open); made `vim.toml` parsing and 7-mode
   `VimEngines` trie compilation strictly lazy and `Arc<ModeTables>`-shared when Vim mode is off; eliminated the
   per-keystroke `KeyTable::clone()` in `KeymapController::resolve_standard()`; migrated the root `browser_window()`
   component from 4 unfiltered `core.model().read()` subscriptions + 2 per-render full `BrowserModel` clones to exact
   `SliceMask` reads; stopped `DownloadDetailsLayer`'s unconditional forever-running 1 s timer when closed; and
   migrated all remaining always-mounted window-root overlays (`VideoPanelLayer`, downloads dialogs, `ProfilesPopup`,
   privacy dialogs, `DevToolsModalLayer`, extensions popups/prompts, `GradientGenerator`, `DictationLayer`) to exact
   `SliceMask` + lazy mounting. Result: warm first frame `181.1 -> 166.9 ms` (`−52.2%` vs baseline), `new_window`
   `24.8 / 30.0 -> 17.0 / 22.6 ms` (`−71.5% / −70.2%`), `compact_toggle` `11.9 -> 6.4 ms` (`−64.3%`), `tab_switch`
   `13.2 -> 8.2 ms` (`−52.1%`), `new_tab_bar_open` `10.2 -> 6.3 ms` (`−41.6%`), `palette_search` `10.2 -> 7.7 ms`,
   `palette_type` `9.2 -> 6.7 ms`, empty RAM `121.4 -> 113.0 MB` (`−66.7%`, `zendia` `77.2 -> 71.0 MB`), 10-tab RAM
   `717.1 -> 704.0 MB` (`169.1 MB` VRAM), 9-closed RAM `300.4 -> 286.9 MB`, and idle wakeups `17.0 / 12.4 -> 12.6 / 9.6/s`
   with `idle.empty.cpu` at `0.1%` and `idle.palette_left_open.gpu` at `0.23%` (`−94.9%`).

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
- **Speedometer's `TodoMVC-jQuery`** took 690 to 770 ms in any run, and the other tests much less. Its profile looked
  flat, with 3.7 % in the largest function. That was wrong: most of the time went into our own page script, spread over
  many functions. Round 8 brought it from 830 to 300 ms.

## How far to trust it

- Runs of the same build differ by about 2 % for warm starts, settling times and quitting; by up to 26 % for cold and
  first-ever starts; by a few ms for answers; and by up to 40 % for single Speedometer tests. `NOISE_BY_UNIT` and
  `noise` in `perf.py` hold the limits.
- Before the fixes, how often open glass redrew depended on how far out of step its pieces were, so it differed per run.
- The baseline was recorded again after the harness learned to count swapped memory and to tell late frames from pauses.
- The compositor is KWin, not Hyprland, and "on screen" means handed to the compositor: the display's own delay is not
  in it.
- Not measured yet: extensions other than uBlock Origin, long sessions, real video in `perf.py` (it has a moving picture with a sound), downloads, touchpad gestures, vim mode, battery
  drain, macOS and Windows.
