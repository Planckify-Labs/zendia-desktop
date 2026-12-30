/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Memory that the browser doesn't need for now, given back at the few moments where that is worth it.
//!
//! What a program lets go of has to be fetched again when it's used again. After the start that makes the first menu about
//! 4 ms late, once, and an empty browser takes a third of the memory. Doing so again and again while the browser is in use
//! is not worth it: on Windows, emptying the working set after each tab change did that.

/// Releases what only the start needed, a while after it. Most of the program's code is that, and so is LLVM, which AMD's
/// driver brings along and sets up without compiling anything with it.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub fn release_memory_of_the_start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("zendia-start-end".to_owned())
            .spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(3));
                #[cfg(target_os = "linux")]
                release_program_pages();
                #[cfg(target_os = "windows")]
                empty_working_set_when_quiet();
            });
    });
}

/// Schedules a debounced, rate-limited heap trim (10 s after the last tab/window close, at most once per 30 s)
/// on a single parked worker thread so freed arenas return promptly to the OS without extra idle wakeups or
/// active-browsing page-fault stalls.
pub fn schedule_post_close_trim() {
    use std::sync::{Condvar, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    const DEBOUNCE: Duration = Duration::from_secs(10);
    const MIN_INTERVAL: Duration = Duration::from_secs(30);

    struct State {
        deadline: Option<Instant>,
        last_trim: Option<Instant>,
        worker_started: bool,
    }

    static TRIM: OnceLock<(Mutex<State>, Condvar)> = OnceLock::new();
    let (lock, cvar) = TRIM.get_or_init(|| {
        (
            Mutex::new(State {
                deadline: None,
                last_trim: None,
                worker_started: false,
            }),
            Condvar::new(),
        )
    });

    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let earliest = state.last_trim.map(|t| t + MIN_INTERVAL).unwrap_or(now);
    state.deadline = Some((now + DEBOUNCE).max(earliest));
    let spawn_worker = !state.worker_started;
    if spawn_worker {
        state.worker_started = true;
    }
    cvar.notify_all();
    drop(state);

    if spawn_worker {
        let _ = std::thread::Builder::new()
            .name("zendia-heap-trim".to_owned())
            .spawn(move || {
                let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    let Some(deadline) = state.deadline else {
                        state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
                        continue;
                    };
                    let now = Instant::now();
                    if now < deadline {
                        let (next, _) = cvar
                            .wait_timeout(state, deadline - now)
                            .unwrap_or_else(|e| e.into_inner());
                        state = next;
                        continue;
                    }
                    state.deadline = None;
                    state.last_trim = Some(now);
                    drop(state);
                    crate::runtime::trim_process_memory();
                    state = lock.lock().unwrap_or_else(|e| e.into_inner());
                }
            });
    }
}

/// Unmaps the read-only, file-backed code and constants of the program and its libraries. The kernel maps what is
/// used again.
#[cfg(target_os = "linux")]
fn release_program_pages() {
    // SAFETY: `sysconf(_SC_PAGESIZE)` has no side effects and returns the OS page size or -1 on error.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let Ok(mut page) = usize::try_from(page) else {
        return;
    };
    if page == 0 || !page.is_power_of_two() {
        return;
    }
    // SAFETY: The callback has the right signature, never unwinds, and `page` lives for the call.
    unsafe { libc::dl_iterate_phdr(Some(release_pages_of), (&raw mut page).cast()) };
}

/// Clips an inward-aligned read-only page range `[start, end)` against `excluded` writable/RELRO page ranges and
/// invokes `visit(piece_start, piece_end)` for every safe sub-range.
#[cfg(target_os = "linux")]
fn for_each_safe_range(start: usize, end: usize, excluded: &[(usize, usize)], mut visit: impl FnMut(usize, usize)) {
    if start >= end {
        return;
    }
    let mut pieces: [(usize, usize); 16] = [(0, 0); 16];
    let mut count = 1usize;
    pieces[0] = (start, end);
    for &(ex_start, ex_end) in excluded {
        if ex_start >= ex_end {
            continue;
        }
        let mut next: [(usize, usize); 16] = [(0, 0); 16];
        let mut next_count = 0usize;
        for &(p_start, p_end) in &pieces[..count] {
            if ex_end <= p_start || ex_start >= p_end {
                if next_count < next.len() {
                    next[next_count] = (p_start, p_end);
                    next_count += 1;
                }
                continue;
            }
            if p_start < ex_start && next_count < next.len() {
                next[next_count] = (p_start, ex_start);
                next_count += 1;
            }
            if ex_end < p_end && next_count < next.len() {
                next[next_count] = (ex_end, p_end);
                next_count += 1;
            }
        }
        pieces = next;
        count = next_count;
        if count == 0 {
            break;
        }
    }
    for &(p_start, p_end) in &pieces[..count] {
        if p_end > p_start {
            visit(p_start, p_end);
        }
    }
}

#[cfg(target_os = "linux")]
fn align_up(value: usize, page: usize) -> Option<usize> {
    let mask = page - 1;
    value.checked_add(mask).map(|v| v & !mask)
}

#[cfg(target_os = "linux")]
fn align_down(value: usize, page: usize) -> usize {
    value & !(page - 1)
}

/// Returns true if the DSO declares text relocations (`DT_TEXTREL` or `DF_TEXTREL`), meaning its read-only code
/// segments contain COW-dirtied pages that must never be discarded via `MADV_DONTNEED`.
#[cfg(target_os = "linux")]
unsafe fn has_text_relocations(base: usize, headers: &[libc::Elf64_Phdr]) -> bool {
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Elf64Dyn {
        d_tag: i64,
        d_val: u64,
    }
    const DT_NULL: i64 = 0;
    const DT_TEXTREL: i64 = 22;
    const DT_FLAGS: i64 = 30;
    const DF_TEXTREL: u64 = 0x4;

    for header in headers {
        if header.p_type != libc::PT_DYNAMIC || header.p_memsz == 0 {
            continue;
        }
        let Some(dyn_addr) = base.checked_add(header.p_vaddr as usize) else {
            return true;
        };
        let max_entries = (header.p_memsz as usize) / size_of::<Elf64Dyn>();
        let entries = dyn_addr as *const Elf64Dyn;
        for index in 0..max_entries {
            // SAFETY: `PT_DYNAMIC` is mapped inside this live DSO for `p_memsz` bytes.
            let entry = unsafe { *entries.add(index) };
            if entry.d_tag == DT_NULL {
                break;
            }
            if entry.d_tag == DT_TEXTREL || (entry.d_tag == DT_FLAGS && (entry.d_val & DF_TEXTREL) != 0) {
                return true;
            }
        }
    }
    false
}

/// # Safety
/// For `dl_iterate_phdr`, which describes a loaded library with `info` and keeps it loaded meanwhile.
#[cfg(target_os = "linux")]
unsafe extern "C" fn release_pages_of(
    info: *mut libc::dl_phdr_info,
    _: libc::size_t,
    data: *mut libc::c_void,
) -> libc::c_int {
    // SAFETY: `dl_iterate_phdr` passes a valid `info` and our `page` pointer.
    let (info, headers, page) = unsafe {
        if info.is_null() || data.is_null() {
            return 0;
        }
        let info = &*info;
        if info.dlpi_phdr.is_null() || info.dlpi_phnum == 0 {
            return 0;
        }
        let page = *data.cast::<usize>();
        (
            info,
            std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum.into()),
            page,
        )
    };
    if !info.dlpi_name.is_null() {
        // SAFETY: `dlpi_name` is a NUL-terminated string owned by the dynamic linker.
        let name = unsafe { std::ffi::CStr::from_ptr(info.dlpi_name) }.to_bytes();
        if name.windows(b"linux-vdso".len()).any(|w| w == b"linux-vdso") {
            return 0;
        }
    }
    let base = info.dlpi_addr as usize;
    // SAFETY: `headers` belong to a live loaded DSO kept pinned by `dl_iterate_phdr`.
    if unsafe { has_text_relocations(base, headers) } {
        return 0;
    }

    // Collect every OS page that overlaps a writable PT_LOAD or PT_GNU_RELRO segment so that on 16K/64K kernels or
    // `-z noseparate-code` binaries we never discard a page shared with relocated/writable data.
    let mut excluded: [(usize, usize); 16] = [(0, 0); 16];
    let mut excluded_count = 0usize;
    for header in headers {
        let is_writable_load = header.p_type == libc::PT_LOAD && (header.p_flags & libc::PF_W) != 0;
        let is_relro = header.p_type == libc::PT_GNU_RELRO;
        if (!is_writable_load && !is_relro) || header.p_memsz == 0 {
            continue;
        }
        let Some(seg_start) = base.checked_add(header.p_vaddr as usize) else {
            return 0;
        };
        let Some(seg_end) = seg_start.checked_add(header.p_memsz as usize) else {
            return 0;
        };
        let Some(ex_end) = align_up(seg_end, page) else {
            return 0;
        };
        if excluded_count >= excluded.len() {
            // Unexpectedly many writable/RELRO segments: skip this DSO safely.
            return 0;
        }
        excluded[excluded_count] = (align_down(seg_start, page), ex_end);
        excluded_count += 1;
    }

    for header in headers {
        // NB: Only whole OS pages strictly inside file-backed, read-only `PT_LOAD` segments can safely be evicted.
        if header.p_type != libc::PT_LOAD || (header.p_flags & libc::PF_W) != 0 || header.p_filesz == 0 {
            continue;
        }
        let Some(seg_start) = base.checked_add(header.p_vaddr as usize) else {
            continue;
        };
        let Some(seg_file_end) = seg_start.checked_add(header.p_filesz as usize) else {
            continue;
        };
        let Some(start) = align_up(seg_start, page) else {
            continue;
        };
        let end = align_down(seg_file_end, page);
        for_each_safe_range(start, end, &excluded[..excluded_count], |piece_start, piece_end| {
            // SAFETY: These whole pages are immutable, file-backed, non-RELRO, non-TEXTREL mappings that fault back
            //         from the page cache on demand.
            unsafe { libc::madvise(piece_start as *mut _, piece_end - piece_start, libc::MADV_DONTNEED) };
        });
    }
    0
}

#[cfg(target_os = "windows")]
fn empty_working_set() {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    // SAFETY: These numbers ask Windows to empty the working set of this process.
    unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
}

#[cfg(target_os = "windows")]
mod windows_focus {
    use std::collections::HashSet;
    use std::sync::{Condvar, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    struct State {
        focused_windows: HashSet<u64>,
        generation: u64,
        last_activity: Instant,
        worker_started: bool,
    }

    static FOCUS: OnceLock<(Mutex<State>, Condvar)> = OnceLock::new();

    fn shared() -> &'static (Mutex<State>, Condvar) {
        FOCUS.get_or_init(|| {
            (
                Mutex::new(State {
                    focused_windows: HashSet::new(),
                    generation: 0,
                    last_activity: Instant::now(),
                    worker_started: false,
                }),
                Condvar::new(),
            )
        })
    }

    pub(super) fn empty_working_set_when_quiet() {
        let (lock, _) = shared();
        // Avoid mid-interaction jank if the user just switched windows/focused right around t = 3 s.
        let deadline = Instant::now() + Duration::from_secs(7);
        loop {
            let quiet_for = lock.lock().unwrap_or_else(|e| e.into_inner()).last_activity.elapsed();
            if quiet_for >= Duration::from_secs(1) || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        super::empty_working_set();
    }

    pub(super) fn focus_changed(window_id: u64, focused: bool) {
        let (lock, cvar) = shared();
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.generation = state.generation.wrapping_add(1);
        state.last_activity = Instant::now();
        if focused {
            state.focused_windows.insert(window_id);
            cvar.notify_all();
            return;
        }
        state.focused_windows.remove(&window_id);
        if !state.focused_windows.is_empty() {
            return;
        }
        let spawn_worker = !state.worker_started;
        if spawn_worker {
            state.worker_started = true;
        }
        cvar.notify_all();
        drop(state);

        if spawn_worker {
            let _ = std::thread::Builder::new()
                .name("zendia-background".to_owned())
                .spawn(background_worker);
        }
    }

    fn background_worker() {
        const BACKGROUND_DELAY: Duration = Duration::from_secs(60);
        let (lock, cvar) = shared();
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            while !state.focused_windows.is_empty() {
                state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            let target_gen = state.generation;
            let deadline = Instant::now() + BACKGROUND_DELAY;
            let mut should_trim = true;
            while state.generation == target_gen && state.focused_windows.is_empty() {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let (next_state, _) = cvar.wait_timeout(state, remaining).unwrap_or_else(|e| e.into_inner());
                state = next_state;
            }
            if state.generation != target_gen || !state.focused_windows.is_empty() {
                should_trim = false;
            }
            if should_trim {
                drop(state);
                super::empty_working_set();
                state = lock.lock().unwrap_or_else(|e| e.into_inner());
                // Wait for the next focus change before trimming again.
                while state.generation == target_gen {
                    state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn empty_working_set_when_quiet() {
    windows_focus::empty_working_set_when_quiet();
}

/// For Windows: once every browser window has been in the background for a minute, its memory leaves the working set.
/// Not right away, since people come back from a glance at another window, and never while any window is focused.
#[cfg(target_os = "windows")]
pub fn app_focus_changed(window_id: u64, focused: bool) {
    windows_focus::focus_changed(window_id, focused);
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn released_code_still_runs() {
        let before = format!("{:.2}", 2f64.sqrt());
        super::release_program_pages();
        assert_eq!(format!("{:.2}", 2f64.sqrt()), before);
        assert_eq!("Zendia".to_lowercase(), "zendia");
    }

    #[test]
    fn inward_alignment_and_exclusion_never_touch_shared_writable_pages() {
        let page = 65536usize;
        // Read-only segment ends mid-64K page; writable segment begins on the same 64K page.
        let ro_start = 0x10_0000;
        let ro_end = 0x12_4000;
        let rw_start = 0x12_5000;
        let rw_end = 0x13_1000;
        let excluded = [(align_down(rw_start, page), align_up(rw_end, page).unwrap())];
        let start = align_up(ro_start, page).unwrap();
        let end = align_down(ro_end, page);
        let mut ranges = Vec::new();
        for_each_safe_range(start, end, &excluded, |a, b| ranges.push((a, b)));
        assert_eq!(ranges, vec![(0x10_0000, 0x12_0000)]);
        assert!(ranges[0].1 <= excluded[0].0);
    }
}
