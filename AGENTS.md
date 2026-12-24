---
description: Working guardrails for Zendia/Ladybird optimization, cross-platform builds, and tight-disk safety on this machine.
---

# Engineering Guardrails

## Delivery & Quality
- **Real implementations only**: Never leave scaffolding, stubs, or placeholder paths unless explicitly requested. Ship complete end-to-end implementations.
- **Fix bugs proactively**: When you uncover bugs, broken tests, compile errors, or regressions while working, fix them immediately without waiting to be asked.
- **Never sacrifice UI/UX for performance**: Performance and RAM optimizations must preserve visual fidelity, animations, LiquidGlass adaptation, sidebar folder behaviors (expand/collapse animation, active tab in collapsed folder, hover popup, drag-drop, rename), and Windows Acrylic/Mica.
- **Both Linux and Windows**: Design startup, memory, and GPU optimizations for both Linux and Windows, and run the Windows MSVC cross-check before finishing.
- **Clean diffs & git discipline**: Format only the files you edited (`rustfmt --edition 2024 <files>`); never run workspace-wide formatting that touches unrelated vendored files (e.g. untouched `Zendia/Vendor/freya-winit` files). Commit only when explicitly asked.

## Tight-Disk Storage Safety (Machine-Specific Override)
Disk space on this machine is constrained (`/` and `/home`). Prevent out-of-space force-closes aggressively:
- Check `df -h / /home` before heavy builds or benchmarks.
- Always run Cargo debug/test commands with `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0` to avoid multi-GB debuginfo.
- Delete disposable artifacts immediately after use:
  - `Zendia/target/debug`
  - `Build/release/cargo/workspace-tests`
  - Scratch `perf.py install` directories (e.g. `<scratch>/perf-*`)
- **Never delete** expensive incremental release caches unless explicitly instructed: `Build/release/` (except `Build/release/cargo/workspace-tests`), `Build/caches/`, `Build/vcpkg-release/`, or `Zendia/target/release/`.
- Always exclude `target/` when grepping inside `Zendia/` (`grep --exclude-dir=target`).
