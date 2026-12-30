/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The sandbox profiles of Zendia's service processes: Landlock and seccomp on Linux, Seatbelt on macOS.
//!
//! Each service enters its profile as it starts, before it reads any untrusted input. ExtensionServer
//! and AgentServer get strict profiles; InputServer gets a light one.
//!
//! See `Zendia/Documentation/Architecture.md`, "Sandboxing".

use std::fmt;
use std::path::PathBuf;

/// What a Zendia service process is permitted to touch once locked down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SandboxProfile {
    /// Unpacks extension packages and runs on their data: IPC, read-write access only to `data_dir`, optional
    /// read-only access to explicitly loaded local extension paths, and no direct outbound network sockets.
    ExtensionServer {
        data_dir: PathBuf,
        read_only_paths: Vec<PathBuf>,
    },
    /// Reads untrusted page text and holds model API keys: IPC, network, and its trace directory.
    AgentServer { trace_dir: PathBuf },
    /// Runs profile scripts: IPC and read-only access to the config directory, no network.
    InputServer { config_dir: PathBuf },
    /// Streams untrusted network files and supervises helper processes: IPC, outbound network, read-write access to
    /// `download_dirs` and `state_dir`, and execute access to `helper_dir` and system runtime libraries.
    DownloadServer {
        download_dirs: Vec<PathBuf>,
        state_dir: PathBuf,
        helper_dir: PathBuf,
    },
    /// Runs the BitTorrent session: IPC, outbound network, and read-write access to `download_dirs` and `state_dir`.
    TorrentServer {
        download_dirs: Vec<PathBuf>,
        state_dir: PathBuf,
    },
    /// Runs Firefox Accounts and Sync: IPC, outbound HTTPS, and read-write access only to its own `state_dir`.
    SyncServer { state_dir: PathBuf },
}

/// Outcome of attempting to enter a sandbox profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SandboxOutcome {
    /// All requested restrictions (filesystem + syscall filter) are enforced.
    Enforced,
    /// Some restrictions could not be applied on this kernel/platform (e.g. Landlock unsupported), so the process runs
    /// with partial confinement.
    Degraded { reason: String },
    /// Sandbox skipped explicitly via `ZENDIA_DISABLE_SANDBOX=1`.
    Disabled,
}

#[derive(Debug)]
pub struct SandboxError {
    pub message: String,
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SandboxError {}

/// Locks the current process into `profile`. Must be called before parsing untrusted input.
pub fn enter_sandbox(profile: &SandboxProfile) -> Result<SandboxOutcome, SandboxError> {
    if std::env::var_os("ZENDIA_DISABLE_SANDBOX").is_some_and(|v| v == "1" || v == "true") {
        return Ok(SandboxOutcome::Disabled);
    }

    #[cfg(target_os = "linux")]
    {
        linux::enter(profile)
    }

    #[cfg(target_os = "windows")]
    {
        windows::enter(profile)
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = profile;
        Ok(SandboxOutcome::Degraded {
            reason: "OS sandbox not implemented for this platform yet".to_string(),
        })
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::{SandboxError, SandboxOutcome, SandboxProfile};
    use std::ffi::c_void;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS,
        JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES,
        JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
        JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicUIRestrictions,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, ProcessExtensionPointDisablePolicy, ProcessImageLoadPolicy, SetProcessMitigationPolicy,
    };

    pub fn enter(profile: &SandboxProfile) -> Result<SandboxOutcome, SandboxError> {
        // 1. Apply kernel process mitigations (block remote/low-IL DLL loads, disable legacy extension points).
        //    Avoid ProcessStrictHandleCheckPolicy because benign invalid-handle probes inside Windows system DLLs
        //    (WinHTTP/SChannel/COM) raise STATUS_INVALID_HANDLE. Each policy struct is a single `DWORD` (`u32`) bitfield.
        // NoRemoteImages (0x1) | NoLowMandatoryLabelImages (0x2)
        let img_policy: u32 = 0x1 | 0x2;
        let _ = unsafe {
            SetProcessMitigationPolicy(
                ProcessImageLoadPolicy,
                (&img_policy as *const u32).cast::<c_void>(),
                std::mem::size_of::<u32>(),
            )
        };

        // DisableExtensionPoints (0x1)
        let ext_policy: u32 = 0x1;
        let _ = unsafe {
            SetProcessMitigationPolicy(
                ProcessExtensionPointDisablePolicy,
                (&ext_policy as *const u32).cast::<c_void>(),
                std::mem::size_of::<u32>(),
            )
        };

        // 2. Confine the service in an anonymous Win32 Job Object (UI restrictions + no child process spawning for
        //    profiles that never exec external binaries).
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Ok(SandboxOutcome::Degraded {
                reason: "CreateJobObjectW failed; process mitigations applied".to_string(),
            });
        }

        let allow_children = matches!(
            profile,
            SandboxProfile::AgentServer { .. } | SandboxProfile::DownloadServer { .. }
        );
        let apply_ui_restrictions = !matches!(profile, SandboxProfile::AgentServer { .. });

        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if !allow_children {
            limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            limits.BasicLimitInformation.ActiveProcessLimit = 1;
        }
        let ok_limits = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };

        if apply_ui_restrictions {
            let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
                UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
                    | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                    | JOB_OBJECT_UILIMIT_EXITWINDOWS
                    | JOB_OBJECT_UILIMIT_GLOBALATOMS
                    | JOB_OBJECT_UILIMIT_HANDLES
                    | JOB_OBJECT_UILIMIT_READCLIPBOARD
                    | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
                    | JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
            };
            let _ = unsafe {
                SetInformationJobObject(
                    job,
                    JobObjectBasicUIRestrictions,
                    (&ui as *const JOBOBJECT_BASIC_UI_RESTRICTIONS).cast::<c_void>(),
                    std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
                )
            };
        }

        // Intentionally leak the Job handle for the lifetime of this service process so the job persists until exit.
        let assigned = unsafe { AssignProcessToJobObject(job, GetCurrentProcess()) };
        if ok_limits != 0 && assigned != 0 {
            Ok(SandboxOutcome::Enforced)
        } else {
            Ok(SandboxOutcome::Degraded {
                reason: "Windows Job Object confinement unavailable (parent job may restrict nesting); process mitigations active"
                    .to_string(),
            })
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{SandboxError, SandboxOutcome, SandboxProfile};
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1 << 0;
    const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;

    const LANDLOCK_ACCESS_FS_EXECUTE: u64 = 1 << 0;
    const LANDLOCK_ACCESS_FS_WRITE_FILE: u64 = 1 << 1;
    const LANDLOCK_ACCESS_FS_READ_FILE: u64 = 1 << 2;
    const LANDLOCK_ACCESS_FS_READ_DIR: u64 = 1 << 3;
    const LANDLOCK_ACCESS_FS_REMOVE_DIR: u64 = 1 << 4;
    const LANDLOCK_ACCESS_FS_REMOVE_FILE: u64 = 1 << 5;
    const LANDLOCK_ACCESS_FS_MAKE_CHAR: u64 = 1 << 6;
    const LANDLOCK_ACCESS_FS_MAKE_DIR: u64 = 1 << 7;
    const LANDLOCK_ACCESS_FS_MAKE_REG: u64 = 1 << 8;
    const LANDLOCK_ACCESS_FS_MAKE_SOCK: u64 = 1 << 9;
    const LANDLOCK_ACCESS_FS_MAKE_FIFO: u64 = 1 << 10;
    const LANDLOCK_ACCESS_FS_MAKE_BLOCK: u64 = 1 << 11;
    const LANDLOCK_ACCESS_FS_MAKE_SYM: u64 = 1 << 12;
    const LANDLOCK_ACCESS_FS_REFER: u64 = 1 << 13;
    const LANDLOCK_ACCESS_FS_TRUNCATE: u64 = 1 << 14;
    const LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0;
    const LANDLOCK_SCOPE_SIGNAL: u64 = 1 << 1;

    const ABI1_ALL_FS: u64 = LANDLOCK_ACCESS_FS_EXECUTE
        | LANDLOCK_ACCESS_FS_WRITE_FILE
        | LANDLOCK_ACCESS_FS_READ_FILE
        | LANDLOCK_ACCESS_FS_READ_DIR
        | LANDLOCK_ACCESS_FS_REMOVE_DIR
        | LANDLOCK_ACCESS_FS_REMOVE_FILE
        | LANDLOCK_ACCESS_FS_MAKE_CHAR
        | LANDLOCK_ACCESS_FS_MAKE_DIR
        | LANDLOCK_ACCESS_FS_MAKE_REG
        | LANDLOCK_ACCESS_FS_MAKE_SOCK
        | LANDLOCK_ACCESS_FS_MAKE_FIFO
        | LANDLOCK_ACCESS_FS_MAKE_BLOCK
        | LANDLOCK_ACCESS_FS_MAKE_SYM;

    const READ_DIR_ACCESS: u64 = LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_READ_DIR;
    const READ_FILE_ACCESS: u64 = LANDLOCK_ACCESS_FS_READ_FILE;
    const RW_DIR_ACCESS: u64 = LANDLOCK_ACCESS_FS_READ_FILE
        | LANDLOCK_ACCESS_FS_READ_DIR
        | LANDLOCK_ACCESS_FS_WRITE_FILE
        | LANDLOCK_ACCESS_FS_REMOVE_DIR
        | LANDLOCK_ACCESS_FS_REMOVE_FILE
        | LANDLOCK_ACCESS_FS_MAKE_DIR
        | LANDLOCK_ACCESS_FS_MAKE_REG;

    #[repr(C)]
    struct LandlockRulesetAttr {
        handled_access_fs: u64,
        handled_access_net: u64,
        scoped: u64,
    }

    #[repr(C, packed)]
    struct LandlockPathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    pub(super) fn enter(profile: &SandboxProfile) -> Result<SandboxOutcome, SandboxError> {
        // Required before both Landlock and seccomp-bpf without CAP_SYS_ADMIN.
        // SAFETY: prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) takes integer arguments only.
        let rc = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
        if rc != 0 {
            return Err(SandboxError {
                message: format!("prctl(PR_SET_NO_NEW_PRIVS) failed: {}", std::io::Error::last_os_error()),
            });
        }

        let mut degraded_reasons = Vec::new();
        if let Err(reason) = apply_landlock(profile) {
            degraded_reasons.push(reason);
        }

        let block_network = matches!(
            profile,
            SandboxProfile::ExtensionServer { .. } | SandboxProfile::InputServer { .. }
        );
        let apply_seccomp = !matches!(profile, SandboxProfile::AgentServer { .. });
        let allow_exec = matches!(profile, SandboxProfile::DownloadServer { .. });
        if apply_seccomp && let Err(reason) = apply_seccomp_filter(block_network, allow_exec) {
            degraded_reasons.push(reason);
        }

        if degraded_reasons.is_empty() {
            Ok(SandboxOutcome::Enforced)
        } else {
            Ok(SandboxOutcome::Degraded {
                reason: degraded_reasons.join("; "),
            })
        }
    }

    fn apply_landlock(profile: &SandboxProfile) -> Result<(), String> {
        // SAFETY: querying the Landlock ABI version with NULL attr and size 0.
        let abi = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<LandlockRulesetAttr>(),
                0usize,
                LANDLOCK_CREATE_RULESET_VERSION,
            )
        };
        if abi < 1 {
            return Err(format!("Landlock unavailable ({})", std::io::Error::last_os_error()));
        }

        let mut handled_fs = ABI1_ALL_FS;
        if abi >= 2 {
            handled_fs |= LANDLOCK_ACCESS_FS_REFER;
        }
        if abi >= 3 {
            handled_fs |= LANDLOCK_ACCESS_FS_TRUNCATE;
        }

        let use_abi6_scopes = abi >= 6 && !matches!(profile, SandboxProfile::AgentServer { .. });
        let attr = LandlockRulesetAttr {
            handled_access_fs: handled_fs,
            handled_access_net: 0,
            scoped: if use_abi6_scopes {
                LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET | LANDLOCK_SCOPE_SIGNAL
            } else {
                0
            },
        };
        let attr_size = if use_abi6_scopes {
            std::mem::size_of::<LandlockRulesetAttr>()
        } else {
            std::mem::size_of::<u64>()
        };
        // SAFETY: passing a valid pointer to LandlockRulesetAttr and its ABI-appropriate prefix byte size.
        let ruleset_fd = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                &attr as *const LandlockRulesetAttr,
                attr_size,
                0u32,
            )
        };
        if ruleset_fd < 0 {
            return Err(format!(
                "landlock_create_ruleset failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let ruleset_fd = ruleset_fd as i32;

        let rw_access = if abi >= 3 {
            RW_DIR_ACCESS | LANDLOCK_ACCESS_FS_TRUNCATE | LANDLOCK_ACCESS_FS_REFER
        } else if abi >= 2 {
            RW_DIR_ACCESS | LANDLOCK_ACCESS_FS_REFER
        } else {
            RW_DIR_ACCESS
        } & handled_fs;

        let ro_dir_access = READ_DIR_ACCESS & handled_fs;
        let ro_exec_dir_access = (READ_DIR_ACCESS | LANDLOCK_ACCESS_FS_EXECUTE) & handled_fs;
        let ro_file_access = READ_FILE_ACCESS & handled_fs;

        let add_path_with = |path: &Path, writable: bool, executable: bool| {
            if !path.exists() {
                return;
            }
            let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
                return;
            };
            // SAFETY: c_path is NUL-terminated; O_PATH opens only a path descriptor.
            let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
            if fd < 0 {
                return;
            }
            let is_dir = path.is_dir();
            let allowed_access = if writable && is_dir && executable {
                (rw_access | LANDLOCK_ACCESS_FS_EXECUTE) & handled_fs
            } else if writable && is_dir {
                rw_access
            } else if is_dir && executable {
                ro_exec_dir_access
            } else if is_dir {
                ro_dir_access
            } else if writable {
                (LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_WRITE_FILE | LANDLOCK_ACCESS_FS_TRUNCATE)
                    & handled_fs
            } else if executable {
                (LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_EXECUTE) & handled_fs
            } else {
                ro_file_access
            };
            let rule = LandlockPathBeneathAttr {
                allowed_access,
                parent_fd: fd,
            };
            // SAFETY: passing a valid pointer to LandlockPathBeneathAttr.
            let _ = unsafe {
                libc::syscall(
                    libc::SYS_landlock_add_rule,
                    ruleset_fd,
                    LANDLOCK_RULE_PATH_BENEATH,
                    &rule as *const LandlockPathBeneathAttr,
                    0u32,
                )
            };
            // SAFETY: closing the O_PATH fd we just opened.
            unsafe { libc::close(fd) };
        };

        let add_path = |path: &Path, writable: bool| add_path_with(path, writable, false);

        // Timezone data is read-only and harmless for timestamps/alarms.
        add_path(Path::new("/etc/localtime"), false);

        match profile {
            SandboxProfile::ExtensionServer {
                data_dir,
                read_only_paths,
            } => {
                add_path(data_dir, true);
                for path in read_only_paths {
                    add_path(path, false);
                }
            }
            SandboxProfile::AgentServer { trace_dir } => {
                add_path(trace_dir, true);
            }
            SandboxProfile::InputServer { config_dir } => {
                add_path(config_dir, false);
            }
            SandboxProfile::DownloadServer {
                download_dirs,
                state_dir,
                helper_dir,
            } => {
                for sys_exec in ["/usr", "/lib", "/lib64", "/bin"] {
                    add_path_with(Path::new(sys_exec), false, true);
                }
                for sys_ro in [
                    "/etc",
                    "/dev/urandom",
                    "/proc/self",
                    "/run/systemd/resolve",
                    "/run/NetworkManager",
                ] {
                    add_path(Path::new(sys_ro), false);
                }
                // Helpers are installed here (after their signatures and digests are checked) and run from here.
                add_path_with(helper_dir, true, true);
                // Helpers run with standard input from /dev/null.
                add_path(Path::new("/dev/null"), true);
                // Temporary files live under `<state_dir>/tmp` (TMPDIR) rather than world-writable `/tmp`.
                add_path(state_dir, true);
                for dir in download_dirs {
                    add_path(dir, true);
                }
            }
            SandboxProfile::TorrentServer {
                download_dirs,
                state_dir,
            } => {
                for sys_ro in [
                    "/usr",
                    "/lib",
                    "/lib64",
                    "/etc",
                    "/dev/urandom",
                    "/proc/self",
                    "/run/systemd/resolve",
                    "/run/NetworkManager",
                ] {
                    add_path(Path::new(sys_ro), false);
                }
                // Temporary files live under `<state_dir>/tmp` (TMPDIR) rather than world-writable `/tmp`.
                add_path(state_dir, true);
                for dir in download_dirs {
                    add_path(dir, true);
                }
            }
            SandboxProfile::SyncServer { state_dir } => {
                for sys_ro in [
                    "/usr",
                    "/lib",
                    "/lib64",
                    "/etc",
                    "/dev/urandom",
                    "/proc/self",
                    "/run/systemd/resolve",
                    "/run/NetworkManager",
                ] {
                    add_path(Path::new(sys_ro), false);
                }
                add_path(Path::new("/dev/null"), true);
                add_path(state_dir, true);
            }
        }

        // SAFETY: enforcing the valid Landlock ruleset fd on the current thread/process.
        let restricted = unsafe { libc::syscall(libc::SYS_landlock_restrict_self, ruleset_fd, 0u32) };
        // SAFETY: closing ruleset_fd after restrict_self.
        unsafe { libc::close(ruleset_fd) };
        if restricted != 0 {
            return Err(format!(
                "landlock_restrict_self failed: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) struct SockFilter {
        pub(super) code: u16,
        pub(super) jt: u8,
        pub(super) jf: u8,
        pub(super) k: u32,
    }

    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    pub(super) fn build_seccomp_filter(block_network: bool, allow_exec: bool) -> Vec<SockFilter> {
        const BPF_LD: u16 = 0x00;
        const BPF_W: u16 = 0x00;
        const BPF_ABS: u16 = 0x20;
        const BPF_JMP: u16 = 0x05;
        const BPF_JEQ: u16 = 0x10;
        const BPF_JGE: u16 = 0x30;
        const BPF_K: u16 = 0x00;
        const BPF_RET: u16 = 0x06;

        const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
        const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
        const OFFSET_NR: u32 = 0;
        const OFFSET_ARCH: u32 = 4;
        const OFFSET_ARG0: u32 = 16;
        // Reject x32 ABI syscalls (__X32_SYSCALL_BIT = 0x4000_0000), which share AUDIT_ARCH_X86_64 on Linux.
        const X32_SYSCALL_BIT: u32 = 0x4000_0000;

        #[cfg(target_arch = "x86_64")]
        const AUDIT_ARCH: u32 = 0xc000_003e;
        #[cfg(target_arch = "aarch64")]
        const AUDIT_ARCH: u32 = 0xc000_00b7;

        let eperm = SECCOMP_RET_ERRNO | (libc::EPERM as u32);
        let enosys = SECCOMP_RET_ERRNO | (libc::ENOSYS as u32);
        let eacces = SECCOMP_RET_ERRNO | (libc::EACCES as u32);
        let nr_socket = libc::SYS_socket as u32;
        let af_unix = libc::AF_UNIX as u32;

        #[derive(Clone, Copy)]
        enum Target {
            Allow,
            Eperm,
            Enosys,
            Eacces,
        }

        let mut code: Vec<SockFilter> = Vec::with_capacity(32);
        let mut patches: Vec<(usize, bool, Target)> = Vec::new();

        // 0: load arch
        code.push(SockFilter {
            code: BPF_LD | BPF_W | BPF_ABS,
            jt: 0,
            jf: 0,
            k: OFFSET_ARCH,
        });
        // 1: if arch == native -> continue (next); else -> EPERM
        let arch_jmp = code.len();
        code.push(SockFilter {
            code: BPF_JMP | BPF_JEQ | BPF_K,
            jt: 0,
            jf: 0,
            k: AUDIT_ARCH,
        });
        patches.push((arch_jmp, false, Target::Eperm));

        // 2: load syscall nr
        code.push(SockFilter {
            code: BPF_LD | BPF_W | BPF_ABS,
            jt: 0,
            jf: 0,
            k: OFFSET_NR,
        });
        // 3: reject x32 ABI syscalls (nr >= 0x4000_0000)
        let x32_jmp = code.len();
        code.push(SockFilter {
            code: BPF_JMP | BPF_JGE | BPF_K,
            jt: 0,
            jf: 0,
            k: X32_SYSCALL_BIT,
        });
        patches.push((x32_jmp, true, Target::Eperm));

        // Always block high-risk kernel-attack-surface / cross-process inspection syscalls.
        let mut eperm_nrs: Vec<u32> = vec![
            libc::SYS_ptrace as u32,
            libc::SYS_bpf as u32,
            libc::SYS_userfaultfd as u32,
            libc::SYS_process_vm_readv as u32,
            libc::SYS_process_vm_writev as u32,
        ];
        if !allow_exec {
            eperm_nrs.push(libc::SYS_execve as u32);
            eperm_nrs.push(libc::SYS_execveat as u32);
        }
        for nr in eperm_nrs {
            let idx = code.len();
            code.push(SockFilter {
                code: BPF_JMP | BPF_JEQ | BPF_K,
                jt: 0,
                jf: 0,
                k: nr,
            });
            patches.push((idx, true, Target::Eperm));
        }

        // Deny io_uring with ENOSYS so runtimes fall back to epoll cleanly without exposing io_uring kernel paths.
        for nr in [
            libc::SYS_io_uring_setup as u32,
            libc::SYS_io_uring_enter as u32,
            libc::SYS_io_uring_register as u32,
        ] {
            let idx = code.len();
            code.push(SockFilter {
                code: BPF_JMP | BPF_JEQ | BPF_K,
                jt: 0,
                jf: 0,
                k: nr,
            });
            patches.push((idx, true, Target::Enosys));
        }

        if block_network {
            // Allowlist AF_UNIX only on socket(2); deny AF_INET, AF_INET6, AF_NETLINK, AF_PACKET, etc. with EACCES.
            let sock_jmp = code.len();
            code.push(SockFilter {
                code: BPF_JMP | BPF_JEQ | BPF_K,
                jt: 0,
                jf: 0,
                k: nr_socket,
            });
            patches.push((sock_jmp, false, Target::Allow));

            code.push(SockFilter {
                code: BPF_LD | BPF_W | BPF_ABS,
                jt: 0,
                jf: 0,
                k: OFFSET_ARG0,
            });
            let domain_jmp = code.len();
            code.push(SockFilter {
                code: BPF_JMP | BPF_JEQ | BPF_K,
                jt: 0,
                jf: 0,
                k: af_unix,
            });
            patches.push((domain_jmp, true, Target::Allow));
            patches.push((domain_jmp, false, Target::Eacces));
        }

        let lbl_allow = code.len();
        code.push(SockFilter {
            code: BPF_RET | BPF_K,
            jt: 0,
            jf: 0,
            k: SECCOMP_RET_ALLOW,
        });
        let lbl_eperm = code.len();
        code.push(SockFilter {
            code: BPF_RET | BPF_K,
            jt: 0,
            jf: 0,
            k: eperm,
        });
        let lbl_enosys = code.len();
        code.push(SockFilter {
            code: BPF_RET | BPF_K,
            jt: 0,
            jf: 0,
            k: enosys,
        });
        let lbl_eacces = code.len();
        code.push(SockFilter {
            code: BPF_RET | BPF_K,
            jt: 0,
            jf: 0,
            k: eacces,
        });

        for (idx, on_true, target) in patches {
            let dest = match target {
                Target::Allow => lbl_allow,
                Target::Eperm => lbl_eperm,
                Target::Enosys => lbl_enosys,
                Target::Eacces => lbl_eacces,
            };
            let delta = dest.checked_sub(idx + 1).expect("forward BPF jump");
            let delta_u8 = u8::try_from(delta).expect("BPF jump offset fits in u8");
            if on_true {
                code[idx].jt = delta_u8;
            } else {
                code[idx].jf = delta_u8;
            }
        }

        code
    }

    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    fn apply_seccomp_filter(block_network: bool, allow_exec: bool) -> Result<(), String> {
        #[repr(C)]
        struct SockFprog {
            len: u16,
            filter: *const SockFilter,
        }

        const SECCOMP_SET_MODE_FILTER: libc::c_ulong = 1;
        const SECCOMP_FILTER_FLAG_TSYNC: libc::c_ulong = 1;

        let filter = build_seccomp_filter(block_network, allow_exec);
        let prog = SockFprog {
            len: filter.len() as u16,
            filter: filter.as_ptr(),
        };
        // Prefer seccomp(SECCOMP_SET_MODE_FILTER, SECCOMP_FILTER_FLAG_TSYNC) so any helper thread already present
        // receives the same immutable BPF filter; fall back to prctl(PR_SET_SECCOMP) on older kernels.
        // SAFETY: installs an immutable BPF program on the calling thread (and sibling threads under TSYNC).
        let rc = unsafe {
            libc::syscall(
                libc::SYS_seccomp,
                SECCOMP_SET_MODE_FILTER,
                SECCOMP_FILTER_FLAG_TSYNC,
                &prog as *const SockFprog,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ENOSYS) {
            // SAFETY: prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &prog) installs an immutable BPF program.
            let prctl_rc = unsafe {
                libc::prctl(
                    libc::PR_SET_SECCOMP,
                    libc::SECCOMP_MODE_FILTER,
                    &prog as *const SockFprog,
                )
            };
            if prctl_rc == 0 {
                return Ok(());
            }
            return Err(format!("seccomp filter failed: {}", std::io::Error::last_os_error()));
        }
        Err(format!("seccomp filter failed: {err}"))
    }

    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    fn apply_seccomp_filter(_block_network: bool, _allow_exec: bool) -> Result<(), String> {
        Err("seccomp filter not implemented for this CPU architecture".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_server_profile_is_constructible() {
        let profile = SandboxProfile::ExtensionServer {
            data_dir: PathBuf::from("/tmp/zendia-test-ext"),
            read_only_paths: vec![PathBuf::from("/tmp/zendia-test-unpacked")],
        };
        assert_eq!(
            profile,
            SandboxProfile::ExtensionServer {
                data_dir: PathBuf::from("/tmp/zendia-test-ext"),
                read_only_paths: vec![PathBuf::from("/tmp/zendia-test-unpacked")],
            }
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sandbox_enforces_in_child_process() {
        let tmp = std::env::temp_dir().join(format!("zendia-sandbox-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        // SAFETY: single-threaded fork in an isolated test child that exits immediately via _exit.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            let outcome = enter_sandbox(&SandboxProfile::ExtensionServer {
                data_dir: tmp.clone(),
                read_only_paths: Vec::new(),
            });
            let code = match outcome {
                Ok(SandboxOutcome::Enforced) => {
                    // Writing inside data_dir must succeed.
                    let ok_write = std::fs::write(tmp.join("ok.txt"), b"hello").is_ok();
                    // Opening an IPv4 TCP socket must be denied by seccomp.
                    let net_denied = std::net::TcpListener::bind("127.0.0.1:0").is_err();
                    // Reading outside data_dir (/etc/passwd) must be denied by Landlock.
                    let fs_denied = std::fs::read("/etc/passwd").is_err();
                    if ok_write && net_denied && fs_denied { 0 } else { 2 }
                }
                Ok(SandboxOutcome::Degraded { .. } | SandboxOutcome::Disabled) => 0,
                Err(_) => 1,
            };
            // SAFETY: immediate child exit without running parent destructors.
            unsafe { libc::_exit(code) };
        }
        let mut status = 0i32;
        // SAFETY: waiting on child pid.
        unsafe { libc::waitpid(pid, &mut status, 0) };
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(libc::WIFEXITED(status), "child did not exit cleanly");
        assert_eq!(libc::WEXITSTATUS(status), 0, "sandbox assertions failed in child");
    }

    /// The helpers folder of the download server's sandbox: written to, and helpers run from it with standard input
    /// from /dev/null and their output piped (as the helper runner does). The sandboxed part runs in a fresh process
    /// (this test binary again), not in a fork of the multi-threaded test process, where spawning programs is unsafe.
    #[cfg(target_os = "linux")]
    #[test]
    fn download_server_sandbox_runs_helpers_from_where_they_may_run() {
        const CHILD: &str = "ZENDIA_SANDBOX_HELPER_CHILD";
        if let Some(base) = std::env::var_os(CHILD) {
            let base = PathBuf::from(base);
            let dl_dir = base.join("downloads");
            let state_dir = base.join("state");
            let helper_dir = base.join("profile").join("download-helpers");
            let tool = helper_dir.join("tool");
            match enter_sandbox(&SandboxProfile::DownloadServer {
                download_dirs: vec![dl_dir.clone()],
                state_dir,
                helper_dir: helper_dir.clone(),
            }) {
                Ok(SandboxOutcome::Enforced) => {}
                // No Landlock here: nothing to check.
                _ => return,
            }
            let run_in = |cwd: &std::path::Path, program: &std::path::Path| {
                std::process::Command::new(program)
                    .current_dir(cwd)
                    .env("TMPDIR", cwd)
                    .stdin(std::process::Stdio::null())
                    .output()
                    .map(|o| o.status.success())
                    .map_err(|e| e.to_string())
            };
            let work = helper_dir.join(".zendia-video-1");
            std::fs::create_dir_all(&work).expect("make a work folder in the helpers folder");
            std::fs::write(work.join("cookies.txt"), b"#").expect("write in the helpers folder");
            assert_eq!(run_in(&work, &tool), Ok(true), "a helper runs from the helpers folder");
            assert_eq!(
                run_in(&dl_dir, &tool),
                Ok(true),
                "with its work folder in a download folder too"
            );
            let copied = helper_dir.join("tool2");
            std::fs::copy(&tool, &copied).expect("install a helper");
            assert_eq!(run_in(&work, &copied), Ok(true), "a newly installed helper runs");
            return;
        }
        let base = PathBuf::from(format!("/dev/shm/zendia-dl-helper-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let helper_dir = base.join("profile").join("download-helpers");
        std::fs::create_dir_all(base.join("downloads")).unwrap();
        std::fs::create_dir_all(&helper_dir).unwrap();
        std::fs::copy("/bin/true", helper_dir.join("tool")).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::download_server_sandbox_runs_helpers_from_where_they_may_run",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, &base)
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&base);
        assert!(
            out.status.success(),
            "the sandboxed check failed:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn download_server_sandbox_allows_network_and_download_dir_only() {
        let base = PathBuf::from(format!("/dev/shm/zendia-dl-sandbox-test-{}", std::process::id()));
        let dl_dir = base.join("downloads");
        let state_dir = base.join("state");
        let helper_dir = base.join("helpers");
        let forbidden_dir = base.join("forbidden");
        let _ = std::fs::create_dir_all(&dl_dir);
        let _ = std::fs::create_dir_all(&state_dir);
        let _ = std::fs::create_dir_all(&helper_dir);
        let _ = std::fs::create_dir_all(&forbidden_dir);

        // SAFETY: single-threaded fork in an isolated test child that exits immediately via _exit.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            let outcome = enter_sandbox(&SandboxProfile::DownloadServer {
                download_dirs: vec![dl_dir.clone()],
                state_dir: state_dir.clone(),
                helper_dir: helper_dir.clone(),
            });
            let code = match outcome {
                Ok(SandboxOutcome::Enforced) => {
                    let ok_dl = std::fs::write(dl_dir.join("file.zdl.part"), b"data").is_ok();
                    let ok_state = std::fs::write(state_dir.join("state.json"), b"{}").is_ok();
                    let ok_net = std::net::TcpListener::bind("127.0.0.1:0").is_ok();
                    let denied_other = std::fs::write(forbidden_dir.join("escape.txt"), b"no").is_err();
                    if ok_dl && ok_state && ok_net && denied_other {
                        0
                    } else {
                        2
                    }
                }
                Ok(SandboxOutcome::Degraded { .. } | SandboxOutcome::Disabled) => 0,
                Err(_) => 1,
            };
            // SAFETY: immediate child exit without running parent destructors.
            unsafe { libc::_exit(code) };
        }
        let mut status = 0i32;
        // SAFETY: waiting on child pid.
        unsafe { libc::waitpid(pid, &mut status, 0) };
        let _ = std::fs::remove_dir_all(&base);
        assert!(libc::WIFEXITED(status), "child did not exit cleanly");
        assert_eq!(
            libc::WEXITSTATUS(status),
            0,
            "download_server sandbox assertions failed"
        );
    }

    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    fn eval_seccomp(prog: &[linux::SockFilter], nr: u32, arch: u32, arg0: u32) -> u32 {
        let mut acc = 0u32;
        let mut pc = 0usize;
        while pc < prog.len() {
            let insn = prog[pc];
            match insn.code {
                0x20 => {
                    acc = match insn.k {
                        0 => nr,
                        4 => arch,
                        16 => arg0,
                        other => panic!("unexpected seccomp_data offset {other}"),
                    };
                    pc += 1;
                }
                0x15 => {
                    let step = if acc == insn.k { insn.jt } else { insn.jf } as usize;
                    pc += 1 + step;
                }
                0x35 => {
                    let step = if acc >= insn.k { insn.jt } else { insn.jf } as usize;
                    pc += 1 + step;
                }
                0x06 => return insn.k,
                other => panic!("unexpected BPF opcode 0x{other:04x}"),
            }
        }
        panic!("BPF filter fell off end without RET");
    }

    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    #[test]
    fn seccomp_filter_rejects_x32_abi_foreign_arch_and_exec() {
        #[cfg(target_arch = "x86_64")]
        const NATIVE_ARCH: u32 = 0xc000_003e;
        #[cfg(target_arch = "aarch64")]
        const NATIVE_ARCH: u32 = 0xc000_00b7;

        const ALLOW: u32 = 0x7fff_0000;
        let eperm = 0x0005_0000 | (libc::EPERM as u32);
        let enosys = 0x0005_0000 | (libc::ENOSYS as u32);
        let eacces = 0x0005_0000 | (libc::EACCES as u32);

        let strict = linux::build_seccomp_filter(true, false);
        // Foreign arch denied
        assert_eq!(eval_seccomp(&strict, libc::SYS_read as u32, 0x4000_0003, 0), eperm);
        // x32 ABI bit (0x4000_0000) denied for read, execve, and socket
        assert_eq!(
            eval_seccomp(&strict, (libc::SYS_read as u32) | 0x4000_0000, NATIVE_ARCH, 0),
            eperm
        );
        assert_eq!(
            eval_seccomp(&strict, (libc::SYS_execve as u32) | 0x4000_0000, NATIVE_ARCH, 0),
            eperm
        );
        assert_eq!(
            eval_seccomp(
                &strict,
                (libc::SYS_socket as u32) | 0x4000_0000,
                NATIVE_ARCH,
                libc::AF_INET as u32
            ),
            eperm
        );
        // 64-bit execve / execveat and high-risk kernel syscalls denied
        assert_eq!(eval_seccomp(&strict, libc::SYS_execve as u32, NATIVE_ARCH, 0), eperm);
        assert_eq!(eval_seccomp(&strict, libc::SYS_execveat as u32, NATIVE_ARCH, 0), eperm);
        assert_eq!(eval_seccomp(&strict, libc::SYS_ptrace as u32, NATIVE_ARCH, 0), eperm);
        assert_eq!(eval_seccomp(&strict, libc::SYS_bpf as u32, NATIVE_ARCH, 0), eperm);
        assert_eq!(
            eval_seccomp(&strict, libc::SYS_userfaultfd as u32, NATIVE_ARCH, 0),
            eperm
        );
        assert_eq!(
            eval_seccomp(&strict, libc::SYS_process_vm_readv as u32, NATIVE_ARCH, 0),
            eperm
        );
        assert_eq!(
            eval_seccomp(&strict, libc::SYS_process_vm_writev as u32, NATIVE_ARCH, 0),
            eperm
        );
        assert_eq!(
            eval_seccomp(&strict, libc::SYS_io_uring_setup as u32, NATIVE_ARCH, 0),
            enosys
        );
        // Only AF_UNIX allowed on socket(2); AF_INET, AF_INET6, AF_NETLINK, AF_PACKET denied
        assert_eq!(
            eval_seccomp(&strict, libc::SYS_socket as u32, NATIVE_ARCH, libc::AF_INET as u32),
            eacces
        );
        assert_eq!(
            eval_seccomp(&strict, libc::SYS_socket as u32, NATIVE_ARCH, libc::AF_INET6 as u32),
            eacces
        );
        assert_eq!(
            eval_seccomp(&strict, libc::SYS_socket as u32, NATIVE_ARCH, libc::AF_NETLINK as u32),
            eacces
        );
        assert_eq!(
            eval_seccomp(&strict, libc::SYS_socket as u32, NATIVE_ARCH, libc::AF_PACKET as u32),
            eacces
        );
        assert_eq!(
            eval_seccomp(&strict, libc::SYS_socket as u32, NATIVE_ARCH, libc::AF_UNIX as u32),
            ALLOW
        );
        assert_eq!(eval_seccomp(&strict, libc::SYS_read as u32, NATIVE_ARCH, 0), ALLOW);

        // Network-enabled non-spawning services (SyncServer, TorrentServer): allow AF_INET/AF_INET6, deny exec & x32
        let net_no_exec = linux::build_seccomp_filter(false, false);
        assert_eq!(
            eval_seccomp(&net_no_exec, (libc::SYS_execve as u32) | 0x4000_0000, NATIVE_ARCH, 0),
            eperm
        );
        assert_eq!(
            eval_seccomp(&net_no_exec, libc::SYS_execve as u32, NATIVE_ARCH, 0),
            eperm
        );
        assert_eq!(
            eval_seccomp(&net_no_exec, libc::SYS_execveat as u32, NATIVE_ARCH, 0),
            eperm
        );
        assert_eq!(
            eval_seccomp(&net_no_exec, libc::SYS_ptrace as u32, NATIVE_ARCH, 0),
            eperm
        );
        assert_eq!(
            eval_seccomp(&net_no_exec, libc::SYS_io_uring_enter as u32, NATIVE_ARCH, 0),
            enosys
        );
        assert_eq!(
            eval_seccomp(&net_no_exec, libc::SYS_socket as u32, NATIVE_ARCH, libc::AF_INET as u32),
            ALLOW
        );
        assert_eq!(
            eval_seccomp(
                &net_no_exec,
                libc::SYS_socket as u32,
                NATIVE_ARCH,
                libc::AF_INET6 as u32
            ),
            ALLOW
        );

        // Helper-spawning network service (DownloadServer): allow execve & sockets, still deny x32/ptrace/io_uring
        let net_with_exec = linux::build_seccomp_filter(false, true);
        assert_eq!(
            eval_seccomp(&net_with_exec, libc::SYS_execve as u32, NATIVE_ARCH, 0),
            ALLOW
        );
        assert_eq!(
            eval_seccomp(&net_with_exec, libc::SYS_execveat as u32, NATIVE_ARCH, 0),
            ALLOW
        );
        assert_eq!(
            eval_seccomp(&net_with_exec, libc::SYS_ptrace as u32, NATIVE_ARCH, 0),
            eperm
        );
        assert_eq!(
            eval_seccomp(&net_with_exec, libc::SYS_io_uring_register as u32, NATIVE_ARCH, 0),
            enosys
        );
        assert_eq!(
            eval_seccomp(&net_with_exec, (libc::SYS_read as u32) | 0x4000_0000, NATIVE_ARCH, 0),
            eperm
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sync_server_sandbox_allows_network_but_denies_exec() {
        let state_dir = std::env::temp_dir().join(format!("zendia-sync-sandbox-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&state_dir);

        // SAFETY: single-threaded fork in an isolated test child that exits immediately via _exit.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            let outcome = enter_sandbox(&SandboxProfile::SyncServer {
                state_dir: state_dir.clone(),
            });
            let code = match outcome {
                Ok(SandboxOutcome::Enforced) => {
                    let ok_net = std::net::TcpListener::bind("127.0.0.1:0").is_ok();
                    let path = c"/bin/true";
                    let argv: [*const libc::c_char; 2] = [path.as_ptr(), std::ptr::null()];
                    let envp: [*const libc::c_char; 1] = [std::ptr::null()];
                    // SAFETY: testing that seccomp blocks execve with EPERM before any image change.
                    let rc = unsafe { libc::execve(path.as_ptr(), argv.as_ptr(), envp.as_ptr()) };
                    let err = std::io::Error::last_os_error().raw_os_error();
                    if ok_net && rc == -1 && err == Some(libc::EPERM) {
                        0
                    } else {
                        2
                    }
                }
                Ok(SandboxOutcome::Degraded { .. } | SandboxOutcome::Disabled) => 0,
                Err(_) => 1,
            };
            // SAFETY: immediate child exit without running parent destructors.
            unsafe { libc::_exit(code) };
        }
        let mut status = 0i32;
        // SAFETY: waiting on child pid.
        unsafe { libc::waitpid(pid, &mut status, 0) };
        let _ = std::fs::remove_dir_all(&state_dir);
        assert!(libc::WIFEXITED(status), "child did not exit cleanly");
        assert_eq!(libc::WEXITSTATUS(status), 0, "sync_server sandbox assertions failed");
    }
}
