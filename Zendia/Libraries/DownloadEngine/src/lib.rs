// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! `zendia-download-engine`: HTTP(S) download engine for Zendia's `DownloadServer`.
//!
//! Provides the transport [`connect::Connector`] trait and `rustls` connector, persistent HTTP/1.1 framing, pure
//! dynamic segment [`planner::SegmentPlanner`], multi-connection worker pools with sparse `.zdl.part` positional writes
//! and 64-byte overlap checks, stall and slow-worker replacement, learned per-host connection caps, hierarchical
//! token-bucket bandwidth limiting, RFC 6265 per-download cookie jars, `<meta http-equiv="refresh">` waiting-page
//! handling, disk space preflight, and MD5/SHA-1/SHA-256/SHA-512/CRC32 verification.

pub mod auth;
pub mod clicknload;
pub mod connect;
pub mod dns;
pub mod error;
pub mod fault;
pub mod folders;
pub mod ftp;
pub mod hosts;
pub mod http1;
pub mod limiter;
pub mod naming;
pub mod net;
pub mod planner;
pub mod preflight;
pub mod proxy;
pub mod remote_zip;
pub mod resume;
pub mod sites;
pub mod streams;
pub mod tls;
pub mod transfer;
pub mod unlock;
pub mod verify;
pub mod workers;

pub use connect::{
    AsyncStream, ConnectedStream, Connector, ForwardHttpProxy, SmartConnector, TlsMode, TokioRustlsConnector,
};
pub use error::EngineError;
pub use fault::{CookieJar, StoredCookie, parse_http_date_unix, parse_meta_refresh};
pub use ftp::FtpOptions;
pub use hosts::{DEFAULT_HOST_LIMIT_TTL_SECS, HostLimits, LearnedHostEntry};
pub use limiter::{RateLimiter, acquire_hierarchical};
pub use planner::{
    DEFAULT_MIN_SPLIT_SIZE, DEFAULT_OVERLAP_BYTES, SPLIT_ALIGNMENT, SegmentEntry, SegmentPlanner, WorkAssignment,
};
pub use preflight::{
    DiskSpaceInfo, DiskSpaceProvider, FAT32_MAX_FILE_BYTES, MSDOS_SUPER_MAGIC, MockDiskSpaceProvider,
    OsDiskSpaceProvider, check_disk_preflight,
};
pub use resume::{RESUME_STATE_VERSION, ResumeState, part_file_path, resume_file_path};
pub use transfer::{EngineOptions, TransferControl, TransferOutcome, probe_download, run_download};
pub use verify::{StreamingHasher, compute_bytes_checksum, compute_file_checksum, verify_completed_file};
pub use workers::SparsePartFile;

/// Installs `rustls`'s `ring` crypto provider as the process default before any TLS or DNS-over-HTTPS call runs.
pub fn install_default_rustls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}
