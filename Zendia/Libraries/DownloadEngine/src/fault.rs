// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Error classification, HTTP-date and `Retry-After` parsing, exponential backoff, per-download RFC 6265 cookie jar,
//! `<meta http-equiv="refresh">` waiting-page extraction, and unexpected HTML error/login page detection.

use crate::error::EngineError;
use crate::naming::split_stem_and_ext;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use url::Url;
use zendia_download_protocol::DownloadErrorKind;

/// Maximum `<meta http-equiv="refresh">` countdown delay (`15 seconds`) automatically followed as a waiting page.
pub const MAX_META_REFRESH_SECS: u64 = 15;

/// Parses an HTTP-date string (IMF-fixdate, RFC 850, or ANSI C `asctime()`) into a Unix timestamp in seconds.
pub fn parse_http_date_unix(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }

    // 1. IMF-fixdate: `Sun, 06 Nov 1994 08:49:37 GMT`
    // 2. RFC 850:     `Sunday, 06-Nov-94 08:49:37 GMT`
    if let Some((_, after_comma)) = s.split_once(',') {
        let parts: Vec<&str> = after_comma.split_whitespace().collect();
        if parts.len() >= 3 {
            if parts[0].contains('-') && parts.len() >= 2 {
                // RFC 850: `06-Nov-94` `08:49:37`
                let mut dparts = parts[0].split('-');
                let day: u32 = dparts.next()?.parse().ok()?;
                let month = parse_month(dparts.next()?)?;
                let yr2: i64 = dparts.next()?.parse().ok()?;
                let year = if yr2 >= 70 { 1900 + yr2 } else { 2000 + yr2 };
                let (hour, min, sec) = parse_hms(parts[1])?;
                return unix_from_ymdhms(year, month, day, hour, min, sec);
            } else if parts.len() >= 4 {
                // IMF-fixdate: `06` `Nov` `1994` `08:49:37`
                let day: u32 = parts[0].parse().ok()?;
                let month = parse_month(parts[1])?;
                let year: i64 = parts[2].parse().ok()?;
                let (hour, min, sec) = parse_hms(parts[3])?;
                return unix_from_ymdhms(year, month, day, hour, min, sec);
            }
        }
    }

    // 3. ANSI C asctime(): `Sun Nov  6 08:49:37 1994`
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() == 5 {
        let month = parse_month(parts[1])?;
        let day: u32 = parts[2].parse().ok()?;
        let (hour, min, sec) = parse_hms(parts[3])?;
        let year: i64 = parts[4].parse().ok()?;
        return unix_from_ymdhms(year, month, day, hour, min, sec);
    }

    None
}

fn parse_month(m: &str) -> Option<u32> {
    match m.to_ascii_lowercase().as_str() {
        "jan" => Some(1),
        "feb" => Some(2),
        "mar" => Some(3),
        "apr" => Some(4),
        "may" => Some(5),
        "jun" => Some(6),
        "jul" => Some(7),
        "aug" => Some(8),
        "sep" => Some(9),
        "oct" => Some(10),
        "nov" => Some(11),
        "dec" => Some(12),
        _ => None,
    }
}

fn parse_hms(raw: &str) -> Option<(u32, u32, u32)> {
    let mut it = raw.split(':');
    let h: u32 = it.next()?.parse().ok()?;
    let m: u32 = it.next()?.parse().ok()?;
    let s: u32 = it.next()?.parse().ok()?;
    if h > 23 || m > 59 || s > 60 {
        return None;
    }
    Some((h, m, s.min(59)))
}

fn unix_from_ymdhms(year: i64, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> Option<u64> {
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Howard Hinnant's `days_from_civil` algorithm.
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + (day as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + (doe as i64) - 719_468;
    if days < 0 {
        return None;
    }
    let total_secs = (days as u64)
        .checked_mul(86_400)?
        .checked_add(u64::from(hour) * 3600 + u64::from(min) * 60 + u64::from(sec))?;
    Some(total_secs)
}

/// Parses an HTTP `Retry-After` header value (delta-seconds or HTTP-date relative to `now_unix`).
pub fn parse_retry_after_at(raw: &str, now_unix: u64) -> Option<u64> {
    let trimmed = raw.trim();
    if let Ok(secs) = trimmed.parse::<u64>() {
        return Some(secs);
    }
    let target_unix = parse_http_date_unix(trimmed)?;
    Some(target_unix.saturating_sub(now_unix))
}

/// Computes exponential backoff duration for `attempt` (`>= 1`), honoring `Retry-After` when supplied.
pub fn compute_retry_backoff(
    attempt: u32,
    retry_after_secs: Option<u64>,
    base_backoff: Duration,
    max_backoff: Duration,
) -> Duration {
    if let Some(ra) = retry_after_secs {
        return Duration::from_secs(ra).min(max_backoff.max(Duration::from_secs(60)));
    }
    let shift = attempt.saturating_sub(1).min(6);
    let mult = 1u32 << shift;
    base_backoff.saturating_mul(mult).min(max_backoff)
}

/// Whether a refusal (403, 429 or 503) comes from a bot check that a real browser could pass: a challenge marker set by
/// one of the common protection services, or an HTML answer from one of them. The engine cannot run the challenge's
/// script, so the core hands such a download to Ladybird instead of retrying it here.
pub fn is_bot_check_refusal(status: u16, headers: &[(String, String)]) -> bool {
    if !matches!(status, 403 | 429 | 503) {
        return false;
    }
    let header = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.to_ascii_lowercase())
    };
    if header("cf-mitigated").is_some_and(|v| v.contains("challenge"))
        || header("x-amzn-waf-action").is_some_and(|v| v.contains("challenge") || v.contains("captcha"))
        || header("x-datadome").is_some()
        || header("x-sucuri-id").is_some()
    {
        return true;
    }
    let html = header("content-type").is_some_and(|v| v.contains("text/html"));
    let protected_by = header("server").is_some_and(|v| {
        ["cloudflare", "ddos-guard", "sucuri", "akamaighost", "imunify360"]
            .iter()
            .any(|name| v.contains(name))
    });
    html && protected_by && status != 429
}

/// Classifies an error answer, recognising bot checks before the plain status mapping.
pub fn classify_response(status: u16, headers: &[(String, String)], retry_after_secs: Option<u64>) -> EngineError {
    if is_bot_check_refusal(status, headers) {
        return EngineError::new(
            DownloadErrorKind::BotCheck,
            format!("The site's bot check refused the download engine (HTTP {status})"),
            false,
        );
    }
    // GitHub and others say "rate limited" with a 403 and no requests left; the wait is until the reset time.
    let header = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim())
    };
    if status == 403 && header("x-ratelimit-remaining") == Some("0") {
        let wait = header("x-ratelimit-reset")
            .and_then(|v| v.parse::<u64>().ok())
            .map(|reset| reset.saturating_sub(crate::http1::now_unix_secs()).max(1))
            .or(retry_after_secs);
        return classify_http_status(429, wait);
    }
    classify_http_status(status, retry_after_secs)
}

/// Maps an HTTP status code to an actionable [`EngineError`].
pub fn classify_http_status(status: u16, retry_after_secs: Option<u64>) -> EngineError {
    let (kind, msg, retryable) = match status {
        401 => (
            DownloadErrorKind::AuthRequired,
            "The server wants a sign-in for this file (HTTP 401). Add a site login for it.".to_string(),
            false,
        ),
        403 => (
            DownloadErrorKind::Forbidden,
            format!("Server denied access (HTTP {status})"),
            false,
        ),
        404 => (
            DownloadErrorKind::NotFound,
            "File not found on server (HTTP 404)".to_string(),
            false,
        ),
        410 => (
            DownloadErrorKind::ExpiredLink,
            "Download link has expired (HTTP 410)".to_string(),
            false,
        ),
        416 => (
            DownloadErrorKind::RangeRejected,
            "Server rejected requested byte range (HTTP 416)".to_string(),
            false,
        ),
        429 => (
            DownloadErrorKind::Refused,
            "Too many requests to server (HTTP 429)".to_string(),
            true,
        ),
        408 => (
            DownloadErrorKind::Timeout,
            "Server request timed out (HTTP 408)".to_string(),
            true,
        ),
        500 | 502 | 503 | 504 => (
            DownloadErrorKind::ServerError,
            format!("Server temporarily unavailable (HTTP {status})"),
            true,
        ),
        _ if status >= 500 => (
            DownloadErrorKind::ServerError,
            format!("Server error (HTTP {status})"),
            false,
        ),
        _ => (
            DownloadErrorKind::HttpStatus { code: status },
            format!("HTTP {status}"),
            false,
        ),
    };
    EngineError::new(kind, msg, retryable).with_retry_after(retry_after_secs)
}

/// Returns whether sensitive headers (`Cookie`, `Authorization`) from `from_url` may be forwarded directly to `to_url`.
///
/// Follows browser/download-manager origin scoping, with an explicit exception for `*.archive.org` storage nodes.
pub fn may_forward_origin_credentials(from_url: &Url, to_url: &Url) -> bool {
    if from_url.scheme() == "https" && to_url.scheme() != "https" {
        return false;
    }
    let Some(h1) = from_url.host_str() else {
        return false;
    };
    let Some(h2) = to_url.host_str() else {
        return false;
    };
    if h1.eq_ignore_ascii_case(h2) {
        return true;
    }
    is_archive_org_host(h1) && is_archive_org_host(h2)
}

fn is_archive_org_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "archive.org" || lower.ends_with(".archive.org")
}

/// Serializable cookie stored inside a download's RFC 6265 cookie jar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub host_only: bool,
    pub path: String,
    pub secure: bool,
    #[serde(default)]
    pub expires_at_unix: Option<u64>,
}

/// Per-download RFC 6265 cookie jar seeded from the browser's `Cookie` header and updated across `Set-Cookie` redirects.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CookieJar {
    cookies: Vec<StoredCookie>,
}

impl CookieJar {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_stored(cookies: Vec<StoredCookie>) -> Self {
        Self { cookies }
    }

    pub fn cookies(&self) -> &[StoredCookie] {
        &self.cookies
    }

    /// Seeds initial `k=v; k2=v2` cookies for `initial_url`.
    pub fn seed_cookie_header(&mut self, initial_url: &Url, cookie_header: &str) {
        let Some(host) = initial_url.host_str() else {
            return;
        };
        let domain = host.to_ascii_lowercase();
        let host_only = !is_archive_org_host(&domain);
        let cookie_domain = if is_archive_org_host(&domain) {
            "archive.org".to_string()
        } else {
            domain
        };

        for pair in cookie_header.split(';') {
            let trimmed = pair.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some((k, v)) = trimmed.split_once('=') else {
                continue;
            };
            let name = k.trim();
            if name.is_empty() {
                continue;
            }
            self.upsert(StoredCookie {
                name: name.to_string(),
                value: v.trim().to_string(),
                domain: cookie_domain.clone(),
                host_only,
                path: "/".to_string(),
                secure: false,
                expires_at_unix: None,
            });
        }
    }

    /// Applies every `Set-Cookie` header received from `response_url` at `now_unix`.
    pub fn ingest_response_headers(&mut self, response_url: &Url, headers: &[(String, String)], now_unix: u64) {
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("set-cookie") {
                self.ingest_set_cookie(response_url, v, now_unix);
            }
        }
    }

    pub fn ingest_set_cookie(&mut self, response_url: &Url, raw: &str, now_unix: u64) {
        let Some(req_host) = response_url.host_str().map(str::to_ascii_lowercase) else {
            return;
        };
        let mut segments = raw.split(';');
        let Some(name_val) = segments.next() else {
            return;
        };
        let Some((raw_name, raw_val)) = name_val.split_once('=') else {
            return;
        };
        let name = raw_name.trim();
        if name.is_empty() {
            return;
        }
        let value = raw_val.trim().to_string();

        let mut domain_attr: Option<String> = None;
        let mut path_attr: Option<String> = None;
        let mut secure = false;
        let mut expires_at_unix: Option<u64> = None;
        let mut expired_immediately = false;

        for attr in segments {
            let trimmed = attr.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((ak, av)) = trimmed.split_once('=') {
                let key = ak.trim().to_ascii_lowercase();
                let val = av.trim();
                match key.as_str() {
                    "domain" => {
                        let clean = val.trim_start_matches('.').to_ascii_lowercase();
                        if !clean.is_empty() {
                            domain_attr = Some(clean);
                        }
                    }
                    "path" => {
                        if val.starts_with('/') {
                            path_attr = Some(val.to_string());
                        }
                    }
                    "max-age" => {
                        if let Ok(secs) = val.parse::<i64>() {
                            if secs <= 0 {
                                expired_immediately = true;
                            } else {
                                expires_at_unix = Some(now_unix.saturating_add(secs as u64));
                            }
                        }
                    }
                    "expires" if expires_at_unix.is_none() && !expired_immediately => {
                        if let Some(ts) = parse_http_date_unix(val) {
                            if ts <= now_unix {
                                expired_immediately = true;
                            } else {
                                expires_at_unix = Some(ts);
                            }
                        }
                    }
                    _ => {}
                }
            } else if trimmed.eq_ignore_ascii_case("secure") {
                secure = true;
            }
        }

        let (domain, host_only) = match domain_attr {
            Some(dom) => {
                // Reject Set-Cookie Domain attributes that do not domain-match the origin host.
                if !domain_matches(&req_host, &dom) {
                    return;
                }
                (dom, false)
            }
            None => (req_host, true),
        };
        let path = path_attr.unwrap_or_else(|| default_cookie_path(response_url.path()));

        if expired_immediately {
            self.cookies
                .retain(|c| !(c.name == name && c.domain == domain && c.path == path));
            return;
        }

        self.upsert(StoredCookie {
            name: name.to_string(),
            value,
            domain,
            host_only,
            path,
            secure,
            expires_at_unix,
        });
    }

    /// Formats the `Cookie` request header value for `request_url`, if any stored cookies match.
    pub fn cookie_header_for(&self, request_url: &Url, now_unix: u64) -> Option<String> {
        let host = request_url.host_str()?.to_ascii_lowercase();
        let is_https = request_url.scheme() == "https";
        let req_path = if request_url.path().is_empty() {
            "/"
        } else {
            request_url.path()
        };

        let mut matching: Vec<&StoredCookie> = self
            .cookies
            .iter()
            .filter(|c| {
                if c.expires_at_unix.is_some_and(|exp| exp <= now_unix) {
                    return false;
                }
                if c.secure && !is_https {
                    return false;
                }
                let dom_ok = if c.host_only {
                    host == c.domain
                } else {
                    domain_matches(&host, &c.domain)
                };
                dom_ok && path_matches(req_path, &c.path)
            })
            .collect();

        if matching.is_empty() {
            return None;
        }

        // RFC 6265 §5.4: longer paths precede shorter paths.
        matching.sort_by_key(|a| std::cmp::Reverse(a.path.len()));
        let joined = matching
            .into_iter()
            .map(|c| format!("{}={}", c.name, c.value))
            .collect::<Vec<_>>()
            .join("; ");
        Some(joined)
    }

    fn upsert(&mut self, cookie: StoredCookie) {
        if let Some(existing) = self
            .cookies
            .iter_mut()
            .find(|c| c.name == cookie.name && c.domain == cookie.domain && c.path == cookie.path)
        {
            *existing = cookie;
        } else {
            self.cookies.push(cookie);
        }
    }
}

fn domain_matches(host: &str, cookie_domain: &str) -> bool {
    if host == cookie_domain {
        return true;
    }
    if let Some(prefix) = host.strip_suffix(cookie_domain)
        && prefix.ends_with('.')
        && host.parse::<std::net::IpAddr>().is_err()
    {
        return true;
    }
    false
}

fn path_matches(req_path: &str, cookie_path: &str) -> bool {
    if req_path == cookie_path {
        return true;
    }
    if let Some(rest) = req_path.strip_prefix(cookie_path) {
        return cookie_path.ends_with('/') || rest.starts_with('/');
    }
    false
}

fn default_cookie_path(uri_path: &str) -> String {
    if !uri_path.starts_with('/') || uri_path == "/" {
        return "/".to_string();
    }
    match uri_path.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(pos) => uri_path[..pos].to_string(),
    }
}

/// Parses an HTML `<meta http-equiv="refresh" content="N; url=...">` waiting page (`N <= 15s`), returning
/// `(delay_secs, target_url)`.
pub fn parse_meta_refresh(html_prefix: &[u8]) -> Option<(u64, String)> {
    let text = String::from_utf8_lossy(html_prefix);
    let lower = text.to_ascii_lowercase();
    let mut search_from = 0usize;

    while let Some(rel_tag) = lower[search_from..].find("<meta") {
        let tag_start = search_from + rel_tag;
        let Some(rel_end) = lower[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + rel_end;
        let tag_raw = &text[tag_start..=tag_end];
        let tag_lower = &lower[tag_start..=tag_end];
        search_from = tag_end + 1;

        let is_refresh = extract_html_attr(tag_raw, tag_lower, "http-equiv")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("refresh"));
        if !is_refresh {
            continue;
        }

        let Some(content_val) = extract_html_attr(tag_raw, tag_lower, "content") else {
            continue;
        };
        if let Some((delay, url)) = parse_refresh_content(&content_val)
            && delay <= MAX_META_REFRESH_SECS
            && !url.is_empty()
        {
            return Some((delay, decode_basic_html_entities(&url)));
        }
    }

    None
}

fn extract_html_attr(tag_raw: &str, tag_lower: &str, attr_name: &str) -> Option<String> {
    let mut offset = 0usize;
    while let Some(pos) = tag_lower[offset..].find(attr_name) {
        let idx = offset + pos;
        let before_ok = idx == 0
            || tag_lower.as_bytes()[idx - 1].is_ascii_whitespace()
            || matches!(tag_lower.as_bytes()[idx - 1], b'"' | b'\'' | b'/');
        let after_idx = idx + attr_name.len();
        offset = after_idx;
        if !before_ok {
            continue;
        }
        let rest_raw = tag_raw[after_idx..].trim_start();
        let Some(after_eq) = rest_raw.strip_prefix('=') else {
            continue;
        };
        let val_start = after_eq.trim_start();
        if let Some(quoted) = val_start.strip_prefix('"') {
            let end = quoted.find('"')?;
            return Some(quoted[..end].to_string());
        } else if let Some(quoted) = val_start.strip_prefix('\'') {
            let end = quoted.find('\'')?;
            return Some(quoted[..end].to_string());
        } else {
            let end = val_start
                .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
                .unwrap_or(val_start.len());
            return Some(val_start[..end].to_string());
        }
    }
    None
}

fn parse_refresh_content(content: &str) -> Option<(u64, String)> {
    let trimmed = content.trim();
    let sep = trimmed.find([';', ','])?;
    let (secs_part, rest) = (&trimmed[..sep], trimmed[sep + 1..].trim());
    let delay: u64 = secs_part.trim().parse().ok()?;
    let lower_rest = rest.to_ascii_lowercase();
    let url_part = if let Some(after_url) = lower_rest.strip_prefix("url") {
        let after_ws = rest[rest.len() - after_url.len()..].trim_start();
        after_ws.strip_prefix('=')?.trim()
    } else {
        rest
    };
    let clean_url = url_part.trim_matches('"').trim_matches('\'').trim().to_string();
    Some((delay, clean_url))
}

fn decode_basic_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&#38;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

/// Detects when a server answered with an HTML error, login, or expired-link page instead of an expected non-HTML file
/// or ranged continuation.
pub fn detect_unexpected_html_page(
    url: &Url,
    explicit_filename: Option<&str>,
    content_disposition: Option<&str>,
    mime_type: Option<&str>,
    is_ranged_continuation: bool,
    sniff_bytes: &[u8],
) -> Option<EngineError> {
    let mime_is_html = mime_type.is_some_and(|m| m == "text/html" || m == "application/xhtml+xml");
    let trimmed_sniff = trim_ascii_start(sniff_bytes);
    let sniff_lower = String::from_utf8_lossy(&trimmed_sniff[..trimmed_sniff.len().min(512)]).to_ascii_lowercase();
    let body_looks_html = sniff_lower.starts_with("<!doctype html") || sniff_lower.starts_with("<html");

    if !mime_is_html && !body_looks_html {
        return None;
    }

    // If the server explicitly attached an `.html`/`.htm` filename via Content-Disposition, allow downloading it.
    if let Some(cd) = content_disposition {
        let cd_lower = cd.to_ascii_lowercase();
        if cd_lower.contains("attachment") && (cd_lower.contains(".html") || cd_lower.contains(".htm")) {
            return None;
        }
    }

    // Determine if the user/URL clearly expected a non-HTML file, or if we are mid-resume on a non-HTML download.
    let expected_ext = explicit_filename.and_then(non_empty_ext).or_else(|| {
        url.path_segments()
            .and_then(|mut s| s.next_back())
            .and_then(non_empty_ext)
    });

    let clearly_expects_binary_or_doc = match expected_ext.as_deref() {
        Some("html" | "htm" | "xhtml" | "php" | "asp" | "aspx" | "jsp") => false,
        Some(_) => true,
        None => false,
    };

    if !is_ranged_continuation && !clearly_expects_binary_or_doc {
        return None;
    }

    let full_text_lower = String::from_utf8_lossy(&sniff_bytes[..sniff_bytes.len().min(2048)]).to_ascii_lowercase();
    if full_text_lower.contains("link expired")
        || full_text_lower.contains("link has expired")
        || full_text_lower.contains("session expired")
    {
        return Some(EngineError::new(
            DownloadErrorKind::ExpiredLink,
            "Download link expired (server returned an expiration web page instead of the file)",
            false,
        ));
    }

    Some(EngineError::new(
        DownloadErrorKind::HtmlErrorPage,
        "Server sent a web page instead of the expected file",
        false,
    ))
}

fn non_empty_ext(name: &str) -> Option<String> {
    let (_, ext) = split_stem_and_ext(name);
    let clean = ext.trim_start_matches('.').to_ascii_lowercase();
    (!clean.is_empty()).then_some(clean)
}

fn trim_ascii_start(mut b: &[u8]) -> &[u8] {
    // Strip UTF-8 BOM and leading ASCII whitespace.
    if let Some(rest) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        b = rest;
    }
    while let Some((first, rest)) = b.split_first() {
        if first.is_ascii_whitespace() {
            b = rest;
        } else {
            break;
        }
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_imf_rfc850_and_asctime_http_dates() {
        assert_eq!(parse_http_date_unix("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784_111_777));
        assert_eq!(
            parse_http_date_unix("Sunday, 06-Nov-94 08:49:37 GMT"),
            Some(784_111_777)
        );
        assert_eq!(parse_http_date_unix("Sun Nov  6 08:49:37 1994"), Some(784_111_777));
        assert_eq!(
            parse_retry_after_at("Sun, 06 Nov 1994 08:49:47 GMT", 784_111_777),
            Some(10)
        );
        assert_eq!(parse_retry_after_at("12", 784_111_777), Some(12));
    }

    #[test]
    fn cookie_jar_respects_domain_path_secure_and_archive_org_redirects() {
        let init = Url::parse("https://files.example.org/releases/app.zip").unwrap();
        let mut jar = CookieJar::new();
        jar.seed_cookie_header(&init, "sid=initial123; theme=dark");

        // Redirect on subdomain sets Domain=example.org cookie and Secure cookie.
        jar.ingest_set_cookie(
            &init,
            "dl_token=xyz987; Domain=.example.org; Path=/; Secure",
            1_800_000_000,
        );
        let cdn = Url::parse("https://cdn.example.org/dl/app.zip").unwrap();
        let hdr = jar.cookie_header_for(&cdn, 1_800_000_005).unwrap();
        assert_eq!(hdr, "dl_token=xyz987");
        // Host-only `sid` did NOT leak to `cdn.example.org`!
        assert!(!hdr.contains("sid="));

        // Cross-origin to unrelated host gets nothing.
        let other = Url::parse("https://mirror.other.net/app.zip").unwrap();
        assert!(jar.cookie_header_for(&other, 1_800_000_005).is_none());
        assert!(!may_forward_origin_credentials(&init, &other));

        // archive.org -> ia800500.us.archive.org preserves credentials!
        let arch1 = Url::parse("https://archive.org/download/item/file.iso").unwrap();
        let arch2 = Url::parse("https://ia800500.us.archive.org/12/items/item/file.iso").unwrap();
        assert!(may_forward_origin_credentials(&arch1, &arch2));
    }

    #[test]
    fn parses_meta_refresh_and_detects_unexpected_html() {
        let html = br#"<!DOCTYPE html><html><head><META HTTP-EQUIV="Refresh" CONTENT="2; URL=/dl/real.zip?tok=1&amp;ok=2"></head></html>"#;
        let (delay, target) = parse_meta_refresh(html).unwrap();
        assert_eq!(delay, 2);
        assert_eq!(target, "/dl/real.zip?tok=1&ok=2");

        let login_html = b"<!DOCTYPE html><html><body>Please sign in to download</body></html>";
        let zip_url = Url::parse("https://example.org/files/archive.zip").unwrap();
        let err = detect_unexpected_html_page(&zip_url, None, None, Some("text/html"), false, login_html).unwrap();
        assert_eq!(err.kind, DownloadErrorKind::HtmlErrorPage);

        // Downloading an actual `.html` page is allowed!
        let page_url = Url::parse("https://example.org/docs/guide.html").unwrap();
        assert!(detect_unexpected_html_page(&page_url, None, None, Some("text/html"), false, login_html).is_none());
    }

    #[test]
    fn bot_checks_are_told_apart_from_plain_refusals() {
        let h = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<Vec<_>>()
        };
        assert!(is_bot_check_refusal(403, &h(&[("CF-Mitigated", "challenge")])));
        assert!(is_bot_check_refusal(
            503,
            &h(&[("Server", "cloudflare"), ("Content-Type", "text/html; charset=UTF-8")])
        ));
        assert!(!is_bot_check_refusal(
            403,
            &h(&[("Server", "nginx"), ("Content-Type", "text/html")])
        ));
        assert!(!is_bot_check_refusal(404, &h(&[("cf-mitigated", "challenge")])));
        assert!(!is_bot_check_refusal(
            503,
            &h(&[("Server", "cloudflare"), ("Content-Type", "application/json")])
        ));
        let err = classify_response(403, &h(&[("x-datadome", "protected")]), None);
        assert_eq!(err.kind, DownloadErrorKind::BotCheck);
        assert!(!err.retryable);
        assert_eq!(classify_response(403, &[], None).kind, DownloadErrorKind::Forbidden);
    }
}
