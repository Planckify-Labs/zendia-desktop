/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Privacy & Security settings, Clear Recent History / Clear Browsing Data dialog state, HTTPS-Only Mode URL
//! upgrading, DNS over HTTPS / Ladybird DNS settings mapping, Clear on Exit rules, and system CA certificate
//! inspection.
//!
//! Texts, defaults, time ranges, and rules follow Firefox 160 (`preferences.ftl`, `sanitize.ftl`,
//! `sanitize_v2.xhtml`, `sanitizeDialog.js`, `Sanitizer.sys.mjs`, `privacy.js`, `doh-providers.json`) and the old
//! Zendia fork (`prefs/privatefox/privacy.yaml`: `privacy.globalprivacycontrol.enabled = true`).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// One hour in milliseconds (`Sanitizer.timeSpanMsMap.TIMESPAN_HOUR`).
pub const MS_PER_HOUR: i64 = 3_600_000;

/// Context in which the Clear Recent History / Clear Browsing Data dialog is opened (`sanitize_v2.xhtml`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClearDataDialogMode {
    /// Opened via Ctrl+Shift+Delete, App Menu → History → Clear Recent History…, or Settings → History → Clear History….
    #[default]
    ClearHistory,
    /// Opened via Settings → Privacy & Security → Cookies and Site Data → Clear Data….
    ClearSiteData,
    /// Opened via Settings → Privacy & Security → History → Clear history when Zendia closes → Settings….
    ClearOnShutdown,
}

impl ClearDataDialogMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClearHistory => "clear_history",
            Self::ClearSiteData => "clear_site_data",
            Self::ClearOnShutdown => "clear_on_shutdown",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "clear_history" | "history" | "cpd" | "recent" => Some(Self::ClearHistory),
            "clear_site_data" | "site_data" | "cookies" => Some(Self::ClearSiteData),
            "clear_on_shutdown" | "shutdown" | "on_exit" | "on_close" => Some(Self::ClearOnShutdown),
            _ => None,
        }
    }

    /// Dialog window title matching `sanitize.ftl`.
    pub fn title(self) -> &'static str {
        match self {
            Self::ClearHistory => "Clear Recent History",
            Self::ClearSiteData => "Clear browsing data and cookies",
            Self::ClearOnShutdown => "Settings for Clearing History",
        }
    }

    /// Primary button label matching `sanitize.ftl` and `clearSiteData.ftl`.
    pub fn accept_label(self) -> &'static str {
        match self {
            Self::ClearHistory => "Clear Now",
            Self::ClearSiteData => "Clear",
            Self::ClearOnShutdown => "Save Changes",
        }
    }
}

/// Time range choices of Firefox 160's Clear Recent History dialog (`privacy.sanitize.timeSpan`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClearTimeSpan {
    /// `TIMESPAN_HOUR = 1` (Firefox default).
    #[default]
    LastHour,
    /// `TIMESPAN_2HOURS = 2`.
    Last2Hours,
    /// `TIMESPAN_4HOURS = 3`.
    Last4Hours,
    /// `TIMESPAN_TODAY = 4` (since local midnight 00:00).
    Today,
    /// `TIMESPAN_EVERYTHING = 0`.
    Everything,
}

impl ClearTimeSpan {
    /// Display order matching `sanitize_v2.xhtml`.
    pub const ALL: &'static [Self] = &[
        Self::LastHour,
        Self::Last2Hours,
        Self::Last4Hours,
        Self::Today,
        Self::Everything,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LastHour => "last_hour",
            Self::Last2Hours => "last_2_hours",
            Self::Last4Hours => "last_4_hours",
            Self::Today => "today",
            Self::Everything => "everything",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "1" | "last_hour" | "hour" | "1h" => Some(Self::LastHour),
            "2" | "last_2_hours" | "2hours" | "2h" => Some(Self::Last2Hours),
            "3" | "last_4_hours" | "4hours" | "4h" => Some(Self::Last4Hours),
            "4" | "today" | "since_midnight" => Some(Self::Today),
            "0" | "everything" | "all" => Some(Self::Everything),
            _ => None,
        }
    }

    /// Label matching `sanitize.ftl` (`clear-time-duration-value-*`).
    pub fn label(self) -> &'static str {
        match self {
            Self::LastHour => "Last hour",
            Self::Last2Hours => "Last two hours",
            Self::Last4Hours => "Last four hours",
            Self::Today => "Today",
            Self::Everything => "Everything",
        }
    }

    /// Earliest Unix timestamp in milliseconds to clear, or `None` for [`Self::Everything`].
    pub fn since_unix_ms(self, now_ms: i64) -> Option<i64> {
        match self {
            Self::LastHour => Some(now_ms.saturating_sub(MS_PER_HOUR)),
            Self::Last2Hours => Some(now_ms.saturating_sub(2 * MS_PER_HOUR)),
            Self::Last4Hours => Some(now_ms.saturating_sub(4 * MS_PER_HOUR)),
            Self::Today => Some(local_midnight_unix_ms(now_ms)),
            Self::Everything => None,
        }
    }

    /// Earliest Unix timestamp in seconds to clear, or `None` for [`Self::Everything`].
    pub fn since_unix_secs(self, now_secs: u64) -> Option<u64> {
        self.since_unix_ms((now_secs as i64).saturating_mul(1000))
            .map(|ms| ms.max(0) as u64 / 1000)
    }
}

/// Computes local midnight (00:00:00) for the local calendar day of `now_ms`, falling back to UTC midnight.
pub fn local_midnight_unix_ms(now_ms: i64) -> i64 {
    let now_secs = now_ms.div_euclid(1000);
    #[cfg(unix)]
    {
        if let Some(midnight_secs) = unix_local_midnight_secs(now_secs) {
            return midnight_secs.saturating_mul(1000);
        }
    }
    #[cfg(target_os = "windows")]
    {
        let offset = local_utc_offset_secs();
        let local_secs = now_secs.saturating_add(offset);
        let local_midnight = local_secs.div_euclid(86_400).saturating_mul(86_400);
        return local_midnight.saturating_sub(offset).saturating_mul(1000);
    }
    #[cfg(not(target_os = "windows"))]
    now_secs.div_euclid(86_400).saturating_mul(86_400).saturating_mul(1000)
}

#[cfg(unix)]
fn unix_local_midnight_secs(now_secs: i64) -> Option<i64> {
    #[repr(C)]
    struct Tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
        tm_gmtoff: isize,
        tm_zone: *const std::ffi::c_char,
    }
    unsafe extern "C" {
        fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
        fn mktime(tm: *mut Tm) -> i64;
    }
    let mut tm = Tm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: -1,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
    };
    // SAFETY: `localtime_r` writes into our stack `Tm` and `mktime` reads/normalizes it without holding pointers.
    unsafe {
        if localtime_r(&now_secs, &mut tm).is_null() {
            return None;
        }
        tm.tm_hour = 0;
        tm.tm_min = 0;
        tm.tm_sec = 0;
        tm.tm_isdst = -1;
        let midnight = mktime(&mut tm);
        if midnight == -1 { None } else { Some(midnight) }
    }
}

/// How far local time is ahead of UTC now, in seconds (0 where it cannot be read).
pub fn local_utc_offset_secs() -> i64 {
    #[cfg(unix)]
    {
        #[repr(C)]
        struct Tm {
            tm_sec: i32,
            tm_min: i32,
            tm_hour: i32,
            tm_mday: i32,
            tm_mon: i32,
            tm_year: i32,
            tm_wday: i32,
            tm_yday: i32,
            tm_isdst: i32,
            tm_gmtoff: isize,
            tm_zone: *const std::ffi::c_char,
        }
        unsafe extern "C" {
            fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let mut tm = Tm {
            tm_sec: 0,
            tm_min: 0,
            tm_hour: 0,
            tm_mday: 0,
            tm_mon: 0,
            tm_year: 0,
            tm_wday: 0,
            tm_yday: 0,
            tm_isdst: 0,
            tm_gmtoff: 0,
            tm_zone: std::ptr::null(),
        };
        // SAFETY: `localtime_r` writes into our stack `Tm` and keeps no pointer to it.
        if !unsafe { localtime_r(&now, &mut tm) }.is_null() {
            return tm.tm_gmtoff as i64;
        }
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
        const TIME_ZONE_ID_STANDARD: u32 = 1;
        const TIME_ZONE_ID_DAYLIGHT: u32 = 2;
        let mut tzi: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
        let mode = unsafe { GetTimeZoneInformation(&mut tzi) };
        let bias_mins = match mode {
            TIME_ZONE_ID_DAYLIGHT => i64::from(tzi.Bias) + i64::from(tzi.DaylightBias),
            TIME_ZONE_ID_STANDARD => i64::from(tzi.Bias) + i64::from(tzi.StandardBias),
            _ => i64::from(tzi.Bias),
        };
        // Windows `Bias` satisfies UTC = local + Bias, so local - UTC = -Bias.
        return -bias_mins * 60;
    }
    #[cfg(not(target_os = "windows"))]
    0
}

/// Which categories are selected in the Clear Recent History / Clear Data / Clear on Shutdown dialogs.
///
/// Field names and defaults match Firefox 160's `sanitize_v2.xhtml` (`privacy.clearHistory.*`,
/// `privacy.clearSiteData.*`, `privacy.clearOnShutdown_v2.*` in `firefox.js`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct ClearDataSelection {
    /// Browsing & download history (and closed tabs/windows + session history).
    pub browsing_history_and_downloads: bool,
    /// Cookies and site data (localStorage, sessionStorage, HSTS).
    pub cookies_and_storage: bool,
    /// Temporary cached files and pages.
    pub cache: bool,
    /// Saved form info (form history).
    pub form_data: bool,
    /// Site settings (per-site permissions and content blocker exceptions).
    pub site_settings: bool,
}

impl Default for ClearDataSelection {
    fn default() -> Self {
        Self::clear_history_defaults()
    }
}

impl ClearDataSelection {
    /// Firefox 160 `privacy.clearHistory.*` defaults (`firefox.js:417-421`).
    pub const fn clear_history_defaults() -> Self {
        Self {
            browsing_history_and_downloads: true,
            cookies_and_storage: true,
            cache: true,
            form_data: false,
            site_settings: false,
        }
    }

    /// Firefox 160 `privacy.clearSiteData.*` defaults (`firefox.js:423-427`).
    pub const fn clear_site_data_defaults() -> Self {
        Self {
            browsing_history_and_downloads: false,
            cookies_and_storage: true,
            cache: true,
            form_data: false,
            site_settings: false,
        }
    }

    /// Firefox 160 `privacy.clearOnShutdown_v2.*` defaults (`firefox.js:401-405`).
    pub const fn clear_on_shutdown_defaults() -> Self {
        Self {
            browsing_history_and_downloads: true,
            cookies_and_storage: true,
            cache: true,
            form_data: false,
            site_settings: false,
        }
    }

    pub const fn any_selected(self) -> bool {
        self.browsing_history_and_downloads
            || self.cookies_and_storage
            || self.cache
            || self.form_data
            || self.site_settings
    }

    pub const fn all_selected(self) -> bool {
        self.browsing_history_and_downloads
            && self.cookies_and_storage
            && self.cache
            && self.form_data
            && self.site_settings
    }

    /// Whether any engine-managed storage category is selected (`zendia_clear_browsing_data`).
    pub const fn touches_engine(self) -> bool {
        self.browsing_history_and_downloads || self.cookies_and_storage || self.cache
    }

    /// Builds the JSON payload expected by Hub's `zendia_clear_browsing_data(request_id, options_json)`.
    pub fn to_engine_options_json(self, since_ms: Option<i64>) -> serde_json::Value {
        let mut obj = serde_json::Map::new();
        if let Some(since) = since_ms.filter(|ms| *ms > 0) {
            obj.insert("since".to_string(), serde_json::Value::from(since));
        }
        obj.insert("cachedFiles".to_string(), serde_json::Value::from(self.cache));
        obj.insert(
            "history".to_string(),
            serde_json::Value::from(self.browsing_history_and_downloads),
        );
        obj.insert(
            "downloadHistory".to_string(),
            serde_json::Value::from(self.browsing_history_and_downloads),
        );
        obj.insert(
            "siteData".to_string(),
            serde_json::Value::from(self.cookies_and_storage),
        );
        serde_json::Value::Object(obj)
    }
}

/// Checkbox item identifier in the Clear Recent History / Clear Data dialogs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClearDataItem {
    BrowsingHistoryAndDownloads,
    CookiesAndStorage,
    Cache,
    FormData,
    SiteSettings,
}

impl ClearDataItem {
    pub const ALL: &'static [Self] = &[
        Self::BrowsingHistoryAndDownloads,
        Self::CookiesAndStorage,
        Self::Cache,
        Self::FormData,
        Self::SiteSettings,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::BrowsingHistoryAndDownloads => "browsing_history_and_downloads",
            Self::CookiesAndStorage => "cookies_and_storage",
            Self::Cache => "cache",
            Self::FormData => "form_data",
            Self::SiteSettings => "site_settings",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "browsing_history_and_downloads" | "browsinghistoryanddownloads" | "history" => {
                Some(Self::BrowsingHistoryAndDownloads)
            }
            "cookies_and_storage" | "cookiesandstorage" | "cookies" | "site_data" => Some(Self::CookiesAndStorage),
            "cache" | "cached_files" => Some(Self::Cache),
            "form_data" | "formdata" | "form_history" => Some(Self::FormData),
            "site_settings" | "sitesettings" | "permissions" => Some(Self::SiteSettings),
            _ => None,
        }
    }

    pub fn is_checked(self, selection: ClearDataSelection) -> bool {
        match self {
            Self::BrowsingHistoryAndDownloads => selection.browsing_history_and_downloads,
            Self::CookiesAndStorage => selection.cookies_and_storage,
            Self::Cache => selection.cache,
            Self::FormData => selection.form_data,
            Self::SiteSettings => selection.site_settings,
        }
    }

    pub fn set_checked(self, selection: &mut ClearDataSelection, checked: bool) {
        match self {
            Self::BrowsingHistoryAndDownloads => selection.browsing_history_and_downloads = checked,
            Self::CookiesAndStorage => selection.cookies_and_storage = checked,
            Self::Cache => selection.cache = checked,
            Self::FormData => selection.form_data = checked,
            Self::SiteSettings => selection.site_settings = checked,
        }
    }
}

/// Sizes returned by Hub's `zendia_browsing_data_estimated` (`SettingsUI::estimate_browsing_data_sizes`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowsingDataSizes {
    pub cache_size_since: u64,
    pub total_cache_size: u64,
    pub site_data_size_since: u64,
    pub total_site_data_size: u64,
}

impl BrowsingDataSizes {
    pub fn from_engine_json(raw: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(raw).ok()?;
        let obj = value.as_object()?;
        Some(Self {
            cache_size_since: obj.get("cacheSizeSinceRequestedTime")?.as_u64()?,
            total_cache_size: obj.get("totalCacheSize")?.as_u64()?,
            site_data_size_since: obj.get("siteDataSizeSinceRequestedTime")?.as_u64()?,
            total_site_data_size: obj.get("totalSiteDataSize")?.as_u64()?,
        })
    }

    pub const fn total_disk_bytes(self) -> u64 {
        self.total_cache_size.saturating_add(self.total_site_data_size)
    }
}

/// Formats a byte count cleanly for the Clear Recent History dialog and Settings → Cookies and Site Data.
pub fn format_data_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if bytes == 0 {
        "0 bytes".to_string()
    } else if bytes == 1 {
        "1 byte".to_string()
    } else if b < KB {
        format!("{bytes} bytes")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

/// Live state of the Clear Recent History / Clear Data / Clear on Shutdown modal dialog.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClearDataDialogState {
    pub open: bool,
    /// `true` when opened from a button inside Settings so the dialog mounts over the Settings window.
    pub opened_from_settings: bool,
    pub mode: ClearDataDialogMode,
    pub time_span: ClearTimeSpan,
    pub selection: ClearDataSelection,
    pub estimating: bool,
    pub estimate_request_id: Option<u64>,
    pub sizes: Option<BrowsingDataSizes>,
    pub clearing: bool,
    pub clear_request_id: Option<u64>,
    pub last_error: Option<String>,
}

impl ClearDataDialogState {
    /// Warning headline shown when `Everything` is selected (`sanitize.ftl` `sanitize-everything-warning` / `sanitize-selected-warning`).
    pub fn warning_headline(&self) -> Option<&'static str> {
        if self.mode == ClearDataDialogMode::ClearOnShutdown || self.time_span != ClearTimeSpan::Everything {
            return None;
        }
        if self.selection.all_selected() {
            Some("All history will be cleared.")
        } else {
            Some("All selected items will be cleared.")
        }
    }

    pub fn accept_button_label(&self) -> &'static str {
        if self.clearing {
            "Clearing"
        } else {
            self.mode.accept_label()
        }
    }

    pub fn accept_enabled(&self) -> bool {
        if self.clearing {
            return false;
        }
        if self.mode == ClearDataDialogMode::ClearOnShutdown {
            true
        } else {
            self.selection.any_selected()
        }
    }
}

/// History retention mode in Settings → Privacy & Security → History (`preferences.ftl` `history-remember-option-*`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryMode {
    #[default]
    Remember,
    NeverRemember,
    Custom,
}

impl HistoryMode {
    pub const ALL: &'static [Self] = &[Self::Remember, Self::NeverRemember, Self::Custom];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Remember => "remember",
            Self::NeverRemember => "never",
            Self::Custom => "custom",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "remember" | "all" => Some(Self::Remember),
            "never" | "never_remember" | "dontremember" => Some(Self::NeverRemember),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Remember => "Remember history",
            Self::NeverRemember => "Never remember history",
            Self::Custom => "Use custom settings for history",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Remember => "Zendia will remember your browsing, download, form, and search history.",
            Self::NeverRemember => {
                "Zendia will use the same settings as private browsing, and will not remember any history as you browse the Web."
            }
            Self::Custom => "Zendia will use custom settings for your browsing, download, form and search history.",
        }
    }
}

/// Per-site cookie & site data exception (`Manage Exceptions…` under Cookies and Site Data).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CookieExceptionPolicy {
    /// Keep this site's cookies and site data even when "Delete cookies and site data when Zendia is closed" is on.
    #[default]
    Allow,
    /// Block / clear cookies and site data for this site.
    Block,
}

impl CookieExceptionPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Block => "block",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "allow" | "keep" | "allow_always" => Some(Self::Allow),
            "block" | "deny" => Some(Self::Block),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Allow => "Allow",
            Self::Block => "Block",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CookieException {
    /// Normalized lowercase host (e.g. `example.com`).
    pub host: String,
    pub policy: CookieExceptionPolicy,
}

/// HTTPS-Only Mode setting (`dom.security.https_only_mode`, `dom.security.https_only_mode_pbm`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpsOnlyMode {
    AllWindows,
    PrivateOnly,
    #[default]
    Off,
}

impl HttpsOnlyMode {
    pub const ALL: &'static [Self] = &[Self::AllWindows, Self::PrivateOnly, Self::Off];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::AllWindows => "all_windows",
            Self::PrivateOnly => "private_only",
            Self::Off => "off",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "all" | "all_windows" | "enabled" | "on" => Some(Self::AllWindows),
            "private" | "private_only" | "pbm" => Some(Self::PrivateOnly),
            "off" | "disabled" | "none" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::AllWindows => "Enable HTTPS-Only Mode in all windows",
            Self::PrivateOnly => "Enable HTTPS-Only Mode in private windows only",
            Self::Off => "Don\u{2019}t enable HTTPS-Only Mode",
        }
    }
}

/// Normalizes a user-entered website address or URL into a lowercase host for exception lists.
pub fn normalize_site_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_scheme = trimmed.split_once("://").map(|(_, rest)| rest).unwrap_or(trimmed);
    let authority = without_scheme.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next().unwrap_or_default()
    } else {
        host_port.split(':').next().unwrap_or_default()
    };
    let normalized = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if normalized.is_empty()
        || normalized
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return None;
    }
    Some(normalized)
}

/// Whether `host` matches `exception` (exact host or subdomain of `exception`).
pub fn host_matches_exception(host: &str, exception: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let exc = exception.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || exc.is_empty() {
        return false;
    }
    host == exc || host.ends_with(&format!(".{exc}"))
}

/// Whether `host` is a loopback or link-local host that Firefox's HTTPS-Only Mode leaves on `http://`.
pub fn is_local_https_only_bypass(host: &str) -> bool {
    let lower = host.trim().trim_end_matches('.').to_ascii_lowercase();
    lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower == "127.0.0.1"
        || lower.starts_with("127.")
        || lower == "::1"
        || lower == "0.0.0.0"
}

/// Upgrades a top-level `http://` URL to `https://` when HTTPS-Only Mode applies and the host is neither local nor
/// excepted. Returns `None` when the URL should be left unchanged.
///
/// Covers browser-initiated top-level navigations controlled by Zendia (address bar, new tabs, bookmarks, history).
/// In-page links, HTTP redirects, subresources, and fallback interstitials require engine-level support.
pub fn maybe_upgrade_https_only_url(
    url: &str,
    mode: HttpsOnlyMode,
    is_private: bool,
    exceptions: &[String],
) -> Option<String> {
    let active = match mode {
        HttpsOnlyMode::AllWindows => true,
        HttpsOnlyMode::PrivateOnly => is_private,
        HttpsOnlyMode::Off => false,
    };
    if !active {
        return None;
    }
    let rest = url
        .get(..7)
        .filter(|prefix| prefix.eq_ignore_ascii_case("http://"))
        .map(|_| &url[7..])?;
    let host = normalize_site_host(url)?;
    if is_local_https_only_bypass(&host) {
        return None;
    }
    if exceptions.iter().any(|exc| host_matches_exception(&host, exc)) {
        return None;
    }
    Some(format!("https://{rest}"))
}

/// Firefox 160's DNS over HTTPS protection levels (`network.trr.mode`: 0, 2, 3, 5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DohMode {
    /// Default Protection (`network.trr.mode = 0`).
    #[default]
    Default,
    /// Increased Protection (`network.trr.mode = 2`): use selected encrypted DNS provider.
    Increased,
    /// Max Protection (`network.trr.mode = 3`): always use selected encrypted DNS provider.
    Max,
    /// Off (`network.trr.mode = 5`): use system DNS resolver.
    Off,
}

impl DohMode {
    pub const ALL: &'static [Self] = &[Self::Default, Self::Increased, Self::Max, Self::Off];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Increased => "increased",
            Self::Max => "max",
            Self::Off => "off",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "0" | "default" | "default_protection" => Some(Self::Default),
            "2" | "increased" | "increased_protection" | "enabled" => Some(Self::Increased),
            "3" | "max" | "max_protection" | "strict" => Some(Self::Max),
            "5" | "off" | "disabled" => Some(Self::Off),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default Protection",
            Self::Increased => "Increased Protection",
            Self::Max => "Max Protection",
            Self::Off => "Off",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Default => "Zendia decides when to use secure DNS to protect your privacy.",
            Self::Increased => "You control when to use secure DNS and choose your provider.",
            Self::Max => {
                "Zendia will always use secure DNS. You\u{2019}ll see a security risk warning before we use your system DNS."
            }
            Self::Off => "Use your default DNS resolver",
        }
    }

    pub const fn uses_provider_picker(self) -> bool {
        matches!(self, Self::Increased | Self::Max)
    }
}

/// Built-in secure DNS providers matching Firefox 160 (`doh-providers.json`) plus Custom.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DohProvider {
    #[default]
    Cloudflare,
    NextDns,
    Quad9,
    Custom,
}

impl DohProvider {
    pub const ALL: &'static [Self] = &[Self::Cloudflare, Self::NextDns, Self::Quad9, Self::Custom];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cloudflare => "cloudflare",
            Self::NextDns => "nextdns",
            Self::Quad9 => "quad9",
            Self::Custom => "custom",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "cloudflare" | "cloudflare_global" | "1.1.1.1" | "1dot1dot1dot1.cloudflare-dns.com" => {
                Some(Self::Cloudflare)
            }
            "nextdns" | "nextdns_global" | "dns.nextdns.io" => Some(Self::NextDns),
            "quad9" | "9.9.9.9" | "dns.quad9.net" => Some(Self::Quad9),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cloudflare => "Cloudflare (Default)",
            Self::NextDns => "NextDNS",
            Self::Quad9 => "Quad9",
            Self::Custom => "Custom",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Cloudflare => "Cloudflare",
            Self::NextDns => "NextDNS",
            Self::Quad9 => "Quad9",
            Self::Custom => "Custom",
        }
    }

    /// Firefox DoH template URI from `doh-providers.json`.
    pub fn doh_uri(self) -> &'static str {
        match self {
            Self::Cloudflare => "https://mozilla.cloudflare-dns.com/dns-query",
            Self::NextDns => "https://firefox.dns.nextdns.io/",
            Self::Quad9 => "https://dns.quad9.net/dns-query",
            Self::Custom => "",
        }
    }

    /// Ladybird engine DNS-over-TLS host and port for this provider (`DNSOverTLS`, port 853).
    pub fn engine_dot_endpoint(self) -> Option<(&'static str, u16)> {
        match self {
            Self::Cloudflare => Some(("1.1.1.1", 853)),
            Self::NextDns => Some(("dns.nextdns.io", 853)),
            Self::Quad9 => Some(("9.9.9.9", 853)),
            Self::Custom => None,
        }
    }

    /// Recognizes a built-in provider from an engine DNS server address.
    pub fn from_engine_server(server: &str) -> Self {
        let lower = server.trim().to_ascii_lowercase();
        match lower.as_str() {
            "1.1.1.1" | "1.0.0.1" | "one.one.one.one" | "cloudflare-dns.com" | "mozilla.cloudflare-dns.com" => {
                Self::Cloudflare
            }
            "dns.nextdns.io" | "firefox.dns.nextdns.io" => Self::NextDns,
            "9.9.9.9" | "149.112.112.112" | "dns.quad9.net" => Self::Quad9,
            _ => Self::Custom,
        }
    }
}

/// Transport type supported by Ladybird's engine (`Libraries/LibWebView/Settings.cpp` `parse_dns_settings`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineDnsType {
    #[default]
    Tls,
    Udp,
}

impl EngineDnsType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tls => "tls",
            Self::Udp => "udp",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "tls" | "dot" => Some(Self::Tls),
            "udp" => Some(Self::Udp),
            _ => None,
        }
    }

    pub const fn default_port(self) -> u16 {
        match self {
            Self::Tls => 853,
            Self::Udp => 53,
        }
    }
}

/// Engine DNS configuration mirrored from and sent to Ladybird's `dnsSettings` JSON.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineDnsSettings {
    /// `true` when `mode == "custom"`, `false` when `mode == "system"`.
    pub custom: bool,
    pub server: String,
    pub port: u16,
    pub dns_type: EngineDnsType,
    pub dnssec: bool,
    pub forcibly_enabled: bool,
    pub proxy_server: Option<String>,
    pub proxy_resolves_all_hostnames: bool,
}

impl EngineDnsSettings {
    pub fn system() -> Self {
        Self::default()
    }

    /// Parses Ladybird's `dnsSettings` object (`Libraries/LibWebView/Settings.cpp:1004`).
    pub fn from_engine_json(value: &serde_json::Value) -> Self {
        let Some(obj) = value.as_object() else {
            return Self::system();
        };
        let mode = obj.get("mode").and_then(serde_json::Value::as_str).unwrap_or("system");
        let proxy = obj.get("proxy").and_then(serde_json::Value::as_object);
        let proxy_server = proxy
            .and_then(|p| p.get("server"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        let proxy_resolves_all_hostnames = proxy
            .and_then(|p| p.get("resolvesAllHostnames"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);

        if mode == "custom" {
            let dns_type = obj
                .get("type")
                .and_then(serde_json::Value::as_str)
                .and_then(EngineDnsType::parse)
                .unwrap_or(EngineDnsType::Tls);
            let server = obj
                .get("server")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            let port = obj
                .get("port")
                .and_then(serde_json::Value::as_u64)
                .and_then(|p| u16::try_from(p).ok())
                .unwrap_or_else(|| dns_type.default_port());
            let dnssec = obj.get("dnssec").and_then(serde_json::Value::as_bool).unwrap_or(false);
            let forcibly_enabled = obj
                .get("forciblyEnabled")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            Self {
                custom: true,
                server,
                port,
                dns_type,
                dnssec,
                forcibly_enabled,
                proxy_server,
                proxy_resolves_all_hostnames,
            }
        } else {
            Self {
                custom: false,
                server: String::new(),
                port: 0,
                dns_type: EngineDnsType::Tls,
                dnssec: false,
                forcibly_enabled: false,
                proxy_server,
                proxy_resolves_all_hostnames,
            }
        }
    }

    /// Serializes to the JSON object accepted by `zendia_set_engine_setting("dnsSettings", ...)`.
    pub fn to_engine_json(&self) -> serde_json::Value {
        if !self.custom || self.server.trim().is_empty() {
            return serde_json::json!({ "mode": "system" });
        }
        let port = if self.port == 0 {
            self.dns_type.default_port()
        } else {
            self.port
        };
        serde_json::json!({
            "mode": "custom",
            "type": self.dns_type.as_str(),
            "server": self.server.trim(),
            "port": port,
            "dnssec": self.dnssec,
        })
    }
}

/// Parses a custom DNS provider input (either an `https://...` DoH URI, `host:port`, `[ipv6]:port`, or bare host/IP)
/// into `(server, port)` suitable for Ladybird's `dnsSettings`.
pub fn parse_custom_dns_endpoint(raw: &str, default_port: u16) -> Result<(String, u16), &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Invalid URL");
    }
    let after_scheme = if let Some((scheme, rest)) = trimmed.split_once("://") {
        if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("tls") {
            return Err("Invalid URL");
        }
        rest
    } else {
        trimmed
    };
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return Err("Invalid URL");
    }
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = rest.split_once(']') else {
            return Err("Invalid URL");
        };
        let port = if let Some(port_str) = tail.strip_prefix(':') {
            port_str.parse::<u16>().ok().filter(|p| *p > 0).ok_or("Invalid URL")?
        } else if tail.is_empty() {
            default_port
        } else {
            return Err("Invalid URL");
        };
        (ipv6, port)
    } else if authority.matches(':').count() == 1 {
        let (h, p) = authority.split_once(':').unwrap();
        let port = p.parse::<u16>().ok().filter(|p| *p > 0).ok_or("Invalid URL")?;
        (h, port)
    } else if authority.matches(':').count() > 1 {
        // Bare IPv6 literal without brackets.
        (authority, default_port)
    } else {
        (authority, default_port)
    };
    let host = host.trim().trim_end_matches('.');
    if host.is_empty()
        || host
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control() || b == b'/' || b == b'\\')
    {
        return Err("Invalid URL");
    }
    Ok((host.to_string(), port))
}

/// Maps Firefox's DoH mode + provider selection onto Ladybird's engine `dnsSettings`.
pub fn engine_dns_for_doh(
    mode: DohMode,
    provider: DohProvider,
    custom_uri: &str,
    dns_type: EngineDnsType,
    dnssec: bool,
) -> Result<EngineDnsSettings, &'static str> {
    match mode {
        DohMode::Default | DohMode::Off => Ok(EngineDnsSettings::system()),
        DohMode::Increased | DohMode::Max => match provider {
            DohProvider::Cloudflare | DohProvider::NextDns | DohProvider::Quad9 => {
                let (server, port) = provider.engine_dot_endpoint().unwrap();
                Ok(EngineDnsSettings {
                    custom: true,
                    server: server.to_string(),
                    port,
                    dns_type: EngineDnsType::Tls,
                    dnssec,
                    forcibly_enabled: false,
                    proxy_server: None,
                    proxy_resolves_all_hostnames: false,
                })
            }
            DohProvider::Custom => {
                let (server, port) = parse_custom_dns_endpoint(custom_uri, dns_type.default_port())?;
                Ok(EngineDnsSettings {
                    custom: true,
                    server,
                    port,
                    dns_type,
                    dnssec,
                    forcibly_enabled: false,
                    proxy_server: None,
                    proxy_resolves_all_hostnames: false,
                })
            }
        },
    }
}

/// Snapshot of engine-owned privacy settings parsed from `zendia_engine_settings` / `SettingsChanged`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EnginePrivacySnapshot {
    pub global_privacy_control: bool,
    pub content_blocker_enabled: bool,
    pub content_blocker_disabled_sites: Vec<String>,
    pub dns: EngineDnsSettings,
}

impl EnginePrivacySnapshot {
    pub fn from_engine_settings_json(raw: &[u8]) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_slice(raw).ok()?;
        let obj = value.as_object()?;
        let global_privacy_control = obj
            .get("globalPrivacyControl")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let cb = obj.get("contentBlockers").and_then(serde_json::Value::as_object);
        let content_blocker_enabled = cb
            .and_then(|c| c.get("enabled"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let mut content_blocker_disabled_sites: Vec<String> = cb
            .and_then(|c| c.get("disabledSites"))
            .and_then(serde_json::Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        content_blocker_disabled_sites.sort();
        content_blocker_disabled_sites.dedup();
        let dns = obj
            .get("dnsSettings")
            .map(EngineDnsSettings::from_engine_json)
            .unwrap_or_default();
        Some(Self {
            global_privacy_control,
            content_blocker_enabled,
            content_blocker_disabled_sites,
            dns,
        })
    }
}

/// Summary of one root CA certificate from the OS trust store (for Settings → Privacy & Security → Certificates).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertificateSummary {
    pub name: String,
    pub organization: String,
    pub not_after: String,
}

/// Live Privacy & Security runtime state carried on [`crate::model::BrowserModel`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrivacyRuntimeState {
    pub engine_loaded: bool,
    pub global_privacy_control: bool,
    pub content_blocker_enabled: bool,
    pub content_blocker_disabled_sites: Vec<String>,
    pub dns: EngineDnsSettings,
    pub total_sizes: Option<BrowsingDataSizes>,
    pub estimating_total: bool,
    pub total_estimate_request_id: Option<u64>,
    pub clear_dialog: ClearDataDialogState,
    pub certificates_open: bool,
    pub certificates_loaded: bool,
    pub certificates_source: String,
    pub certificates: Vec<CertificateSummary>,
    pub doh_error: Option<String>,
}

/// Pending shutdown sanitization persisted to `<profile>/pending_clear_on_exit.json` (Firefox's
/// `privacy.sanitize.pending`), so if shutdown is interrupted before the engine answers, the next startup retries it.
pub const PENDING_CLEAR_ON_EXIT_FILE: &str = "pending_clear_on_exit.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingClearOnExit {
    pub selection: ClearDataSelection,
    pub honor_cookie_exceptions: bool,
    #[serde(default)]
    pub cookie_exempt_hosts: Vec<String>,
}

pub fn pending_clear_on_exit_path() -> Option<PathBuf> {
    crate::profiles::active_profile_file(PENDING_CLEAR_ON_EXIT_FILE)
}

pub fn save_pending_clear_on_exit(path: &Path, pending: &PendingClearOnExit) {
    if let Ok(bytes) = serde_json::to_vec_pretty(pending) {
        let _ = crate::passwords::write_private(path, &bytes);
    }
}

pub fn take_pending_clear_on_exit(path: &Path) -> Option<PendingClearOnExit> {
    let bytes = std::fs::read(path).ok()?;
    let _ = std::fs::remove_file(path);
    serde_json::from_slice(&bytes).ok()
}

pub fn remove_pending_clear_on_exit(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// Reads trusted root CA summaries from the Linux system certificate bundle used by TLS libraries.
pub fn load_system_certificates() -> (String, Vec<CertificateSummary>) {
    const CANDIDATES: &[&str] = &[
        "/etc/ssl/certs/ca-certificates.crt",
        "/etc/pki/tls/certs/ca-bundle.crt",
        "/etc/ssl/ca-bundle.pem",
        "/etc/ssl/cert.pem",
    ];
    for candidate in CANDIDATES {
        if let Ok(contents) = std::fs::read_to_string(candidate) {
            let mut certs = parse_pem_bundle_summaries(&contents);
            if !certs.is_empty() {
                certs.sort_by_key(|cert| cert.name.to_ascii_lowercase());
                certs.dedup_by(|a, b| a.name == b.name && a.organization == b.organization);
                return ((*candidate).to_string(), certs);
            }
        }
    }
    (String::new(), Vec::new())
}

/// Parses PEM-encoded X.509 certificates from a bundle into display summaries (Subject CN/O and NotAfter).
pub fn parse_pem_bundle_summaries(pem: &str) -> Vec<CertificateSummary> {
    let mut out = Vec::new();
    let mut in_cert = false;
    let mut b64 = String::new();
    for line in pem.lines() {
        let trimmed = line.trim();
        if trimmed == "-----BEGIN CERTIFICATE-----" {
            in_cert = true;
            b64.clear();
        } else if trimmed == "-----END CERTIFICATE-----" {
            if in_cert
                && let Some(der) = decode_base64(&b64)
                && let Some(summary) = parse_x509_der_summary(&der)
            {
                out.push(summary);
            }
            in_cert = false;
            b64.clear();
        } else if in_cert {
            b64.push_str(trimmed);
        }
    }
    out
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for byte in input.bytes() {
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn read_der_tlv(data: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let &tag = data.first()?;
    let &len_byte = data.get(1)?;
    let (len, header_len) = if len_byte & 0x80 == 0 {
        (usize::from(len_byte), 2)
    } else {
        let count = usize::from(len_byte & 0x7f);
        if count == 0 || count > 4 || data.len() < 2 + count {
            return None;
        }
        let mut len = 0usize;
        for &b in &data[2..2 + count] {
            len = (len << 8) | usize::from(b);
        }
        (len, 2 + count)
    };
    let end = header_len.checked_add(len)?;
    if end > data.len() {
        return None;
    }
    Some((tag, &data[header_len..end], &data[end..]))
}

/// Extracts Subject CN/O and Validity NotAfter from a DER-encoded X.509 Certificate.
fn parse_x509_der_summary(der: &[u8]) -> Option<CertificateSummary> {
    let (tag, cert_seq, _) = read_der_tlv(der)?;
    if tag != 0x30 {
        return None;
    }
    let (tbs_tag, mut tbs, _) = read_der_tlv(cert_seq)?;
    if tbs_tag != 0x30 {
        return None;
    }
    // Optional explicit [0] version
    if tbs.first() == Some(&0xa0) {
        let (_, _, rest) = read_der_tlv(tbs)?;
        tbs = rest;
    }
    // serialNumber
    let (_, _, rest) = read_der_tlv(tbs)?;
    // signature AlgorithmIdentifier
    let (_, _, rest) = read_der_tlv(rest)?;
    // issuer Name
    let (_, issuer_body, rest) = read_der_tlv(rest)?;
    // validity SEQUENCE { notBefore, notAfter }
    let (_, validity_body, rest) = read_der_tlv(rest)?;
    // subject Name
    let (_, subject_body, _) = read_der_tlv(rest)?;

    let (cn, org, ou) = extract_name_fields(subject_body);
    let (icn, iorg, _) = extract_name_fields(issuer_body);
    let name = if !cn.is_empty() {
        cn
    } else if !ou.is_empty() {
        ou
    } else if !org.is_empty() {
        org.clone()
    } else if !icn.is_empty() {
        icn
    } else {
        return None;
    };
    let organization = if !org.is_empty() { org } else { iorg };
    let not_after = extract_not_after(validity_body).unwrap_or_default();
    Some(CertificateSummary {
        name,
        organization,
        not_after,
    })
}

fn extract_name_fields(mut name_seq: &[u8]) -> (String, String, String) {
    // OID bytes: CN = 55 04 03, O = 55 04 0a, OU = 55 04 0b
    let mut cn = String::new();
    let mut org = String::new();
    let mut ou = String::new();
    while !name_seq.is_empty() {
        let Some((tag, mut rdn_set, rest)) = read_der_tlv(name_seq) else {
            break;
        };
        name_seq = rest;
        if tag != 0x31 {
            continue;
        }
        while !rdn_set.is_empty() {
            let Some((atv_tag, atv_body, set_rest)) = read_der_tlv(rdn_set) else {
                break;
            };
            rdn_set = set_rest;
            if atv_tag != 0x30 {
                continue;
            }
            let Some((oid_tag, oid, after_oid)) = read_der_tlv(atv_body) else {
                continue;
            };
            if oid_tag != 0x06 {
                continue;
            }
            let Some((val_tag, val_bytes, _)) = read_der_tlv(after_oid) else {
                continue;
            };
            let text = decode_asn1_string(val_tag, val_bytes);
            if text.is_empty() {
                continue;
            }
            match oid {
                [0x55, 0x04, 0x03] if cn.is_empty() => cn = text,
                [0x55, 0x04, 0x0a] if org.is_empty() => org = text,
                [0x55, 0x04, 0x0b] if ou.is_empty() => ou = text,
                _ => {}
            }
        }
    }
    (cn, org, ou)
}

fn decode_asn1_string(tag: u8, bytes: &[u8]) -> String {
    match tag {
        // UTF8String, PrintableString, IA5String, TeletexString
        0x0c | 0x13 | 0x16 | 0x14 => String::from_utf8_lossy(bytes).trim().to_string(),
        // BMPString (UTF-16BE)
        0x1e if bytes.len().is_multiple_of(2) => {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            String::from_utf16_lossy(&units).trim().to_string()
        }
        _ => String::new(),
    }
}

fn extract_not_after(validity_body: &[u8]) -> Option<String> {
    let (_, _, rest) = read_der_tlv(validity_body)?;
    let (tag, bytes, _) = read_der_tlv(rest)?;
    let raw = std::str::from_utf8(bytes).ok()?;
    match tag {
        // UTCTime: YYMMDDHHMMSSZ
        0x17 if raw.len() >= 6 => {
            let yy: u32 = raw[0..2].parse().ok()?;
            let year = if yy >= 50 { 1900 + yy } else { 2000 + yy };
            Some(format!("{year}-{}-{}", &raw[2..4], &raw[4..6]))
        }
        // GeneralizedTime: YYYYMMDDHHMMSSZ
        0x18 if raw.len() >= 8 => Some(format!("{}-{}-{}", &raw[0..4], &raw[4..6], &raw[6..8])),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_time_span_cutoffs_match_firefox() {
        let now_ms = 1_760_000_000_000i64;
        assert_eq!(ClearTimeSpan::LastHour.since_unix_ms(now_ms), Some(now_ms - 3_600_000));
        assert_eq!(
            ClearTimeSpan::Last2Hours.since_unix_ms(now_ms),
            Some(now_ms - 7_200_000)
        );
        assert_eq!(
            ClearTimeSpan::Last4Hours.since_unix_ms(now_ms),
            Some(now_ms - 14_400_000)
        );
        assert_eq!(ClearTimeSpan::Everything.since_unix_ms(now_ms), None);
        let today = ClearTimeSpan::Today.since_unix_ms(now_ms).unwrap();
        assert!(today <= now_ms && now_ms - today < 86_400_000 + 3_600_000);
    }

    #[test]
    fn clear_selection_defaults_and_engine_json_match_firefox() {
        let hist = ClearDataSelection::clear_history_defaults();
        assert!(hist.browsing_history_and_downloads);
        assert!(hist.cookies_and_storage);
        assert!(hist.cache);
        assert!(!hist.form_data);
        assert!(!hist.site_settings);

        let site = ClearDataSelection::clear_site_data_defaults();
        assert!(!site.browsing_history_and_downloads);
        assert!(site.cookies_and_storage);
        assert!(site.cache);

        let json = hist.to_engine_options_json(Some(123456));
        assert_eq!(json["since"], 123456);
        assert_eq!(json["cachedFiles"], true);
        assert_eq!(json["history"], true);
        assert_eq!(json["downloadHistory"], true);
        assert_eq!(json["siteData"], true);

        let all_json = site.to_engine_options_json(None);
        assert!(all_json.get("since").is_none());
        assert_eq!(all_json["history"], false);
        assert_eq!(all_json["siteData"], true);
    }

    #[test]
    fn https_only_upgrades_non_local_urls_and_respects_mode_and_exceptions() {
        let exc = vec!["legacy.example.org".to_string()];
        assert_eq!(
            maybe_upgrade_https_only_url("http://example.com/path?a=1", HttpsOnlyMode::Off, false, &exc),
            None
        );
        assert_eq!(
            maybe_upgrade_https_only_url("http://example.com/path?a=1", HttpsOnlyMode::PrivateOnly, false, &exc),
            None
        );
        assert_eq!(
            maybe_upgrade_https_only_url("http://example.com/path?a=1", HttpsOnlyMode::PrivateOnly, true, &exc),
            Some("https://example.com/path?a=1".to_string())
        );
        assert_eq!(
            maybe_upgrade_https_only_url("http://example.com/path", HttpsOnlyMode::AllWindows, false, &exc),
            Some("https://example.com/path".to_string())
        );
        // Local addresses and exceptions stay HTTP.
        assert_eq!(
            maybe_upgrade_https_only_url("http://127.0.0.1:8950/test", HttpsOnlyMode::AllWindows, false, &exc),
            None
        );
        assert_eq!(
            maybe_upgrade_https_only_url("http://localhost:8000/", HttpsOnlyMode::AllWindows, false, &exc),
            None
        );
        assert_eq!(
            maybe_upgrade_https_only_url("http://sub.legacy.example.org/", HttpsOnlyMode::AllWindows, false, &exc),
            None
        );
        // Already HTTPS or about: is untouched.
        assert_eq!(
            maybe_upgrade_https_only_url("https://example.com/", HttpsOnlyMode::AllWindows, false, &exc),
            None
        );
        assert_eq!(
            maybe_upgrade_https_only_url("about:settings", HttpsOnlyMode::AllWindows, false, &exc),
            None
        );
    }

    #[test]
    fn doh_maps_onto_engine_dns_settings_and_round_trips() {
        let off = engine_dns_for_doh(DohMode::Off, DohProvider::Cloudflare, "", EngineDnsType::Tls, false).unwrap();
        assert_eq!(off.to_engine_json(), serde_json::json!({ "mode": "system" }));

        let cf = engine_dns_for_doh(
            DohMode::Increased,
            DohProvider::Cloudflare,
            "",
            EngineDnsType::Tls,
            true,
        )
        .unwrap();
        let json = cf.to_engine_json();
        assert_eq!(json["mode"], "custom");
        assert_eq!(json["type"], "tls");
        assert_eq!(json["server"], "1.1.1.1");
        assert_eq!(json["port"], 853);
        assert_eq!(json["dnssec"], true);

        let parsed = EngineDnsSettings::from_engine_json(&json);
        assert_eq!(parsed, cf);

        let custom = engine_dns_for_doh(
            DohMode::Max,
            DohProvider::Custom,
            "https://dns.example.net/dns-query",
            EngineDnsType::Tls,
            false,
        )
        .unwrap();
        assert_eq!(custom.server, "dns.example.net");
        assert_eq!(custom.port, 853);
        assert!(
            engine_dns_for_doh(
                DohMode::Max,
                DohProvider::Custom,
                "http://bad",
                EngineDnsType::Tls,
                false
            )
            .is_err()
        );
    }

    #[test]
    fn browsing_data_sizes_parse_and_format() {
        let sizes = BrowsingDataSizes::from_engine_json(
            r#"{"cacheSizeSinceRequestedTime":2048,"totalCacheSize":4096,"siteDataSizeSinceRequestedTime":1536,"totalSiteDataSize":3072}"#,
        )
        .unwrap();
        assert_eq!(sizes.total_disk_bytes(), 7168);
        assert_eq!(format_data_size(0), "0 bytes");
        assert_eq!(format_data_size(512), "512 bytes");
        assert_eq!(format_data_size(2048), "2.0 KB");
        assert_eq!(format_data_size(2 * 1024 * 1024), "2.0 MB");
    }

    #[test]
    fn engine_privacy_snapshot_parses_ladybird_json() {
        let raw = br#"{
            "globalPrivacyControl": true,
            "contentBlockers": {
                "enabled": true,
                "disabledSites": ["b.example", "a.example"]
            },
            "dnsSettings": {
                "mode": "custom",
                "type": "tls",
                "server": "9.9.9.9",
                "port": 853,
                "dnssec": false,
                "forciblyEnabled": false
            }
        }"#;
        let snap = EnginePrivacySnapshot::from_engine_settings_json(raw).unwrap();
        assert!(snap.global_privacy_control);
        assert!(snap.content_blocker_enabled);
        assert_eq!(snap.content_blocker_disabled_sites, vec!["a.example", "b.example"]);
        assert!(snap.dns.custom);
        assert_eq!(snap.dns.server, "9.9.9.9");
        assert_eq!(snap.dns.port, 853);
    }

    #[test]
    fn system_certificates_load_when_bundle_present() {
        let (source, certs) = load_system_certificates();
        if !source.is_empty() {
            assert!(!certs.is_empty(), "expected parsed CA certificates from {source}");
            assert!(certs.iter().all(|c| !c.name.is_empty()));
        }
    }
}
