/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Crash overlays, on-disk crash report store (compatible with upstream `CrashReportStore`), website issue
//! report drafts (`WebCompatReportReview`), and the GitHub issues that both are reported in.

use crate::model::TabId;
use std::io;
use std::path::{Path, PathBuf};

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

/// Reason a tab's WebContent process crashed (`WebView::ViewImplementation::WebContentCrashReason`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CrashReason {
    #[default]
    ProcessCrash,
    RejectedIpc,
    ExceededMemoryLimit,
}

/// How far the review of a crash report is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ReportReviewStatus {
    #[default]
    Reviewing,
    /// The issue is open in a tab. Whether the user submits it there is not known.
    Sent,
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
    pub platform_features: Option<String>,
    pub platform_features_loading: bool,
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
            platform_features: None,
            platform_features_loading: false,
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

/// The fields of a crash report that say why it crashed. A report shows the first of them that it has.
const CRASH_REASON_LABELS: [&str; 5] = [
    "Verification failed",
    "Assertion failed",
    "Rust panic",
    "Sandbox violation",
    "Exit code",
];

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
    for failure_key in CRASH_REASON_LABELS {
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

/// Where people report crashes and broken websites. Issues are public.
pub const NEW_ISSUE_URL: &str = "https://github.com/Planckify-Labs/zendia-desktop/issues/new";
/// Who isn't signed in to GitHub is sent to its sign-in page first, with the address of the issue encoded once more
/// in the address of that page. It answered one of 5,856 bytes and failed at 7,143 (2026-12-23), so this is what
/// limits an issue.
const MAX_SIGN_IN_URL_BYTES: usize = 5_800;
/// The longest website address that is filled in.
const MAX_ISSUE_WEBSITE_BYTES: usize = 1_000;
/// The longest title that is filled in.
const MAX_ISSUE_TITLE_BYTES: usize = 120;

/// The address of a GitHub issue that is filled in and not submitted yet: the user reads it there and submits it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueDraft {
    pub url: String,
    /// The end of the details or of the description was left out, so that the address is not too long.
    pub shortened: bool,
}

/// The issue for a crash.
pub fn crash_issue(report: &CrashReportSummary, description: &str, website: Option<&str>) -> IssueDraft {
    let reason = report
        .fields
        .iter()
        .find(|field| CRASH_REASON_LABELS.contains(&field.label.as_str()))
        .map(|field| format!("{}: {}", field.label, field.value));
    let title = match reason {
        Some(reason) => format!("Crash in {}: {reason}", report.process_name),
        None => format!("Crash in {}", report.process_name),
    };
    issue_draft(&title, description, website, &report.raw_text)
}

/// The issue for a website that doesn't work. It has nothing of what the page itself holds, because that can be private
/// and issues are public.
pub fn website_issue(draft: &WebCompatReportDraft, description: &str, website: &str) -> IssueDraft {
    let host = url::Url::parse(website)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| "a website".to_string());
    let details = website_details(draft);
    issue_draft(&format!("Problem on {host}"), description, Some(website), &details)
}

fn issue_draft(title: &str, description: &str, website: Option<&str>, details: &str) -> IssueDraft {
    let title = truncate_utf8_bytes(title, MAX_ISSUE_TITLE_BYTES);
    let website = website.map(|url| truncate_utf8_bytes(url, MAX_ISSUE_WEBSITE_BYTES));
    let full_description = description.trim();
    let full_details = details.trim_end();
    // Nothing gets shorter by being encoded, so what is longer than the whole address can go at once.
    let mut description = truncate_utf8_bytes(full_description, MAX_SIGN_IN_URL_BYTES);
    let mut details = truncate_utf8_bytes(full_details, MAX_SIGN_IN_URL_BYTES);
    loop {
        let shortened = description.len() < full_description.len() || details.len() < full_details.len();
        let url = issue_url(title, &issue_body(description, website, details, shortened));
        if sign_in_url(&url).len() <= MAX_SIGN_IN_URL_BYTES || (details.is_empty() && description.is_empty()) {
            return IssueDraft { url, shortened };
        }
        // The user's own words are worth more than the last frames of a stack.
        if details.is_empty() {
            description = truncate_utf8_bytes(description, description.len() / 2);
        } else {
            details = details.rsplit_once('\n').map_or("", |(before, _)| before);
        }
    }
}

fn issue_body(description: &str, website: Option<&str>, details: &str, shortened: bool) -> String {
    let mut body = String::new();
    body.push_str(if description.is_empty() {
        "(What were you doing when this happened?)"
    } else {
        description
    });
    body.push_str("\n\n");
    if let Some(website) = website {
        body.push_str(&format!("Website: {website}\n"));
    }
    body.push_str(&format!(
        "Zendia {} on {} ({})\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    if !details.is_empty() {
        body.push_str(&format!("\n````text\n{details}\n````\n"));
    }
    if shortened {
        body.push_str("\n(Shortened to fit.)\n");
    }
    body
}

fn issue_url(title: &str, body: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("title", title)
        .append_pair("body", body)
        .finish();
    format!("{NEW_ISSUE_URL}?{query}")
}

/// Where GitHub sends someone who opens `issue_url` and isn't signed in.
fn sign_in_url(issue_url: &str) -> String {
    let return_to: String = url::form_urlencoded::byte_serialize(issue_url.as_bytes()).collect();
    format!("https://github.com/login?return_to={return_to}")
}

fn website_details(draft: &WebCompatReportDraft) -> String {
    let mut details = String::new();
    if !draft.user_agent.is_empty() {
        details.push_str(&format!("User-Agent: {}\n", draft.user_agent));
    }
    details.push_str(&format!(
        "Viewport: {}x{} (dpr {:.2}, zoom {:.2})\n",
        draft.viewport_size.0, draft.viewport_size.1, draft.device_pixel_ratio, draft.zoom_level
    ));
    if let Some(features) = draft.platform_features.as_deref()
        && !features.trim().is_empty()
    {
        details.push_str(&format!("\nPlatform features:\n{}\n", features.trim()));
    }
    details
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

    fn filled_in(draft: &IssueDraft) -> (String, String) {
        let url = url::Url::parse(&draft.url).expect("an address");
        assert!(draft.url.starts_with(NEW_ISSUE_URL));
        let value = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
                .expect("filled in")
        };
        (value("title"), value("body"))
    }

    #[test]
    fn a_crash_fills_in_an_issue() {
        let report = sample_crash_report_summary();
        let draft = crash_issue(
            &report,
            "  I pressed reload & it died  ",
            Some("https://example.org/a?b=1"),
        );
        let (title, body) = filled_in(&draft);
        assert_eq!(
            title,
            "Crash in WebContent: Verification failed: m_layout_node != nullptr"
        );
        assert!(body.starts_with("I pressed reload & it died\n"));
        assert!(body.contains("Website: https://example.org/a?b=1\n"));
        assert!(body.contains("#1 a1b2c3d4e5f6"));
        assert!(!draft.shortened && !body.contains("Shortened"));

        // The website is only there when the user gave it.
        let (_, body) = filled_in(&crash_issue(&report, "", None));
        assert!(!body.contains("Website:"));
    }

    #[test]
    fn a_long_issue_is_cut_to_what_github_takes() {
        let mut report = sample_crash_report_summary();
        report.raw_text = "#0 0x1234 Web::Layout::run()\n".repeat(20_000);
        let draft = crash_issue(&report, "Kept words", None);
        assert!(draft.shortened && sign_in_url(&draft.url).len() <= MAX_SIGN_IN_URL_BYTES);
        let (_, body) = filled_in(&draft);
        assert!(body.contains("Kept words") && body.contains("#0 0x1234") && body.contains("Shortened"));

        // Characters that take up fifteen bytes each in the address of the sign-in page.
        let draft = crash_issue(&report, &"日本語".repeat(5_000), Some(&"https://例.jp/".repeat(900)));
        assert!(draft.shortened && sign_in_url(&draft.url).len() <= MAX_SIGN_IN_URL_BYTES);
        filled_in(&draft);
    }

    #[test]
    fn a_website_problem_fills_in_an_issue() {
        let draft = WebCompatReportDraft {
            url: "https://example.org/inbox".to_string(),
            user_agent: "Zendia test".to_string(),
            platform_features: Some("webgl: on".to_string()),
            ..WebCompatReportDraft::default()
        };
        let (title, body) = filled_in(&website_issue(&draft, "Broken menu", "https://example.org/inbox"));
        assert_eq!(title, "Problem on example.org");
        assert!(body.contains("webgl: on") && body.contains("Zendia test"));
    }
}
