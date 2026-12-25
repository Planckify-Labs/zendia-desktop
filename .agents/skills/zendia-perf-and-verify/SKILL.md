---
name: zendia-perf-and-verify
description: >-
  Runbook for building, cross-checking Windows MSVC, verifying C++/Rust tests,
  benchmarking with perf.py, measuring unloaded folder-tab RAM, and updating
  Zendia/Documentation/Performance.md without running out of disk space. Use
  whenever optimizing, building, benchmarking, or verifying changes in Zendia
  or Ladybird.
---

# Zendia Performance, Cross-Check & Verification Runbook

## 1. Build & Storage-Safe Verification Commands

Check free space first (`df -h / /home`) and keep disposable artifacts cleaned up.

### Repo static checks (after editing Rust/C++ or upstream files)
```sh
rustfmt --edition 2024 <only-the-rust-files-you-edited>
bash Zendia/Meta/fork-surface.sh
python3 Zendia/Meta/icons/build.py --check
python3 Zendia/Meta/check_closure_captures.py
```
- Any modified upstream Ladybird file (`AK/`, `Libraries/`, `Services/`) must be listed in `Zendia/FORK.md`.
- Note: `fork-surface.sh` compares `HEAD` against `upstream/master`, so newly modified uncommitted files appear as "no longer changed" until committed; verify the listed paths match `git status -s`.

### Release builds
- **Upstream C++ + Rust changed**:
  ```sh
  rm -rf Build/release/cargo/workspace-tests Zendia/target/debug
  # Prefer building runtime targets directly when disk is tight so Ninja does not rebuild the ~9.4 GB
  # Build/release/cargo/workspace-tests target:
  ninja -C Build/release WebContent MediaServer ladybird-hub RequestServer ImageDecoder \
    && (cd Zendia && cargo build --workspace --release)
  ```
- **Only `Zendia/` Rust changed**:
  ```sh
  (cd Zendia && cargo build --workspace --release)
  ```

### Windows MSVC cross-check (required for any UI, driver, or cross-platform change)
```sh
source Build/win-cross/env.sh && cd Zendia && cargo check --workspace --release --target x86_64-pc-windows-msvc
```

### Full test suite (stripped debuginfo + immediate cleanup)
```sh
ctest --test-dir Build/release \
  -R "^(TestAK|TestLibCore|TestLibDatabase|TestLibGC|TestCompositor|TestLibWebView|TestLibGfx)$" \
  --output-on-failure
(cd Zendia \
  && CARGO_PROFILE_TEST_DEBUG=0 cargo test -p hub-protocol --test live_regressions -- --test-threads=1 \
  && CARGO_PROFILE_TEST_DEBUG=0 cargo test -p zendia-browser-core --lib \
  && CARGO_PROFILE_TEST_DEBUG=0 cargo test -p zendia --lib)
python3 Zendia/Tests/Engine/run.py
rm -rf Zendia/target/debug Build/release/cargo/workspace-tests
```

## 2. Performance Benchmarking (`perf.py`)

Always install a private copy to a scratch prefix, run all non-Speedometer suites, delete the prefix immediately, and compare against both the baseline and previous round:

```sh
PREFIX="/tmp/zendia-perf-copy"   # or <artifactDir>/scratch/perf-copy
python3 Zendia/Tests/Performance/perf.py install "$PREFIX"
python3 Zendia/Tests/Performance/perf.py run --prefix "$PREFIX" \
  --out Zendia/Tests/Performance/Results/YYYY-MM-DD-label.json \
  size startup ui page memory idle
rm -rf "$PREFIX"
python3 Zendia/Tests/Performance/perf.py compare --all \
  Zendia/Tests/Performance/Results/2026-12-25-round7.json \
  Zendia/Tests/Performance/Results/YYYY-MM-DD-label.json
```

### Interpreting results & avoiding false regressions
- Record verified benchmark runs in `Zendia/Documentation/Performance.md` (and update the baseline reference pointer when a new round supersedes the previous one).
- Inspect **every** `WORSE` line with `compare --all` and check raw `[min .. max]` sample ranges before dismissing noise:
  - `startup.cold.*` and `startup.first_ever.*` fluctuate under `power-saver` disk cache drops (~±20–35% noise threshold in `perf.py`).
  - `page.key_to_page_frame` sleeps `0.15 s` between keys (an exact integer multiple of 60 Hz `16.67 ms`), so a whole run can lock onto one vsync phase (~9 ms vs ~14 ms).
  - `idle.palette_left_open.frames` is sensitive to catch-up frames on 530 ms text-caret blinks (`1.9 fps` expected; `3.8 fps` indicates every blink is scheduling an extra catch-up frame in `liquid_glass/adapt.rs`).

## 3. Codebase-Specific Traps & Performance Invariants

- **`Gfx::SharedImage` variant visitors**: Adding or changing a backing type in `Libraries/LibGfx/SharedImage.{h,cpp}` requires updating `SharedImageBuffer::import_from_shared_image` in `Libraries/LibGfx/SharedImageBuffer.cpp` and `Zendia/Libraries/HubProtocol/src/ipc_types.rs`.
- **`freya-engine` vs `freya-skia-safe` exports**: `freya_engine::prelude` does not re-export `skia_safe::image::CachingHint`. For GPU `SkImage` readback inside `freya-winit`, render to a temporary `freya_engine::prelude::render_target` and call `surface.read_pixels(...)`.
- **`windows-sys` symbols**: Use `SetProcessWorkingSetSize` (not `SetProcessWorkingSetSizeEx`) under `windows_sys::Win32::System::Threading`.
- **Startup prewarming (`freya_winit::prewarm_startup`)**: Pre-construct `SkFontMgr::default()` on `freya-font-prewarm` and transfer it via `SendFontMgr` into `launch_inner()` (never construct and drop it on Linux, which wastes an isolated `FcConfig`), alongside `libvulkan` (`VULKAN_ENTRY`) on Linux and ANGLE DLLs/D3D11 on Windows.
- **Unloaded tabs & folders RAM invariants**:
  - Keep `FaviconImage` deflate-compressed and content-interned at rest (capped at `MAX_FAVICON_SIDE = 64`), decoding RGBA lazily only on render.
  - Keep `SessionHistoryBlob` deflate-compressed in a shared `Arc<[u8]>` and strip `tab_session_history` in `BrowserModel::project_for_window()` so UI windows never clone it.
  - Keep `FolderHeaderRow` free of `Vec<Tab>` clones, avoid building child elements for collapsed folders, preserve quantized-viewport virtualization in `sidebar/mod.rs` + `folder.rs`, and call `trim_process_memory()` after bulk session restore/save.
  - When verifying large folder-tab profiles, measure real per-process `smaps_rollup` PSS with `continue_where_left_off: true` across both collapsed and expanded 500-tab `session.json` profiles using `Zendia/Tests/Performance/virtual_desktop.py` (`Desktop()` takes no arguments).
