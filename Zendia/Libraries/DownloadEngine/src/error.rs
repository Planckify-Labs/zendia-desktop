// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Structured errors produced by `zendia-download-engine`.

use std::fmt;
use zendia_download_protocol::DownloadErrorKind;

/// Detailed engine failure with an actionable [`DownloadErrorKind`] and retryability hint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineError {
    pub kind: DownloadErrorKind,
    pub message: String,
    pub retryable: bool,
    pub retry_after_secs: Option<u64>,
}

impl EngineError {
    pub fn new(kind: DownloadErrorKind, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            kind,
            message: message.into(),
            retryable,
            retry_after_secs: None,
        }
    }

    pub fn with_retry_after(mut self, secs: Option<u64>) -> Self {
        self.retry_after_secs = secs;
        self
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self::new(DownloadErrorKind::Network, message, true)
    }

    pub fn dns(message: impl Into<String>) -> Self {
        Self::new(DownloadErrorKind::Dns, message, true)
    }

    pub fn tls(message: impl Into<String>) -> Self {
        Self::new(DownloadErrorKind::Tls, message, false)
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new(DownloadErrorKind::Timeout, message, true)
    }

    pub fn protocol(message: impl Into<String>) -> Self {
        Self::new(DownloadErrorKind::Protocol, message, false)
    }

    pub fn range_rejected(message: impl Into<String>) -> Self {
        Self::new(DownloadErrorKind::RangeRejected, message, false)
    }

    pub fn file_changed(message: impl Into<String>) -> Self {
        Self::new(DownloadErrorKind::FileChanged, message, false)
    }

    pub fn damaged(message: impl Into<String>) -> Self {
        Self::new(DownloadErrorKind::Damaged, message, false)
    }

    pub fn cancelled() -> Self {
        Self::new(DownloadErrorKind::Cancelled, "Download cancelled", false)
    }

    /// Returns whether this failure represents a host rejecting or resetting an extra connection.
    pub fn is_extra_connection_refusal(&self) -> bool {
        matches!(
            self.kind,
            DownloadErrorKind::Refused
                | DownloadErrorKind::ConnectionRefused
                | DownloadErrorKind::ServerError
                | DownloadErrorKind::Network
                | DownloadErrorKind::HttpStatus { code: 429 | 503 }
        )
    }

    pub fn io(context: &str, err: &std::io::Error) -> Self {
        use std::io::ErrorKind;
        #[cfg(unix)]
        if err.raw_os_error() == Some(libc::ENOSPC) {
            return Self::new(DownloadErrorKind::DiskFull, format!("{context}: {err}"), false);
        }
        #[cfg(unix)]
        if err.raw_os_error() == Some(libc::EFBIG) {
            return Self::new(DownloadErrorKind::FileTooLargeForFs, format!("{context}: {err}"), false);
        }
        #[cfg(windows)]
        if matches!(err.raw_os_error(), Some(39 | 112)) {
            // ERROR_HANDLE_DISK_FULL (39) / ERROR_DISK_FULL (112)
            return Self::new(DownloadErrorKind::DiskFull, format!("{context}: {err}"), false);
        }
        let (kind, retryable) = match err.kind() {
            ErrorKind::PermissionDenied => (DownloadErrorKind::PermissionDenied, false),
            ErrorKind::StorageFull => (DownloadErrorKind::DiskFull, false),
            ErrorKind::ConnectionRefused => (DownloadErrorKind::ConnectionRefused, true),
            ErrorKind::TimedOut => (DownloadErrorKind::Timeout, true),
            ErrorKind::UnexpectedEof
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe => (DownloadErrorKind::Network, true),
            _ => (DownloadErrorKind::Other, false),
        };
        Self::new(kind, format!("{context}: {err}"), retryable)
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for EngineError {}
