// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The download manager's network preferences, site rules, site logins and capture rules, persisted in
//! `<profile>/downloads/download-prefs.json`.
//!
//! Passwords never live here: a site login or a proxy login keeps only a key into the [`SecretStore`] (the system
//! keychain). The core reads the secret when a download needs it and puts it in that download's spec only.

use crate::settings::zendia_profile_dir;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use zendia_download_protocol::{
    DownloadAuthSpec, DownloadSpec, NetworkAdapterInfo, NetworkConfigSpec, ProxySpec, SiteRuleSpec,
};

pub const DOWNLOAD_PREFS_VERSION: u32 = 1;

/// The keychain key of the manual proxy's password.
pub const MANUAL_PROXY_SECRET_KEY: &str = "downloads/proxy/manual";

/// Where secrets live: the system keychain, or a private file when there is none.
pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&self, key: &str, label: &str, value: &str) -> Result<(), String>;
    fn delete(&self, key: &str) -> Result<(), String>;
    /// Says where secrets are kept, for Settings ("System keychain", "Private file in your profile").
    fn location(&self) -> String;
}

/// The keychain key of the aria2 RPC's secret token.
pub const ARIA2_SECRET_KEY: &str = "downloads/aria2/secret";

/// Settings -> Downloads -> Automation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutsidePrefs {
    /// Zendia's agents (and MCP clients connected to them) may list, add and control downloads.
    pub agents: bool,
    /// The aria2 JSON-RPC on this computer only (off by default).
    pub aria2: bool,
    pub aria2_port: u16,
    /// Web pages (an AriaNg served from a site) allowed to call the RPC, by origin; pages from elsewhere are refused.
    pub aria2_origins: Vec<String>,
}

impl Default for OutsidePrefs {
    fn default() -> Self {
        Self {
            agents: true,
            aria2: false,
            aria2_port: 6800,
            aria2_origins: Vec::new(),
        }
    }
}

/// Everything Settings -> Downloads keeps that is not a plain setting.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DownloadPrefs {
    #[serde(default)]
    pub version: u32,
    /// Proxy, DNS, adapter, kill switch, connection defaults. The manual proxy's password is never stored here.
    #[serde(default)]
    pub network: NetworkConfigSpec,
    #[serde(default)]
    pub capture: CaptureRules,
    #[serde(default)]
    pub site_rules: Vec<SiteRule>,
    #[serde(default)]
    pub site_logins: Vec<SiteLogin>,
    /// The torrent session: ports, discovery, limits, trackers, blocklist, seeding limits.
    #[serde(default)]
    pub torrents: zendia_download_protocol::torrent::TorrentSettings,
    /// Duplicates, finish actions, categories, notifications, clipboard watching.
    #[serde(default)]
    pub general: crate::downloads::add::GeneralPrefs,
    /// Testing, repairing and extracting archives.
    #[serde(default)]
    pub archives: crate::downloads::archives::ArchivePrefs,
    /// Video defaults and the helper programs.
    #[serde(default)]
    pub video: Box<crate::downloads::video::VideoPrefs>,
    /// Debrid accounts (their secrets are in the keychain).
    #[serde(default)]
    pub accounts: crate::downloads::debrid::AccountsPrefs,
    /// Reaching downloads from outside: agents, the aria2 RPC.
    #[serde(default)]
    pub outside: OutsidePrefs,
    #[serde(default)]
    pub next_id: u64,
}

impl Default for DownloadPrefs {
    fn default() -> Self {
        Self {
            version: DOWNLOAD_PREFS_VERSION,
            network: NetworkConfigSpec::default(),
            capture: CaptureRules::default(),
            site_rules: Vec::new(),
            site_logins: Vec::new(),
            torrents: zendia_download_protocol::torrent::TorrentSettings::default(),
            general: crate::downloads::add::GeneralPrefs::default(),
            archives: crate::downloads::archives::ArchivePrefs::default(),
            video: Box::default(),
            accounts: Default::default(),
            outside: OutsidePrefs::default(),
            next_id: 1,
        }
    }
}

/// Which page downloads Zendia's engine takes from the browser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureRules {
    /// Take page downloads at all.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Also take types the browser shows itself (pictures, PDF, text) when they arrive as downloads.
    #[serde(default)]
    pub capture_viewable: bool,
    /// Extensions always taken, even when `capture_viewable` is off (`pdf`, `svg`).
    #[serde(default)]
    pub always_extensions: Vec<String>,
    /// Extensions never taken.
    #[serde(default)]
    pub never_extensions: Vec<String>,
    /// Site patterns whose downloads stay with the browser.
    #[serde(default)]
    pub never_sites: Vec<String>,
    /// Files smaller than this stay with the browser; `None` takes every size.
    #[serde(default)]
    pub min_size_bytes: Option<u64>,
    /// Holding these keys while clicking a link sends it to the engine, whatever the rules say.
    #[serde(default = "default_force_key")]
    pub force_key: CaptureKey,
    /// Holding these keys while clicking a link leaves it to the browser.
    #[serde(default = "default_skip_key")]
    pub skip_key: CaptureKey,
}

fn yes() -> bool {
    true
}

fn default_force_key() -> CaptureKey {
    CaptureKey::CtrlAlt
}

fn default_skip_key() -> CaptureKey {
    CaptureKey::AltShift
}

impl Default for CaptureRules {
    fn default() -> Self {
        Self {
            enabled: true,
            capture_viewable: false,
            always_extensions: Vec::new(),
            never_extensions: Vec::new(),
            never_sites: Vec::new(),
            min_size_bytes: None,
            force_key: default_force_key(),
            skip_key: default_skip_key(),
        }
    }
}

/// The keys held while clicking a link. Alt alone is Glance's default key, and Ctrl, Shift and Ctrl+Shift open tabs
/// and windows, so the defaults are two-key combinations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureKey {
    #[default]
    None,
    Alt,
    AltShift,
    CtrlAlt,
}

impl CaptureKey {
    pub const ALL: [CaptureKey; 4] = [Self::None, Self::Alt, Self::AltShift, Self::CtrlAlt];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Off",
            Self::Alt => "Alt",
            Self::AltShift => "Alt+Shift",
            Self::CtrlAlt => "Ctrl+Alt",
        }
    }

    /// The name pages use for this combination (`automation_world.js`), or `None` when off.
    pub fn page_name(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Alt => Some("alt"),
            Self::AltShift => Some("alt_shift"),
            Self::CtrlAlt => Some("ctrl_alt"),
        }
    }
}

/// Settings for downloads from sites matching `pattern`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteRule {
    pub id: u64,
    /// `example.com` (and its subdomains), `*.example.com`, or a URL pattern with `*` (`https://cdn.example.com/x/*`).
    pub pattern: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub max_connections: Option<u32>,
    /// A proxy URL (`socks5://host:port`), `direct`, or `None` to use the global proxy.
    #[serde(default)]
    pub proxy: Option<String>,
    /// Fetch through the browser's own connection when the site's bot check refuses the engine.
    #[serde(default)]
    pub browser_like: bool,
    /// A network adapter for this site only.
    #[serde(default)]
    pub adapter: Option<String>,
}

/// A login for sites matching `pattern`; the password is in the keychain under [`SiteLogin::secret_key`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteLogin {
    pub id: u64,
    pub pattern: String,
    pub username: String,
    #[serde(default)]
    pub has_password: bool,
}

impl SiteLogin {
    pub fn secret_key(&self) -> String {
        format!("downloads/site-login/{}", self.id)
    }
}

/// Live network facts from DownloadServer, for Settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DownloadNetworkStatus {
    pub adapters: Vec<NetworkAdapterInfo>,
    pub bound_interface: Option<String>,
    pub bound_interface_up: bool,
    pub reason: Option<String>,
    pub learned_hosts: Vec<(String, u32, u64)>,
    /// The latest "Test" results: `(is_dns, ok, latency_ms, detail)`.
    pub last_dns_test: Option<NetworkTestOutcome>,
    pub last_proxy_test: Option<NetworkTestOutcome>,
    /// Where secrets are kept.
    pub secret_location: String,
    /// How many archive passwords are saved (the passwords stay in the secret store).
    pub archive_passwords: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkTestOutcome {
    pub request_id: u64,
    pub running: bool,
    pub ok: bool,
    pub latency_ms: Option<u64>,
    pub detail: String,
}

/// Whether `pattern` covers `url`.
///
/// A bare host (`example.com`) covers that host and its subdomains; `*.example.com` covers only subdomains; a pattern
/// with `://` or `/` is matched against the whole URL with `*` as a wildcard. `*` alone covers everything. Matching
/// ignores case.
pub fn pattern_matches(pattern: &str, url: &str) -> bool {
    let pattern = pattern.trim().to_ascii_lowercase();
    if pattern.is_empty() {
        return false;
    }
    if pattern == "*" {
        return true;
    }
    let url_lower = url.trim().to_ascii_lowercase();
    if pattern.contains("://") || pattern.contains('/') {
        return wildcard_match(&url_lower, &pattern);
    }
    let Some(host) = url_host(&url_lower) else {
        return false;
    };
    let host = host.trim_end_matches('.');
    let (pattern_host, pattern_port) = match pattern.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => (h.to_string(), Some(p.to_string())),
        _ => (pattern.clone(), None),
    };
    if let Some(port) = pattern_port
        && url_port(&url_lower).as_deref() != Some(port.as_str())
    {
        return false;
    }
    if let Some(suffix) = pattern_host.strip_prefix("*.") {
        return host.ends_with(&format!(".{suffix}"));
    }
    if pattern_host.contains('*') {
        return wildcard_match(host, &pattern_host);
    }
    host == pattern_host || host.ends_with(&format!(".{pattern_host}"))
}

fn url_host(url: &str) -> Option<String> {
    url::Url::parse(url).ok()?.host_str().map(str::to_string)
}

fn url_port(url: &str) -> Option<String> {
    url::Url::parse(url)
        .ok()?
        .port_or_known_default()
        .map(|p| p.to_string())
}

/// `*` matches any run of characters (including none).
fn wildcard_match(text: &str, pattern: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return text == pattern;
    }
    let mut rest = text;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            match rest.strip_prefix(part) {
                Some(r) => rest = r,
                None => return false,
            }
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else {
            match rest.find(part) {
                Some(pos) => rest = &rest[pos + part.len()..],
                None => return false,
            }
        }
    }
    true
}

/// Extensions the browser shows itself rather than saving; left to the browser unless `capture_viewable` is set.
const VIEWABLE_EXTENSIONS: &[&str] = &[
    "html", "htm", "xhtml", "shtml", "txt", "text", "json", "xml", "css", "js", "mjs", "svg", "png", "jpg", "jpeg",
    "gif", "webp", "avif", "bmp", "ico", "pdf",
];

const VIEWABLE_MIME_PREFIXES: &[&str] = &[
    "text/",
    "image/",
    "application/pdf",
    "application/json",
    "application/xml",
    "application/xhtml",
    "application/javascript",
];

/// What the browser knows about a page download it is about to hand over.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptureOffer {
    pub url: String,
    pub method: String,
    pub filename: String,
    pub mime_type: Option<String>,
    pub total_size: Option<u64>,
}

/// The decision on a page download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureDecision {
    /// Zendia's engine downloads it.
    Take,
    /// The browser keeps it; the reason is shown in the downloads list.
    Leave(&'static str),
}

/// Applies the capture rules to a page download: sites, types and sizes. (Keys held on a link click are handled in
/// the page, which then asks for the download directly.)
pub fn decide_capture(rules: &CaptureRules, offer: &CaptureOffer) -> CaptureDecision {
    let lower = offer.url.trim().to_ascii_lowercase();
    let engine_scheme = ["http://", "https://", "ftp://", "ftps://"]
        .iter()
        .any(|s| lower.starts_with(s));
    if !engine_scheme || !offer.method.eq_ignore_ascii_case("GET") {
        return CaptureDecision::Leave("The browser keeps downloads it cannot fetch again");
    }
    if !rules.enabled {
        return CaptureDecision::Leave("Capture is off in Settings");
    }
    if rules.never_sites.iter().any(|p| pattern_matches(p, &offer.url)) {
        return CaptureDecision::Leave("This site's downloads stay with the browser");
    }
    let ext = extension_of(&offer.filename)
        .or_else(|| extension_of(url_leaf(&offer.url)))
        .unwrap_or_default();
    let listed = |list: &[String]| {
        !ext.is_empty()
            && list
                .iter()
                .any(|e| e.trim().trim_start_matches('.').eq_ignore_ascii_case(&ext))
    };
    if listed(&rules.never_extensions) {
        return CaptureDecision::Leave("This file type stays with the browser");
    }
    if listed(&rules.always_extensions) {
        return CaptureDecision::Take;
    }
    if let (Some(min), Some(size)) = (rules.min_size_bytes, offer.total_size)
        && size < min
    {
        return CaptureDecision::Leave("Smaller than the capture size in Settings");
    }
    if !rules.capture_viewable {
        let viewable_ext = VIEWABLE_EXTENSIONS.contains(&ext.as_str());
        let viewable_mime = offer
            .mime_type
            .as_deref()
            .map(|m| m.to_ascii_lowercase())
            .is_some_and(|m| VIEWABLE_MIME_PREFIXES.iter().any(|p| m.starts_with(p)));
        if viewable_ext || (ext.is_empty() && viewable_mime) {
            return CaptureDecision::Leave("A type the browser shows itself");
        }
    }
    CaptureDecision::Take
}

fn url_leaf(url: &str) -> &str {
    let no_query = url.split(['?', '#']).next().unwrap_or(url);
    no_query.rsplit('/').next().unwrap_or("")
}

fn extension_of(name: &str) -> Option<String> {
    let (stem, ext) = name.trim().rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() || ext.len() > 12 || !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// The first enabled site rule covering `url`; more specific patterns (longer) win over shorter ones.
pub fn site_rule_for<'a>(rules: &'a [SiteRule], url: &str) -> Option<&'a SiteRule> {
    rules
        .iter()
        .filter(|r| r.enabled && pattern_matches(&r.pattern, url))
        .max_by_key(|r| r.pattern.trim().len())
}

/// The login covering `url`, the most specific pattern first.
/// Whether a download of `url` that a bot check refused goes once through Ladybird: on for every site unless turned off
/// in Settings, and always for sites whose rule asks for it.
pub fn browser_retry_allowed(prefs: &DownloadPrefs, url: &str) -> bool {
    prefs.network.browser_retry || site_rule_for(&prefs.site_rules, url).is_some_and(|r| r.browser_like)
}

pub fn site_login_for<'a>(logins: &'a [SiteLogin], url: &str) -> Option<&'a SiteLogin> {
    logins
        .iter()
        .filter(|l| !l.username.is_empty() && pattern_matches(&l.pattern, url))
        .max_by_key(|l| l.pattern.trim().len())
}

/// Fills a download's spec from the preferences: the site rule (headers, User-Agent, connections, proxy, adapter,
/// browser-like retry), the site login and its password, and the FTP and date settings. Values the download already
/// set for itself win.
pub fn apply_to_spec(prefs: &DownloadPrefs, spec: &mut DownloadSpec, secrets: Option<&dyn SecretStore>) {
    if let Some(rule) = site_rule_for(&prefs.site_rules, &spec.url) {
        spec.site_rules = Some(SiteRuleSpec {
            max_connections: rule.max_connections,
            user_agent_override: rule.user_agent.clone().filter(|s| !s.trim().is_empty()),
            extra_headers: rule.headers.clone(),
            browser_like: rule.browser_like,
        });
        if let Some(conns) = rule.max_connections {
            spec.max_connections = spec.max_connections.min(conns.max(1));
        }
        if spec.proxy.is_none()
            && let Some(proxy) = rule.proxy.as_deref().map(str::trim).filter(|p| !p.is_empty())
        {
            spec.proxy = Some(ProxySpec {
                url: proxy.to_string(),
                username: None,
                password: None,
            });
        }
        if spec.network_adapter.is_none() {
            spec.network_adapter = rule.adapter.clone().filter(|a| !a.trim().is_empty());
        }
        spec.browser_like |= rule.browser_like;
    }
    if spec.auth.is_none()
        && let Some(login) = site_login_for(&prefs.site_logins, &spec.url)
    {
        let password = if login.has_password {
            secrets.and_then(|s| s.get(&login.secret_key())).unwrap_or_default()
        } else {
            String::new()
        };
        spec.auth = Some(DownloadAuthSpec {
            username: login.username.clone(),
            password,
        });
    }
    if spec.ftp_passive.is_none() {
        spec.ftp_passive = Some(prefs.network.ftp_passive);
    }
    spec.ignore_mtime_on_resume |= prefs.network.ignore_mtime_on_resume;
    spec.mark_origin = prefs.general.mark_of_the_web;
}

/// The network settings DownloadServer gets, with the manual proxy's password read from the keychain.
pub fn network_config_for_server(prefs: &DownloadPrefs, secrets: Option<&dyn SecretStore>) -> NetworkConfigSpec {
    let mut cfg = prefs.network.clone();
    if cfg.manual_proxy.username.as_deref().is_some_and(|u| !u.is_empty()) {
        cfg.manual_proxy.password = secrets.and_then(|s| s.get(MANUAL_PROXY_SECRET_KEY));
    }
    cfg
}

/// `<profile>/downloads/download-prefs.json`, or under `$ZENDIA_PROFILE_DIR` when that is set.
pub fn download_prefs_profile_path() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("ZENDIA_PROFILE_DIR")
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir).join("downloads").join("download-prefs.json"));
    }
    zendia_profile_dir().map(|dir| dir.join("downloads").join("download-prefs.json"))
}

/// Loads the preferences. A missing file gives the defaults; a damaged one is an error so it is not overwritten
/// silently.
pub fn load_download_prefs(path: &Path) -> Result<DownloadPrefs, String> {
    match fs::read(path) {
        Ok(bytes) => {
            let mut prefs: DownloadPrefs =
                serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            prefs.network.manual_proxy.password = None;
            prefs.version = DOWNLOAD_PREFS_VERSION;
            let max_id = prefs
                .site_rules
                .iter()
                .map(|r| r.id)
                .chain(prefs.site_logins.iter().map(|l| l.id))
                .max()
                .unwrap_or(0);
            prefs.next_id = prefs.next_id.max(max_id + 1);
            Ok(prefs)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(DownloadPrefs::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Saves atomically (`.tmp`, `fsync`, rename). The manual proxy's password is never written.
pub fn save_download_prefs(path: &Path, prefs: &DownloadPrefs) -> std::io::Result<()> {
    let mut clean = prefs.clone();
    clean.network.manual_proxy.password = None;
    clean.version = DOWNLOAD_PREFS_VERSION;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(&clean).map_err(std::io::Error::other)?;
    {
        let mut file = File::create(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemorySecrets(Mutex<HashMap<String, String>>);

    impl SecretStore for MemorySecrets {
        fn get(&self, key: &str) -> Option<String> {
            self.0.lock().unwrap().get(key).cloned()
        }
        fn set(&self, key: &str, _label: &str, value: &str) -> Result<(), String> {
            self.0.lock().unwrap().insert(key.to_string(), value.to_string());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<(), String> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
        fn location(&self) -> String {
            "memory".to_string()
        }
    }

    #[test]
    fn patterns_cover_hosts_subdomains_ports_and_urls() {
        assert!(pattern_matches("example.com", "https://example.com/a.zip"));
        assert!(pattern_matches("example.com", "https://dl.example.com/a.zip"));
        assert!(!pattern_matches("example.com", "https://badexample.com/a.zip"));
        assert!(pattern_matches("*.example.com", "https://cdn.example.com/x"));
        assert!(!pattern_matches("*.example.com", "https://example.com/x"));
        assert!(pattern_matches("EXAMPLE.com:8080", "http://example.com:8080/f"));
        assert!(!pattern_matches("example.com:8080", "http://example.com/f"));
        assert!(pattern_matches(
            "https://cdn.example.com/files/*",
            "https://cdn.example.com/files/a/b.iso"
        ));
        assert!(!pattern_matches(
            "https://cdn.example.com/files/*",
            "https://cdn.example.com/other/b.iso"
        ));
        assert!(pattern_matches("*", "ftp://anything/x"));
        assert!(pattern_matches("mirror*.example.org", "http://mirror3.example.org/x"));
        assert!(!pattern_matches("", "http://a/b"));
    }

    fn offer(url: &str, mime: Option<&str>, size: Option<u64>) -> CaptureOffer {
        CaptureOffer {
            url: url.to_string(),
            method: "GET".to_string(),
            filename: String::new(),
            mime_type: mime.map(str::to_string),
            total_size: size,
        }
    }

    #[test]
    fn capture_takes_files_and_leaves_viewable_types() {
        let rules = CaptureRules::default();
        assert_eq!(
            decide_capture(&rules, &offer("https://a.org/x.zip", None, None)),
            CaptureDecision::Take
        );
        assert_eq!(
            decide_capture(&rules, &offer("https://a.org/model.gguf", None, None)),
            CaptureDecision::Take
        );
        assert!(matches!(
            decide_capture(&rules, &offer("https://a.org/photo.jpg", None, None)),
            CaptureDecision::Leave(_)
        ));
        assert!(matches!(
            decide_capture(&rules, &offer("https://a.org/get?id=1", Some("application/pdf"), None)),
            CaptureDecision::Leave(_)
        ));
        let mut post = offer("https://a.org/x.zip", None, None);
        post.method = "POST".into();
        assert!(matches!(decide_capture(&rules, &post), CaptureDecision::Leave(_)));
        assert!(matches!(
            decide_capture(&rules, &offer("blob:https://a.org/1", None, None)),
            CaptureDecision::Leave(_)
        ));
    }

    #[test]
    fn capture_lists_sizes_sites_and_keys() {
        let rules = CaptureRules {
            always_extensions: vec![".pdf".into()],
            never_extensions: vec!["exe".into()],
            never_sites: vec!["intranet.example".into()],
            min_size_bytes: Some(1_000_000),
            ..CaptureRules::default()
        };
        assert_eq!(
            decide_capture(&rules, &offer("https://a.org/r.pdf", None, Some(10))),
            CaptureDecision::Take
        );
        assert!(matches!(
            decide_capture(&rules, &offer("https://a.org/setup.EXE", None, None)),
            CaptureDecision::Leave(_)
        ));
        assert!(matches!(
            decide_capture(&rules, &offer("https://files.intranet.example/a.zip", None, None)),
            CaptureDecision::Leave(_)
        ));
        assert!(matches!(
            decide_capture(&rules, &offer("https://a.org/small.zip", None, Some(500))),
            CaptureDecision::Leave(_)
        ));
        assert_eq!(
            decide_capture(&rules, &offer("https://a.org/big.zip", None, Some(5_000_000))),
            CaptureDecision::Take
        );

        let off = CaptureRules {
            enabled: false,
            ..CaptureRules::default()
        };
        assert!(matches!(
            decide_capture(&off, &offer("https://a.org/x.zip", None, None)),
            CaptureDecision::Leave(_)
        ));
        assert_eq!(CaptureRules::default().force_key.page_name(), Some("ctrl_alt"));
        assert_eq!(CaptureKey::None.page_name(), None);
    }

    #[test]
    fn spec_gets_the_most_specific_rule_and_the_login_secret() {
        let secrets = MemorySecrets::default();
        let mut prefs = DownloadPrefs {
            site_rules: vec![
                SiteRule {
                    id: 1,
                    pattern: "example.com".into(),
                    enabled: true,
                    max_connections: Some(4),
                    user_agent: Some("Generic/1".into()),
                    ..SiteRule::default()
                },
                SiteRule {
                    id: 2,
                    pattern: "dl.example.com".into(),
                    enabled: true,
                    max_connections: Some(2),
                    headers: vec![("X-Token".into(), "t".into())],
                    proxy: Some("socks5://127.0.0.1:9050".into()),
                    browser_like: true,
                    ..SiteRule::default()
                },
                SiteRule {
                    id: 3,
                    pattern: "*".into(),
                    enabled: false,
                    ..SiteRule::default()
                },
            ],
            ..DownloadPrefs::default()
        };
        let login = SiteLogin {
            id: 4,
            pattern: "example.com".into(),
            username: "me".into(),
            has_password: true,
        };
        secrets.set(&login.secret_key(), "x", "hunter2").unwrap();
        prefs.site_logins = vec![login];
        prefs.network.ftp_passive = false;

        let mut spec = DownloadSpec::new("https://dl.example.com/big.iso", "/tmp").with_max_connections(8);
        apply_to_spec(&prefs, &mut spec, Some(&secrets));
        assert_eq!(spec.max_connections, 2);
        let rules = spec.site_rules.as_ref().unwrap();
        assert_eq!(rules.extra_headers, vec![("X-Token".to_string(), "t".to_string())]);
        assert!(spec.browser_like);
        assert_eq!(spec.proxy.as_ref().unwrap().url, "socks5://127.0.0.1:9050");
        assert_eq!(spec.auth.as_ref().unwrap().password, "hunter2");
        assert_eq!(spec.ftp_passive, Some(false));

        let mut other = DownloadSpec::new("https://other.org/x", "/tmp");
        apply_to_spec(&prefs, &mut other, Some(&secrets));
        assert!(other.site_rules.is_none() && other.auth.is_none() && other.proxy.is_none());
    }

    #[test]
    fn store_round_trips_and_never_writes_the_proxy_password() {
        let dir = std::env::temp_dir().join(format!("zendia-prefs-{}", std::process::id()));
        let path = dir.join("download-prefs.json");
        let mut prefs = DownloadPrefs::default();
        prefs.network.manual_proxy.username = Some("u".into());
        prefs.network.manual_proxy.password = Some("must-not-be-saved".into());
        prefs.site_rules.push(SiteRule {
            id: 7,
            pattern: "a.org".into(),
            enabled: true,
            ..SiteRule::default()
        });
        save_download_prefs(&path, &prefs).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("must-not-be-saved"));
        let loaded = load_download_prefs(&path).unwrap();
        assert_eq!(loaded.site_rules.len(), 1);
        assert_eq!(loaded.next_id, 8);
        assert!(loaded.network.manual_proxy.password.is_none());
        assert_eq!(
            load_download_prefs(&dir.join("missing.json")).unwrap(),
            DownloadPrefs::default()
        );
        std::fs::write(&path, b"{ broken").unwrap();
        assert!(load_download_prefs(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);

        let secrets = MemorySecrets::default();
        secrets.set(MANUAL_PROXY_SECRET_KEY, "p", "pw").unwrap();
        let cfg = network_config_for_server(&prefs, Some(&secrets));
        assert_eq!(cfg.manual_proxy.password.as_deref(), Some("pw"));
    }
}
