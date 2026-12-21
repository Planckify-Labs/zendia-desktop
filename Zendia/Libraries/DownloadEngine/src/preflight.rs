// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Disk space preflight and filesystem file-size limit checks (`statvfs` / `statfs` on Unix, injectable trait for tests).

use crate::error::EngineError;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use zendia_download_protocol::DownloadErrorKind;

/// Linux `statfs` magic number for FAT / VFAT / MSDOS filesystems (`0x4d44`).
pub const MSDOS_SUPER_MAGIC: u64 = 0x4d44;

/// Maximum single file size on FAT32 (`4 GiB - 1` = `4_294_967_295` bytes).
pub const FAT32_MAX_FILE_BYTES: u64 = u32::MAX as u64;

/// Small safety headroom (`1 MiB`) kept above exact remaining download bytes on real OS volumes when large enough.
const SAFETY_HEADROOM_BYTES: u64 = 1024 * 1024;

/// Filesystem capacity and per-file size limit observed for a target directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskSpaceInfo {
    pub available_bytes: u64,
    pub total_volume_bytes: u64,
    pub fs_magic: Option<u64>,
    pub max_file_bytes: Option<u64>,
}

/// Injectable filesystem space query used before starting a download and periodically while transferring.
pub trait DiskSpaceProvider: Send + Sync {
    fn query(&self, dir: &Path) -> Result<DiskSpaceInfo, EngineError>;
}

/// Production [`DiskSpaceProvider`] backed by OS `statvfs` / `statfs`.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsDiskSpaceProvider;

impl DiskSpaceProvider for OsDiskSpaceProvider {
    fn query(&self, dir: &Path) -> Result<DiskSpaceInfo, EngineError> {
        query_os_disk_space(dir)
    }
}

/// Deterministic mock [`DiskSpaceProvider`] for unit and `DownloadLab` integration tests.
pub struct MockDiskSpaceProvider {
    available_bytes: AtomicU64,
    max_file_bytes: Option<u64>,
}

impl MockDiskSpaceProvider {
    pub fn new(available_bytes: u64, max_file_bytes: Option<u64>) -> Self {
        Self {
            available_bytes: AtomicU64::new(available_bytes),
            max_file_bytes,
        }
    }

    pub fn fat32(available_bytes: u64) -> Self {
        Self::new(available_bytes, Some(FAT32_MAX_FILE_BYTES))
    }

    pub fn set_available_bytes(&self, available_bytes: u64) {
        self.available_bytes.store(available_bytes, Ordering::SeqCst);
    }
}

impl DiskSpaceProvider for MockDiskSpaceProvider {
    fn query(&self, _dir: &Path) -> Result<DiskSpaceInfo, EngineError> {
        let avail = self.available_bytes.load(Ordering::SeqCst);
        Ok(DiskSpaceInfo {
            available_bytes: avail,
            total_volume_bytes: avail,
            fs_magic: (self.max_file_bytes == Some(FAT32_MAX_FILE_BYTES)).then_some(MSDOS_SUPER_MAGIC),
            max_file_bytes: self.max_file_bytes,
        })
    }
}

/// Validates that `dir`'s filesystem supports `total_file_bytes` and has enough free space for `remaining_bytes`.
pub fn check_disk_preflight(
    provider: &dyn DiskSpaceProvider,
    dir: &Path,
    remaining_bytes: u64,
    total_file_bytes: Option<u64>,
) -> Result<DiskSpaceInfo, EngineError> {
    let info = provider.query(dir)?;

    if let (Some(total), Some(max_file)) = (total_file_bytes, info.max_file_bytes)
        && total > max_file
    {
        return Err(EngineError::new(
            DownloadErrorKind::FileTooLargeForFs,
            format!(
                "File size ({total} bytes) exceeds destination filesystem limit ({max_file} bytes, e.g. FAT32 4 GiB cap)"
            ),
            false,
        ));
    }

    // Require a small safety margin only on large volumes (> 64 MiB) so tiny tmpfs mounts in tests remain exact.
    let margin = if info.total_volume_bytes > 64 * 1024 * 1024 {
        SAFETY_HEADROOM_BYTES
    } else {
        0
    };
    let required = remaining_bytes.saturating_add(margin);
    if remaining_bytes > 0 && info.available_bytes < required {
        return Err(EngineError::new(
            DownloadErrorKind::DiskFull,
            format!(
                "Not enough free disk space in `{}` ({} available, {} needed)",
                dir.display(),
                info.available_bytes,
                remaining_bytes
            ),
            false,
        ));
    }

    Ok(info)
}

#[cfg(unix)]
fn query_os_disk_space(dir: &Path) -> Result<DiskSpaceInfo, EngineError> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let probe_path = if dir.exists() {
        dir
    } else {
        dir.ancestors().find(|p| p.exists()).unwrap_or_else(|| Path::new("/"))
    };
    let c_path = CString::new(probe_path.as_os_str().as_bytes())
        .map_err(|_| EngineError::protocol("invalid NUL byte in target directory path"))?;

    // SAFETY: `statvfs` writes into zeroed POD struct `vfs` and reads NUL-terminated `c_path`.
    let mut vfs: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut vfs) };
    if rc != 0 {
        return Err(EngineError::io(
            "checking free disk space",
            &std::io::Error::last_os_error(),
        ));
    }

    let unit = if vfs.f_frsize > 0 {
        vfs.f_frsize as u64
    } else {
        vfs.f_bsize as u64
    };
    let available_bytes = (vfs.f_bavail as u64).saturating_mul(unit);
    let total_volume_bytes = (vfs.f_blocks as u64).saturating_mul(unit);

    let fs_magic = query_linux_fs_magic(&c_path);
    let max_file_bytes = (fs_magic == Some(MSDOS_SUPER_MAGIC)).then_some(FAT32_MAX_FILE_BYTES);

    Ok(DiskSpaceInfo {
        available_bytes,
        total_volume_bytes,
        fs_magic,
        max_file_bytes,
    })
}

#[cfg(target_os = "linux")]
fn query_linux_fs_magic(c_path: &std::ffi::CString) -> Option<u64> {
    // SAFETY: `statfs` writes into zeroed `libc::statfs` for valid NUL-terminated `c_path`.
    let mut sfs: libc::statfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statfs(c_path.as_ptr(), &mut sfs) };
    (rc == 0).then_some(sfs.f_type as u64)
}

#[cfg(all(unix, not(target_os = "linux")))]
fn query_linux_fs_magic(_c_path: &std::ffi::CString) -> Option<u64> {
    None
}

#[cfg(windows)]
fn query_os_disk_space(dir: &Path) -> Result<DiskSpaceInfo, EngineError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let probe_path = if dir.exists() {
        dir
    } else {
        dir.ancestors().find(|p| p.exists()).unwrap_or(dir)
    };
    let wide: Vec<u16> = probe_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_available: u64 = 0;
    let mut total_bytes: u64 = 0;
    let mut total_free: u64 = 0;
    // SAFETY: `wide` is NUL-terminated UTF-16 and all output pointers are valid local u64s.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_available,
            &mut total_bytes,
            &mut total_free,
        )
    };
    if ok == 0 {
        return Err(EngineError::io(
            "checking free disk space",
            &std::io::Error::last_os_error(),
        ));
    }

    // Check filesystem type (FAT / FAT32 have a 4 GiB - 1 max file size limit).
    let max_file_bytes = {
        use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
        let mut root_buf = [0u16; 260];
        let mut fs_name = [0u16; 64];
        let got_root = unsafe {
            GetVolumePathNameW(wide.as_ptr(), root_buf.as_mut_ptr(), root_buf.len() as u32)
        };
        if got_root != 0
            && unsafe {
                GetVolumeInformationW(
                    root_buf.as_ptr(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    fs_name.as_mut_ptr(),
                    fs_name.len() as u32,
                )
            } != 0
        {
            let end = fs_name.iter().position(|&c| c == 0).unwrap_or(fs_name.len());
            let fs = String::from_utf16_lossy(&fs_name[..end]).to_ascii_uppercase();
            if fs == "FAT" || fs == "FAT32" {
                Some(u64::from(u32::MAX))
            } else {
                None
            }
        } else {
            None
        }
    };

    Ok(DiskSpaceInfo {
        available_bytes: free_available,
        total_volume_bytes: total_bytes,
        fs_magic: None,
        max_file_bytes,
    })
}

#[cfg(not(any(unix, windows)))]
fn query_os_disk_space(_dir: &Path) -> Result<DiskSpaceInfo, EngineError> {
    Ok(DiskSpaceInfo {
        available_bytes: u64::MAX,
        total_volume_bytes: u64::MAX,
        fs_magic: None,
        max_file_bytes: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_fat32_4gib_limit_and_disk_full() {
        let fat = MockDiskSpaceProvider::fat32(50 * 1024 * 1024 * 1024);
        let err = check_disk_preflight(
            &fat,
            Path::new("/mnt/usb"),
            5 * 1024 * 1024 * 1024,
            Some(5 * 1024 * 1024 * 1024),
        )
        .unwrap_err();
        assert_eq!(err.kind, DownloadErrorKind::FileTooLargeForFs);

        // 2 GiB file fits on FAT32.
        assert!(
            check_disk_preflight(
                &fat,
                Path::new("/mnt/usb"),
                2 * 1024 * 1024 * 1024,
                Some(2 * 1024 * 1024 * 1024)
            )
            .is_ok()
        );

        let tight = MockDiskSpaceProvider::new(10 * 1024 * 1024, None);
        let full_err =
            check_disk_preflight(&tight, Path::new("/tmp"), 12 * 1024 * 1024, Some(12 * 1024 * 1024)).unwrap_err();
        assert_eq!(full_err.kind, DownloadErrorKind::DiskFull);
    }

    #[test]
    fn os_disk_space_provider_queries_shm() {
        let provider = OsDiskSpaceProvider;
        let info = provider.query(Path::new("/dev/shm")).unwrap();
        assert!(info.available_bytes > 0);
    }
}
