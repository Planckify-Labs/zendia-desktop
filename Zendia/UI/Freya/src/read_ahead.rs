/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Fetches what a start needs from the disk in one go.
//!
//! Linux reads programs and libraries as they are used, in hundreds of small pieces that a start waits for one after the
//! other. After a boot, that is most of the time until the first window. Windows learns by itself what to fetch.

use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::{Component, Path, PathBuf};

/// Written by `Meta/packaging/linux.py`: files of the package in the order a start needs them, one per line.
const LIST: &str = "share/Lagom/read-at-start.txt";

/// The kernel fetches no more than this for one request, and doesn't say so. It's what most disks are set to read ahead.
const PIECE: libc::off_t = 128 * 1024;

/// `FUSE_SUPER_MAGIC`: on AppImage (`squashfuse`), prefetching 188 MB forces userspace decompression of cold code.
const FUSE_SUPER_MAGIC: i64 = 0x6573_5546;

/// Has the kernel fetch the files, on a thread of its own. That takes few milliseconds when they are in memory already.
pub fn start() {
    let _ = std::thread::Builder::new()
        .name("zendia-read-ahead".to_owned())
        .spawn(|| {
            lower_io_priority();
            let Some(package) = std::env::current_exe()
                .ok()
                .and_then(|program| Some(program.parent()?.parent()?.to_path_buf()))
            else {
                return;
            };
            // NB: Only packages have the list.
            let Ok(list) = std::fs::read_to_string(package.join(LIST)) else {
                return;
            };
            if is_fuse_mount(&package) {
                return;
            }
            files(&package, &list).for_each(|path| fetch(&path));
        });
}

/// Puts background readahead at the lowest best-effort I/O priority (`IOPRIO_CLASS_BE`, level 7) so synchronous
/// demand page faults on the UI and Hub threads always preempt speculative prefetching.
fn lower_io_priority() {
    const IOPRIO_WHO_PROCESS: libc::c_int = 1;
    const IOPRIO_CLASS_BE: libc::c_int = 2;
    const IOPRIO_CLASS_SHIFT: u32 = 13;
    const LOWEST_BEST_EFFORT: libc::c_int = (IOPRIO_CLASS_BE << IOPRIO_CLASS_SHIFT) | 7;
    // SAFETY: Advisory syscall targeting only the calling thread (`who = 0`); failure is benign.
    unsafe {
        libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, 0, LOWEST_BEST_EFFORT);
    }
}

fn is_fuse_mount(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `file` is open and `stat` is a valid out-pointer for `fstatfs`.
    if unsafe { libc::fstatfs(file.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return false;
    }
    // SAFETY: Initialized by `fstatfs` on success.
    let stat = unsafe { stat.assume_init() };
    stat.f_type as i64 == FUSE_SUPER_MAGIC
}

fn files(package: &Path, list: &str) -> impl Iterator<Item = PathBuf> {
    list.lines()
        .filter(|line| !line.is_empty())
        .map(Path::new)
        .filter(|path| path.components().all(|part| matches!(part, Component::Normal(_))))
        .map(|path| package.join(path))
}

fn fetch(path: &Path) {
    let Ok(file) = File::open(path) else {
        return;
    };
    let Ok(size) = file.metadata().and_then(|about| {
        libc::off_t::try_from(about.len()).map_err(|_| std::io::Error::other("file length overflows off_t"))
    }) else {
        return;
    };
    let mut at: libc::off_t = 0;
    while at < size {
        // SAFETY: The file is open, and this only is a hint about it.
        let rc = unsafe { libc::posix_fadvise(file.as_raw_fd(), at, PIECE, libc::POSIX_FADV_WILLNEED) };
        if matches!(rc, libc::EBADF | libc::ESPIPE | libc::ENOSYS) {
            break;
        }
        let Some(next) = at.checked_add(PIECE) else {
            break;
        };
        at = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_files_of_the_package_are_read() {
        let list = "libexec/ladybird-hub\n\n/etc/passwd\n../secret\nlib/liba.so.1\n";
        let found: Vec<_> = files(Path::new("/opt/zendia"), list).collect();
        assert_eq!(
            found,
            [
                Path::new("/opt/zendia/libexec/ladybird-hub"),
                Path::new("/opt/zendia/lib/liba.so.1")
            ]
        );
    }
}
