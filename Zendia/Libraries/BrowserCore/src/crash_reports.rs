/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Crash overlays, on-disk crash report store (compatible with upstream `CrashReportStore`), report review and
//! submission protocol (SHA-256 proof of work + multipart upload via the Hub's `post_report`), and website issue
//! report drafts (`WebCompatReportReview`).

use crate::model::TabId;
use sha2::{Digest, Sha256};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Default upstream Ladybird reports endpoint (overridable via `LADYBIRD_REPORTS_ENDPOINT`).
pub const DEFAULT_REPORTS_ENDPOINT: &str = "https://reports.app.ladybird.org";
/// Maximum user-entered description length in bytes (matches upstream `CrashReportReviewWidget.cpp`).
pub const MAX_REPORT_DESCRIPTION_BYTES: usize = 16_384;
/// Maximum website URL length included in a crash report (matches upstream `CrashReportStore.cpp`).
pub const MAX_REPORT_URL_BYTES: usize = 4_096;
/// Maximum crash report `.txt` size read from disk (`1 MiB`).
const MAX_REPORT_FILE_BYTES: u64 = 1024 * 1024;
/// Maximum number of pending reports kept in memory.
const MAX_PENDING_REPORTS: usize = 100;
/// Maximum number of declined reports kept under `<dir>/Seen`.
const MAX_SEEN_REPORTS: usize = 20;

const VALID_PROCESS_NAMES: &[&str] = &[
    "Browser",
    "WebContent",
    "RequestServer",
    "ImageDecoder",
    "MediaServer",
    "AudioServer",
    "VideoDecoderServer",
    "Compositor",
];

/// Returns the active report server base URL (`LADYBIRD_REPORTS_ENDPOINT` or upstream default).
pub fn reports_endpoint() -> String {
    std::env::var("LADYBIRD_REPORTS_ENDPOINT")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_REPORTS_ENDPOINT.to_string())
}

/// Reason a tab's WebContent process crashed (`WebView::ViewImplementation::WebContentCrashReason`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CrashReason {
    #[default]
    ProcessCrash,
    RejectedIpc,
    ExceededMemoryLimit,
}

/// Progress stages during crash or web-compat report submission (`ReportReview.cpp:224-239`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReportSubmissionStage {
    Preparing,
    RequestingChallenge,
    SolvingProof,
    Sending,
    Sent,
}

impl ReportSubmissionStage {
    pub fn progress_percent(self) -> u8 {
        match self {
            Self::Preparing => 15,
            Self::RequestingChallenge => 40,
            Self::SolvingProof => 65,
            Self::Sending => 85,
            Self::Sent => 100,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Preparing => "Preparing report…",
            Self::RequestingChallenge => "Connecting to report server…",
            Self::SolvingProof => "Preparing submission…",
            Self::Sending => "Sending report…",
            Self::Sent => "Report sent",
        }
    }
}

/// Review and submission status for a crash report or website issue report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ReportReviewStatus {
    #[default]
    Reviewing,
    Sending {
        stage: ReportSubmissionStage,
        request_id: Option<u64>,
    },
    Sent {
        receipt: String,
    },
    NotSent,
    Failed {
        message: String,
    },
}

/// One parsed `Key: Value` detail row extracted from a crash report file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrashReportField {
    pub label: String,
    pub value: String,
}

/// Metadata and full text of one saved crash report on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrashReportSummary {
    pub name: String,
    pub process_name: String,
    pub crashed_at: String,
    pub website: Option<String>,
    pub fields: Vec<CrashReportField>,
    pub raw_text: String,
    pub path: Option<PathBuf>,
}

/// Per-tab crash overlay state driven by `view_crash_overlay_state_change`, `view_crash_report_saved`, and `ViewState`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabCrashOverlay {
    pub active: bool,
    pub failed_url: String,
    pub is_for_memory_limit: bool,
    pub crash_report_name: Option<String>,
    pub crash_report_website: Option<String>,
    pub report: Option<CrashReportSummary>,
    pub status: ReportReviewStatus,
}

/// Draft state for "Report Website Issue…" (`WebCompatReportReview`).
#[derive(Clone, Debug, PartialEq)]
pub struct WebCompatReportDraft {
    pub tab_id: TabId,
    pub url: String,
    pub user_agent: String,
    pub viewport_size: (i32, i32),
    pub device_pixel_ratio: f64,
    pub zoom_level: f64,
    pub page_dumps: Option<String>,
    pub page_dumps_loading: bool,
    pub platform_features: Option<String>,
    pub platform_features_loading: bool,
    pub status: ReportReviewStatus,
}

impl Default for WebCompatReportDraft {
    fn default() -> Self {
        Self {
            tab_id: TabId(0),
            url: String::new(),
            user_agent: String::new(),
            viewport_size: (0, 0),
            device_pixel_ratio: 1.0,
            zoom_level: 1.0,
            page_dumps: None,
            page_dumps_loading: false,
            platform_features: None,
            platform_features_loading: false,
            status: ReportReviewStatus::Reviewing,
        }
    }
}

/// Validates and normalizes an optional website URL for inclusion in a crash report (`http`/`https` only,
/// stripped of credentials and fragment, at most 4096 bytes).
pub fn validate_report_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_REPORT_URL_BYTES {
        return None;
    }
    let mut parsed = url::Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.set_fragment(None);
    let sanitized = parsed.to_string();
    (sanitized.len() <= MAX_REPORT_URL_BYTES).then_some(sanitized)
}

/// Validates a crash report filename against upstream's `YYYY-MM-DDTHH-MM-SSZ-<ProcessName>-<6_alnum>.txt` rule
/// and guards against any path traversal.
pub fn parse_crash_report_filename(name: &str) -> Option<(String, String)> {
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return None;
    }
    let stem = name.strip_suffix(".txt")?;
    // Minimum: "2026-12-07T04-55-00Z-X-abcdef"
    if stem.len() < 28 {
        return None;
    }
    let (timestamp, rest) = stem.split_at(20);
    if !timestamp.ends_with('Z') || !rest.starts_with('-') {
        return None;
    }
    let rest = &rest[1..];
    let (process_name, suffix) = rest.rsplit_once('-')?;
    if suffix.len() != 6 || !suffix.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    if !VALID_PROCESS_NAMES.contains(&process_name) {
        return None;
    }
    Some((timestamp.to_string(), process_name.to_string()))
}

/// Parses structured summary fields from raw crash report text in upstream `CrashReportReviewWidget.cpp` order.
pub fn parse_crash_report_fields(raw_text: &str) -> (String, String, Vec<CrashReportField>) {
    let mut header_map: Vec<(&str, &str)> = Vec::new();
    for line in raw_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            header_map.push((k.trim(), v.trim()));
        }
    }
    let get = |key: &str| -> Option<String> {
        header_map
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| (*v).to_string())
            .filter(|v| !v.is_empty())
    };

    let process_name = get("Process").unwrap_or_else(|| "WebContent".to_string());
    let crashed_at = get("Crashed at").unwrap_or_default();

    let mut fields = Vec::new();
    if !crashed_at.is_empty() {
        fields.push(CrashReportField {
            label: "Crash date".to_string(),
            value: crashed_at.clone(),
        });
    }
    for failure_key in [
        "Verification failed",
        "Assertion failed",
        "Rust panic",
        "Sandbox violation",
        "Exit code",
    ] {
        if let Some(val) = get(failure_key) {
            fields.push(CrashReportField {
                label: failure_key.to_string(),
                value: val,
            });
            break;
        }
    }
    for (src_key, label) in [
        ("Termination signal", "Termination signal"),
        ("Version", "Ladybird version"),
        ("Platform", "Platform"),
        ("Process", "Process"),
        ("Architecture", "Architecture"),
        ("Git commit", "Git commit"),
        ("Sandbox", "Sandbox"),
    ] {
        if let Some(val) = get(src_key) {
            fields.push(CrashReportField {
                label: label.to_string(),
                value: val,
            });
        }
    }
    (process_name, crashed_at, fields)
}

/// Reads a single crash report and its optional `.website` sidecar from `dir`.
pub fn read_crash_report(dir: &Path, name: &str) -> Option<CrashReportSummary> {
    let (file_ts, file_proc) = parse_crash_report_filename(name)?;
    let path = dir.join(name);
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_REPORT_FILE_BYTES {
        return None;
    }
    let raw_text = std::fs::read_to_string(&path).ok()?;
    let (parsed_proc, parsed_ts, fields) = parse_crash_report_fields(&raw_text);
    let website_path = dir.join(format!("{name}.website"));
    let website = std::fs::read_to_string(&website_path)
        .ok()
        .and_then(|s| validate_report_url(&s));
    Some(CrashReportSummary {
        name: name.to_string(),
        process_name: if parsed_proc.is_empty() { file_proc } else { parsed_proc },
        crashed_at: if parsed_ts.is_empty() { file_ts } else { parsed_ts },
        website,
        fields,
        raw_text,
        path: Some(path),
    })
}

/// Lists all pending crash reports in `dir`, newest first.
pub fn list_pending_crash_reports(dir: &Path) -> Vec<CrashReportSummary> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| parse_crash_report_filename(name).is_some())
        .collect();
    // Lexicographical descending on ISO-8601 UTC prefix puts newest crashes first.
    names.sort_by(|a, b| b.cmp(a));
    names.truncate(MAX_PENDING_REPORTS);
    names
        .into_iter()
        .filter_map(|name| read_crash_report(dir, &name))
        .collect()
}

/// Moves a declined crash report into `<dir>/Seen/<name>` and removes its `.website` sidecar,
/// matching upstream `CrashReportStore::mark_seen`.
pub fn mark_crash_report_seen(dir: &Path, name: &str) -> io::Result<()> {
    if parse_crash_report_filename(name).is_none() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid crash report name"));
    }
    let seen_dir = dir.join("Seen");
    std::fs::create_dir_all(&seen_dir)?;
    let src = dir.join(name);
    let dst = seen_dir.join(name);
    if src.exists() {
        std::fs::rename(&src, &dst)?;
    }
    let _ = std::fs::remove_file(dir.join(format!("{name}.website")));

    // Keep at most MAX_SEEN_REPORTS in Seen/.
    if let Ok(entries) = std::fs::read_dir(&seen_dir) {
        let mut seen: Vec<String> = entries
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| parse_crash_report_filename(n).is_some())
            .collect();
        seen.sort_by(|a, b| b.cmp(a));
        for stale in seen.into_iter().skip(MAX_SEEN_REPORTS) {
            let _ = std::fs::remove_file(seen_dir.join(stale));
        }
    }
    Ok(())
}

/// Deletes a submitted crash report and its `.website` sidecar from `dir`.
pub fn delete_crash_report(dir: &Path, name: &str) -> io::Result<()> {
    if parse_crash_report_filename(name).is_none() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid crash report name"));
    }
    let path = dir.join(name);
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    let _ = std::fs::remove_file(dir.join(format!("{name}.website")));
    Ok(())
}

/// Computes lowercase hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Solves Ladybird's `sha256-seed-nonce-le-v1` proof-of-work challenge (`Libraries/LibWebView/ReportSubmission.cpp`).
pub fn solve_proof_of_work(token: &str, expected_work: u64, cancel: &AtomicBool) -> Option<u64> {
    if expected_work == 0 {
        return Some(0);
    }
    let threshold = u64::MAX / expected_work;
    let seed = Sha256::digest(token.as_bytes());
    let mut buf = [0u8; 40];
    buf[..32].copy_from_slice(&seed);
    let mut nonce: u64 = 0;
    loop {
        if nonce & 0x3FFF == 0 && cancel.load(Ordering::Relaxed) {
            return None;
        }
        buf[32..40].copy_from_slice(&nonce.to_le_bytes());
        let hash = Sha256::digest(buf);
        let value = u64::from_be_bytes([hash[0], hash[1], hash[2], hash[3], hash[4], hash[5], hash[6], hash[7]]);
        if value <= threshold {
            return Some(nonce);
        }
        nonce = nonce.checked_add(1)?;
    }
}

/// Prepared multipart report payload ready for the challenge + upload steps of `post_report`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedReportSubmission {
    pub manifest_digest: String,
    pub content_type: String,
    pub multipart_body: Vec<u8>,
}

/// Formats `webcompat-diagnostics.txt` matching upstream `Libraries/LibWebView/WebCompatReport.cpp`.
pub fn format_webcompat_diagnostics(
    draft: &WebCompatReportDraft,
    description: &str,
    include_page_dumps: bool,
    include_platform_features: bool,
) -> String {
    let mut out = String::new();
    out.push_str("Ladybird web compatibility report, format 1\n");
    out.push_str(&format!("URL: {}\n", draft.url));
    if !draft.user_agent.is_empty() {
        out.push_str(&format!("User-Agent: {}\n", draft.user_agent));
    }
    out.push_str(&format!(
        "Viewport: {}x{} (dpr {:.2}, zoom {:.2})\n",
        draft.viewport_size.0, draft.viewport_size.1, draft.device_pixel_ratio, draft.zoom_level
    ));
    if !description.trim().is_empty() {
        out.push_str("\nDescription:\n");
        out.push_str(description.trim());
        out.push('\n');
    }
    if include_platform_features
        && let Some(features) = draft.platform_features.as_deref()
        && !features.trim().is_empty()
    {
        out.push_str("\nPlatform features:\n");
        out.push_str(features.trim());
        out.push('\n');
    }
    if include_page_dumps
        && let Some(dumps) = draft.page_dumps.as_deref()
        && !dumps.trim().is_empty()
    {
        out.push_str("\nPage dumps:\n");
        let capped = truncate_utf8_bytes(dumps, 8 * 1024 * 1024);
        out.push_str(capped);
        out.push('\n');
    }
    out
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Builds the manifest JSON, SHA-256 manifest digest, and `multipart/form-data` body for either a crash report
/// (`kind = "crash"`) or a website issue report (`kind = "web_compat"`).
pub fn prepare_report_submission(
    submission_id: &str,
    kind: &str,
    description: &str,
    website_url: Option<&str>,
    diagnostics_filename: &str,
    diagnostics_text: &str,
) -> PreparedReportSubmission {
    let desc_trimmed = truncate_utf8_bytes(description.trim(), MAX_REPORT_DESCRIPTION_BYTES);
    let diag_bytes = diagnostics_text.as_bytes();
    let diag_sha = sha256_hex(diag_bytes);

    let mut fields = serde_json::Map::new();
    if !desc_trimmed.is_empty() {
        fields.insert(
            "description".to_string(),
            serde_json::Value::String(desc_trimmed.to_string()),
        );
    }
    if let Some(url) = website_url.and_then(validate_report_url) {
        fields.insert("url".to_string(), serde_json::Value::String(url));
    }

    let manifest = serde_json::json!({
        "protocol": 1,
        "submission_id": submission_id,
        "kind": kind,
        "fields": fields,
        "attachments": [
            {
                "name": "diagnostics",
                "filename": diagnostics_filename,
                "content_type": "text/plain; charset=utf-8",
                "size": diag_bytes.len(),
                "sha256": diag_sha,
            }
        ]
    });
    let manifest_json = serde_json::to_string(&manifest).unwrap_or_else(|_| "{}".to_string());
    let manifest_digest = sha256_hex(manifest_json.as_bytes());

    let boundary = format!("ladybird-{submission_id}");
    let mut body = Vec::with_capacity(manifest_json.len() + diag_bytes.len() + 256);
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Disposition: form-data; name=\"manifest\"; filename=\"manifest.json\"\r\n");
    body.extend_from_slice(b"Content-Type: application/json\r\n\r\n");
    body.extend_from_slice(manifest_json.as_bytes());
    body.extend_from_slice(b"\r\n");

    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"diagnostics\"; filename=\"{diagnostics_filename}\"\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(b"Content-Type: text/plain; charset=utf-8\r\n\r\n");
    body.extend_from_slice(diag_bytes);
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

    PreparedReportSubmission {
        manifest_digest,
        content_type: format!("multipart/form-data; boundary={boundary}"),
        multipart_body: body,
    }
}

/// Sample crash report summary used ONLY by gallery fixtures.
pub fn sample_crash_report_summary() -> CrashReportSummary {
    let raw = "\
Ladybird crash report, format 1
Process: WebContent
Crashed at: 2026-12-07T04:55:12Z
Version: 0.1.0
Platform: Linux
Architecture: x86_64
Git commit: 61d6b3b9d11
Termination signal: SIGSEGV
Verification failed: m_layout_node != nullptr
Sandbox: on

Native stack (binary build ID, object address):
#0 a1b2c3d4e5f6 0x000055a8c1234560 Web::Layout::BlockFormattingContext::run()
#1 a1b2c3d4e5f6 0x000055a8c1239870 Web::DOM::Document::update_layout()

Stacks may be partial.
";
    let (process_name, crashed_at, fields) = parse_crash_report_fields(raw);
    CrashReportSummary {
        name: "2026-12-07T04-55-12Z-WebContent-abc123.txt".to_string(),
        process_name,
        crashed_at,
        website: Some("https://example.org/broken-layout".to_string()),
        fields,
        raw_text: raw.to_string(),
        path: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_filename_and_report_headers() {
        assert_eq!(
            parse_crash_report_filename("2026-12-07T04-55-12Z-WebContent-aB12c3.txt"),
            Some(("2026-12-07T04-55-12Z".to_string(), "WebContent".to_string()))
        );
        assert_eq!(parse_crash_report_filename("../escape.txt"), None);
        assert_eq!(
            parse_crash_report_filename("2026-12-07T04-55-12Z-Unknown-aB12c3.txt"),
            None
        );

        let sample = sample_crash_report_summary();
        assert_eq!(sample.process_name, "WebContent");
        assert!(sample.fields.iter().any(|f| f.label == "Verification failed"));
        assert!(
            sample
                .fields
                .iter()
                .any(|f| f.label == "Termination signal" && f.value == "SIGSEGV")
        );
    }

    #[test]
    fn validates_and_sanitizes_report_urls() {
        assert_eq!(
            validate_report_url("https://user:pass@example.org/path?a=1#frag"),
            Some("https://example.org/path?a=1".to_string())
        );
        assert_eq!(validate_report_url("file:///etc/passwd"), None);
        assert_eq!(validate_report_url("javascript:alert(1)"), None);
    }

    #[test]
    fn disk_store_lists_marks_seen_and_deletes() {
        let dir = std::env::temp_dir().join(format!("zendia-crash-store-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let name = "2026-12-07T04-55-12Z-WebContent-xyz789.txt";
        let sample = sample_crash_report_summary();
        std::fs::write(dir.join(name), &sample.raw_text).unwrap();
        std::fs::write(dir.join(format!("{name}.website")), "https://example.org/page#top").unwrap();

        let listed = list_pending_crash_reports(&dir);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].website.as_deref(), Some("https://example.org/page"));

        mark_crash_report_seen(&dir, name).unwrap();
        assert!(list_pending_crash_reports(&dir).is_empty());
        assert!(dir.join("Seen").join(name).is_file());
        assert!(!dir.join(format!("{name}.website")).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn solves_pow_and_builds_multipart_submission() {
        let cancel = AtomicBool::new(false);
        let nonce = solve_proof_of_work("test-token", 16, &cancel).expect("PoW solves");
        // Verify solution independently.
        let seed = Sha256::digest(b"test-token");
        let mut buf = [0u8; 40];
        buf[..32].copy_from_slice(&seed);
        buf[32..40].copy_from_slice(&nonce.to_le_bytes());
        let hash = Sha256::digest(buf);
        let val = u64::from_be_bytes([hash[0], hash[1], hash[2], hash[3], hash[4], hash[5], hash[6], hash[7]]);
        assert!(val <= u64::MAX / 16);

        let prepared = prepare_report_submission(
            "00000000-0000-4000-8000-000000000001",
            "crash",
            "Clicked reload",
            Some("https://example.org/test#sec"),
            "crash-diagnostics.txt",
            "Ladybird crash report, format 1\n",
        );
        assert_eq!(prepared.manifest_digest.len(), 64);
        assert!(prepared.content_type.contains("boundary=ladybird-"));
        let body_str = String::from_utf8_lossy(&prepared.multipart_body);
        assert!(body_str.contains("crash-diagnostics.txt"));
        assert!(body_str.contains("https://example.org/test"));
        assert!(!body_str.contains("#sec"));
    }
}
