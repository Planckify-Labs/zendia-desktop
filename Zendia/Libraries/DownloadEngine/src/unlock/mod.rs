// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Debrid accounts: services (Real-Debrid, AllDebrid, Premiumize, TorBox, Mega-Debrid) that fetch a file host's
//! file on their own servers and hand back a direct link. Each module speaks its service's public API: sign in (a
//! device code where the service has one, else a token or a password), the account's state, the hosts it supports,
//! a link unlocked into a direct one (waiting while the service prepares it), and torrents fetched by the service.
//!
//! The person's token goes only to its own service, in a header or a request body, never in an address. Requests are
//! paced well under each service's published limit. No list of hosts is shipped: each service says which it reads.

mod alldebrid;
mod megadebrid;
mod premiumize;
mod realdebrid;
mod torbox;

use crate::error::EngineError;
use crate::{EngineOptions, transfer::api_request};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use url::Url;
use zendia_download_protocol::DownloadErrorKind;

/// The services Zendia speaks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Service {
    RealDebrid,
    AllDebrid,
    Premiumize,
    TorBox,
    MegaDebrid,
}

impl Service {
    pub const ALL: [Service; 5] = [
        Service::RealDebrid,
        Service::AllDebrid,
        Service::Premiumize,
        Service::TorBox,
        Service::MegaDebrid,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Service::RealDebrid => "real-debrid",
            Service::AllDebrid => "alldebrid",
            Service::Premiumize => "premiumize",
            Service::TorBox => "torbox",
            Service::MegaDebrid => "mega-debrid",
        }
    }

    pub fn from_id(id: &str) -> Option<Service> {
        Service::ALL.into_iter().find(|s| s.id() == id)
    }

    pub fn name(self) -> &'static str {
        match self {
            Service::RealDebrid => "Real-Debrid",
            Service::AllDebrid => "AllDebrid",
            Service::Premiumize => "Premiumize",
            Service::TorBox => "TorBox",
            Service::MegaDebrid => "Mega-Debrid",
        }
    }

    /// How a person signs in: a code typed on the service's page, or a token (or user name and password).
    pub fn has_device_sign_in(self) -> bool {
        matches!(self, Service::RealDebrid | Service::AllDebrid | Service::TorBox)
    }

    pub fn takes_torrents(self) -> bool {
        !matches!(self, Service::MegaDebrid)
    }

    /// The page that shows the person's API token.
    pub fn token_page(self) -> &'static str {
        match self {
            Service::RealDebrid => "https://real-debrid.com/apitoken",
            Service::AllDebrid => "https://alldebrid.com/apikeys/",
            Service::Premiumize => "https://www.premiumize.me/account",
            Service::TorBox => "https://torbox.app/settings",
            Service::MegaDebrid => "https://www.mega-debrid.eu/index.php?page=applications",
        }
    }

    fn default_base(self) -> &'static str {
        match self {
            Service::RealDebrid => "https://api.real-debrid.com",
            Service::AllDebrid => "https://api.alldebrid.com",
            Service::Premiumize => "https://www.premiumize.me",
            Service::TorBox => "https://api.torbox.app",
            Service::MegaDebrid => "https://www.mega-debrid.eu",
        }
    }

    /// Requests at most this often (well under the service's limit).
    fn min_gap(self) -> Duration {
        match self {
            Service::RealDebrid => Duration::from_millis(500), // 120 a minute (it allows 250)
            Service::AllDebrid => Duration::from_millis(200),  // 300 a minute (it allows 600)
            Service::Premiumize => Duration::from_millis(1000), // 60 a minute (no published limit)
            Service::TorBox => Duration::from_millis(500),     // 120 a minute (it allows 300)
            Service::MegaDebrid => Duration::from_millis(1000), // 60 a minute (it allows 50 a second)
        }
    }
}

/// The account as the service describes it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AccountInfo {
    pub name: String,
    /// `None` when the service does not say.
    pub premium: Option<bool>,
    /// Unix seconds.
    pub premium_until: Option<i64>,
    /// Bytes left today, when the service counts them.
    pub traffic_left: Option<u64>,
}

/// A file host's link, unlocked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Unlocked {
    pub url: String,
    pub filename: Option<String>,
    pub size: Option<u64>,
}

/// A sign-in by a code the person types on the service's page.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DeviceCode {
    pub user_code: String,
    pub verification_url: String,
    /// What the service needs to be asked again with (opaque to everything outside this module).
    pub poll: String,
    pub interval_secs: u64,
    pub expires_in_secs: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DevicePoll {
    Pending,
    /// The secret to keep (a token, or credentials the module understands).
    Signed(String),
    Expired,
}

/// A torrent the service fetches.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RemoteTorrent {
    pub progress: f32,
    pub ready: bool,
    pub error: Option<String>,
    pub files: Vec<RemoteFile>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RemoteFile {
    /// The path inside the torrent, as the service names it.
    pub path: String,
    pub size: Option<u64>,
    /// What the module needs to get the file's direct link (a link to unlock, a direct link, or a file id).
    pub locator: String,
}

fn bases() -> &'static Mutex<HashMap<Service, String>> {
    static B: OnceLock<Mutex<HashMap<Service, String>>> = OnceLock::new();
    B.get_or_init(Default::default)
}

/// Points a service at another address (the lab's fakes).
pub fn set_base_for_tests(service: Service, base: &str) {
    bases()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(service, base.trim_end_matches('/').to_string());
}

fn base(service: Service) -> String {
    bases()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&service)
        .cloned()
        .unwrap_or_else(|| service.default_base().to_string())
}

async fn pace(service: Service) {
    static LAST: OnceLock<Mutex<HashMap<Service, Instant>>> = OnceLock::new();
    let wait = {
        let mut g = LAST
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let next = g.get(&service).map(|t| *t + service.min_gap()).unwrap_or(now);
        let at = next.max(now);
        g.insert(service, at);
        at - now
    };
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
}

/// A request to `service`: `path_and_query` under its base, a bearer token if any, a form or JSON body if any.
async fn call(
    service: Service,
    options: &EngineOptions,
    path_and_query: &str,
    bearer: Option<&str>,
    body: Body<'_>,
) -> Result<(u16, Value), EngineError> {
    let url = Url::parse(&format!("{}{}", base(service), path_and_query))
        .map_err(|e| EngineError::protocol(format!("bad service address: {e}")))?;
    let mut headers = vec![("Accept".to_string(), "application/json".to_string())];
    if let Some(t) = bearer {
        headers.push(("Authorization".into(), format!("Bearer {t}")));
    }
    let method = if matches!(body, Body::Delete) { "DELETE" } else { "GET" };
    let body = match body {
        Body::None | Body::Delete => None,
        Body::Form(fields) => Some((
            "application/x-www-form-urlencoded",
            url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(fields.iter().map(|(k, v)| (*k, v.as_str())))
                .finish()
                .into_bytes(),
        )),
        Body::Json(v) => Some(("application/json", serde_json::to_vec(v).unwrap_or_default())),
    };
    for attempt in 0..3 {
        pace(service).await;
        let (status, text) = api_request(options, method, &url, &headers, body.clone(), 4 * 1024 * 1024).await?;
        if status == 429 && attempt < 2 {
            // Asked too often: wait, then once more.
            tokio::time::sleep(Duration::from_secs(5 * (attempt + 1))).await;
            continue;
        }
        let value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if value.is_null() && status >= 400 {
            return Err(http_error(service, status));
        }
        return Ok((status, value));
    }
    Err(problem(
        service,
        DownloadErrorKind::Refused,
        "asked too often; try again in a minute",
        true,
    ))
}

#[derive(Clone)]
enum Body<'a> {
    None,
    Delete,
    Form(&'a [(&'a str, String)]),
    Json(&'a Value),
}

/// An error worded for the person, naming the service.
pub(crate) fn problem(service: Service, kind: DownloadErrorKind, what: &str, retryable: bool) -> EngineError {
    EngineError::new(kind, format!("{}: {what}", service.name()), retryable)
}

fn http_error(service: Service, status: u16) -> EngineError {
    match status {
        401 => problem(
            service,
            DownloadErrorKind::AuthRequired,
            "sign in again (the token was refused)",
            false,
        ),
        403 => problem(
            service,
            DownloadErrorKind::Forbidden,
            "the account may not do this (premium needed?)",
            false,
        ),
        404 => problem(service, DownloadErrorKind::NotFound, "not found", false),
        503 | 502 => problem(service, DownloadErrorKind::Network, "the service is down for now", true),
        _ => problem(
            service,
            DownloadErrorKind::Other,
            &format!("unexpected answer (HTTP {status})"),
            true,
        ),
    }
}

/// The account's state.
pub async fn account(service: Service, secret: &str, options: &EngineOptions) -> Result<AccountInfo, EngineError> {
    match service {
        Service::RealDebrid => realdebrid::account(secret, options).await,
        Service::AllDebrid => alldebrid::account(secret, options).await,
        Service::Premiumize => premiumize::account(secret, options).await,
        Service::TorBox => torbox::account(secret, options).await,
        Service::MegaDebrid => megadebrid::account(secret, options).await,
    }
}

/// The hosts the service unlocks (domains, lower case).
pub async fn hosts(service: Service, secret: &str, options: &EngineOptions) -> Result<Vec<String>, EngineError> {
    let mut out = match service {
        Service::RealDebrid => realdebrid::hosts(secret, options).await?,
        Service::AllDebrid => alldebrid::hosts(secret, options).await?,
        Service::Premiumize => premiumize::hosts(secret, options).await?,
        Service::TorBox => torbox::hosts(secret, options).await?,
        Service::MegaDebrid => megadebrid::hosts(options).await?,
    };
    for h in &mut out {
        *h = h.trim().trim_start_matches("www.").to_ascii_lowercase();
    }
    out.retain(|h| !h.is_empty());
    out.sort();
    out.dedup();
    Ok(out)
}

/// Whether `host` (of a link) is one of `hosts` (a domain or a subdomain of one).
pub fn host_supported(hosts: &[String], host: &str) -> bool {
    let host = host.trim_start_matches("www.").to_ascii_lowercase();
    hosts.iter().any(|h| host == *h || host.ends_with(&format!(".{h}")))
}

/// Unlocks `link`; `waiting` hears what the service is doing while it prepares the file ("40% at TorBox").
pub async fn unlock(
    service: Service,
    secret: &str,
    link: &str,
    options: &EngineOptions,
    waiting: &(dyn Fn(String) + Send + Sync),
) -> Result<Unlocked, EngineError> {
    match service {
        Service::RealDebrid => realdebrid::unlock(secret, link, options).await,
        Service::AllDebrid => alldebrid::unlock(secret, link, options, waiting).await,
        Service::Premiumize => premiumize::unlock(secret, link, options).await,
        Service::TorBox => torbox::unlock(secret, link, options, waiting).await,
        Service::MegaDebrid => megadebrid::unlock(secret, link, options).await,
    }
}

/// Starts a sign-in by code.
pub async fn device_start(service: Service, options: &EngineOptions) -> Result<DeviceCode, EngineError> {
    match service {
        Service::RealDebrid => realdebrid::device_start(options).await,
        Service::AllDebrid => alldebrid::device_start(options).await,
        Service::TorBox => torbox::device_start(options).await,
        _ => Err(problem(
            service,
            DownloadErrorKind::Other,
            "signs in with a token instead",
            false,
        )),
    }
}

/// Asks whether the person typed the code yet.
pub async fn device_poll(
    service: Service,
    code: &DeviceCode,
    options: &EngineOptions,
) -> Result<DevicePoll, EngineError> {
    match service {
        Service::RealDebrid => realdebrid::device_poll(code, options).await,
        Service::AllDebrid => alldebrid::device_poll(code, options).await,
        Service::TorBox => torbox::device_poll(code, options).await,
        _ => Ok(DevicePoll::Expired),
    }
}

/// Mega-Debrid's sign-in with a user name and password: the token to keep.
pub async fn sign_in_password(
    service: Service,
    login: &str,
    password: &str,
    options: &EngineOptions,
) -> Result<String, EngineError> {
    match service {
        Service::MegaDebrid => megadebrid::sign_in(login, password, options).await,
        _ => Err(problem(
            service,
            DownloadErrorKind::Other,
            "signs in with a code or a token",
            false,
        )),
    }
}

/// Gives the service a magnet link; its id there.
pub async fn torrent_add(
    service: Service,
    secret: &str,
    magnet: &str,
    options: &EngineOptions,
) -> Result<String, EngineError> {
    match service {
        Service::RealDebrid => realdebrid::torrent_add(secret, magnet, options).await,
        Service::AllDebrid => alldebrid::torrent_add(secret, magnet, options).await,
        Service::Premiumize => premiumize::torrent_add(secret, magnet, options).await,
        Service::TorBox => torbox::torrent_add(secret, magnet, options).await,
        Service::MegaDebrid => Err(problem(
            service,
            DownloadErrorKind::Other,
            "does not take torrents",
            false,
        )),
    }
}

/// How far the service is with a torrent, and its files once ready.
pub async fn torrent_state(
    service: Service,
    secret: &str,
    id: &str,
    options: &EngineOptions,
) -> Result<RemoteTorrent, EngineError> {
    match service {
        Service::RealDebrid => realdebrid::torrent_state(secret, id, options).await,
        Service::AllDebrid => alldebrid::torrent_state(secret, id, options).await,
        Service::Premiumize => premiumize::torrent_state(secret, id, options).await,
        Service::TorBox => torbox::torrent_state(secret, id, options).await,
        Service::MegaDebrid => Err(problem(
            service,
            DownloadErrorKind::Other,
            "does not take torrents",
            false,
        )),
    }
}

/// A ready torrent file's direct link.
pub async fn torrent_file_link(
    service: Service,
    secret: &str,
    id: &str,
    file: &RemoteFile,
    options: &EngineOptions,
) -> Result<String, EngineError> {
    match service {
        Service::RealDebrid => Ok(realdebrid::unlock(secret, &file.locator, options).await?.url),
        Service::TorBox => torbox::torrent_file_link(secret, id, &file.locator, options).await,
        // AllDebrid and Premiumize list direct links with the files.
        _ => Ok(file.locator.clone()),
    }
}

/// Takes the torrent off the account's list (on Premiumize, only the transfer's record).
pub async fn torrent_delete(
    service: Service,
    secret: &str,
    id: &str,
    options: &EngineOptions,
) -> Result<(), EngineError> {
    match service {
        Service::RealDebrid => realdebrid::torrent_delete(secret, id, options).await,
        Service::AllDebrid => alldebrid::torrent_delete(secret, id, options).await,
        Service::Premiumize => premiumize::torrent_delete(secret, id, options).await,
        Service::TorBox => torbox::torrent_delete(secret, id, options).await,
        Service::MegaDebrid => Ok(()),
    }
}

fn str_of(v: &Value, key: &str) -> Option<String> {
    match v.get(key)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn u64_of(v: &Value, key: &str) -> Option<u64> {
    match v.get(key)? {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn i64_of(v: &Value, key: &str) -> Option<i64> {
    match v.get(key)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// The file name in a direct link's path (decoded), when the service does not give one.
fn name_from_url(url: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    let last = u.path_segments()?.rfind(|s| !s.is_empty())?;
    let decoded = url::form_urlencoded::parse(format!("x={last}").as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())?;
    (!decoded.is_empty()).then_some(decoded)
}

/// Waits with growing pauses (2 s up to 30 s) until `max` has passed.
struct Backoff {
    started: Instant,
    next: Duration,
    max: Duration,
}

impl Backoff {
    fn new(max: Duration) -> Self {
        Self {
            started: Instant::now(),
            next: Duration::from_secs(2),
            max,
        }
    }

    async fn wait(&mut self) -> bool {
        if self.started.elapsed() >= self.max {
            return false;
        }
        tokio::time::sleep(self.next).await;
        self.next = (self.next * 3 / 2).min(Duration::from_secs(30));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_match_their_subdomains_only() {
        let hosts = vec!["1fichier.com".to_string(), "rapidgator.net".to_string()];
        assert!(host_supported(&hosts, "1fichier.com") && host_supported(&hosts, "www.1fichier.com"));
        assert!(host_supported(&hosts, "dl3.rapidgator.net"));
        assert!(!host_supported(&hosts, "not1fichier.com") && !host_supported(&hosts, "example.org"));
        assert_eq!(Service::from_id("torbox"), Some(Service::TorBox));
        assert_eq!(
            name_from_url("https://cdn.example.net/d/abc/My%20file.zip").as_deref(),
            Some("My file.zip")
        );
    }
}
