// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The password manager's logins: the store, kept encrypted in the profile; which saved logins a page may use;
//! whether a sent form saves, updates or only touches a login; the generator for new passwords; and import and
//! export as CSV.
//!
//! It does what the old Zendia's (Firefox 160's) did, with its defaults: saving on (`signon.rememberSignons`),
//! filling on page load when one login matches (`signon.autofillForms`), never on plain `http` pages
//! (`signon.autofillForms.http`), logins of other subdomains offered (`signon.includeOtherSubdomainsInLookup`), a
//! login saved for `http` usable on `https` (`signon.schemeUpgrades`), and 15-character generated passwords with
//! Firefox's character classes (`PasswordGenerator.sys.mjs`).
//!
//! The records keep the fields Firefox Sync's passwords engine carries (`hostname`, `formSubmitURL`, `httpRealm`,
//! `usernameField`, `passwordField`, the four times and `timesUsed`, and a GUID), so they sync as they are.
//!
//! At rest each username and password is sealed with AES-256-GCM. The key lives in the desktop's keyring (the
//! Secret Service, or the profile's private secrets file where there is none); with a primary password it is
//! sealed again with a key derived from that password, and nothing fills until the password is given.

use base64::Engine as _;
use ring::aead;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The file in the profile.
pub const LOGINS_FILE: &str = "logins.json";
pub const LOGINS_VERSION: u32 = 1;
/// The keyring entry of the logins' key.
pub const LOGINS_KEY: &str = "passwords/key";
/// Firefox's `DEFAULT_PASSWORD_LENGTH`.
pub const GENERATED_LENGTH: usize = 15;

/// A saved login, decrypted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    /// Firefox Sync's record id: `{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}`.
    pub guid: String,
    /// The page's origin, `https://example.com` (Firefox's `hostname`/`origin`).
    pub origin: String,
    /// Where the form sent it, as an origin; empty for a form that sends nowhere (script logins).
    pub form_action_origin: Option<String>,
    /// The realm of an HTTP login prompt (Basic and Digest).
    pub http_realm: Option<String>,
    pub username: String,
    pub password: String,
    pub username_field: String,
    pub password_field: String,
    /// Milliseconds since the epoch.
    pub time_created: i64,
    pub time_last_used: i64,
    pub time_password_changed: i64,
    pub times_used: u32,
}

impl Login {
    /// The host shown for it (`example.com`).
    pub fn display_host(&self) -> String {
        host_of(&self.origin).unwrap_or_else(|| self.origin.clone())
    }
}

/// A login in the file: what is secret is sealed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredLogin {
    guid: String,
    origin: String,
    #[serde(default)]
    form_action_origin: Option<String>,
    #[serde(default)]
    http_realm: Option<String>,
    encrypted_username: String,
    encrypted_password: String,
    #[serde(default)]
    username_field: String,
    #[serde(default)]
    password_field: String,
    time_created: i64,
    time_last_used: i64,
    time_password_changed: i64,
    times_used: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginsFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    logins: Vec<StoredLogin>,
    /// Origins set to "Never save".
    #[serde(default)]
    never_save: BTreeSet<String>,
    /// The key sealed with the primary password, when there is one: `salt:sealed key` in base64.
    #[serde(default)]
    primary_password: Option<String>,
}

/// The key that seals the logins.
#[derive(Clone)]
pub struct LoginsKey([u8; 32]);

impl std::fmt::Debug for LoginsKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LoginsKey(..)")
    }
}

impl LoginsKey {
    pub fn generate() -> Result<Self, String> {
        let mut bytes = [0u8; 32];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| "no secure random numbers".to_string())?;
        Ok(Self(bytes))
    }

    pub fn to_base64(&self) -> String {
        b64().encode(self.0)
    }

    pub fn from_base64(text: &str) -> Option<Self> {
        let bytes = b64().decode(text.trim()).ok()?;
        Some(Self(bytes.try_into().ok()?))
    }

    /// Seals `plain` for storing (base64 of nonce and AES-256-GCM ciphertext).
    pub fn seal_text(&self, plain: &str) -> Result<String, String> {
        self.seal(plain)
    }

    pub fn open_text(&self, sealed: &str) -> Result<String, String> {
        self.open(sealed)
    }

    fn seal(&self, plain: &str) -> Result<String, String> {
        seal_with(&self.0, plain.as_bytes())
    }

    fn open(&self, sealed: &str) -> Result<String, String> {
        let bytes = open_with(&self.0, sealed)?;
        String::from_utf8(bytes).map_err(|_| "a sealed field is not text".to_string())
    }
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn seal_with(key: &[u8; 32], plain: &[u8]) -> Result<String, String> {
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| "bad key")?);
    let mut nonce = [0u8; 12];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| "no secure random numbers".to_string())?;
    let mut buffer = plain.to_vec();
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::empty(),
        &mut buffer,
    )
    .map_err(|_| "sealing failed".to_string())?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&buffer);
    Ok(b64().encode(out))
}

fn open_with(key: &[u8; 32], sealed: &str) -> Result<Vec<u8>, String> {
    let bytes = b64()
        .decode(sealed)
        .map_err(|_| "a sealed field is not base64".to_string())?;
    if bytes.len() < 12 + 16 {
        return Err("a sealed field is too short".to_string());
    }
    let (nonce, rest) = bytes.split_at(12);
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| "bad key")?);
    let mut buffer = rest.to_vec();
    let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| "bad nonce".to_string())?;
    let plain = key
        .open_in_place(nonce, aead::Aad::empty(), &mut buffer)
        .map_err(|_| "the logins' key does not open this field".to_string())?;
    Ok(plain.to_vec())
}

/// PBKDF2-HMAC-SHA256 rounds for the primary password (OWASP's 2023 advice).
const PRIMARY_PASSWORD_ROUNDS: u32 = 600_000;

fn primary_key(password: &str, salt: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA256,
        std::num::NonZeroU32::new(PRIMARY_PASSWORD_ROUNDS).expect("rounds"),
        salt,
        password.as_bytes(),
        &mut out,
    );
    out
}

/// Every saved login and the never-save list, decrypted in memory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Logins {
    pub logins: Vec<Login>,
    pub never_save: BTreeSet<String>,
    /// The key sealed with the primary password, kept as it is in the file.
    primary_password: Option<String>,
}

/// Why the logins could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginsError {
    /// A primary password protects them; [`Logins::load`] needs it.
    Locked,
    WrongPrimaryPassword,
    Damaged(String),
}

impl std::fmt::Display for LoginsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Locked => f.write_str("the logins are locked by a primary password"),
            Self::WrongPrimaryPassword => f.write_str("the primary password is wrong"),
            Self::Damaged(why) => write!(f, "logins.json is damaged: {why}"),
        }
    }
}

impl Logins {
    pub fn has_primary_password(&self) -> bool {
        self.primary_password.is_some()
    }

    /// Reads `path` with `keyring_key` (the key from the keyring), and `primary` when a primary password is set.
    pub fn load(path: &Path, keyring_key: &LoginsKey, primary: Option<&str>) -> Result<Self, LoginsError> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(LoginsError::Damaged(error.to_string())),
        };
        let file: LoginsFile = serde_json::from_str(&text).map_err(|error| LoginsError::Damaged(error.to_string()))?;
        let key = match &file.primary_password {
            None => keyring_key.clone(),
            Some(sealed) => {
                let primary = primary.ok_or(LoginsError::Locked)?;
                unseal_primary(sealed, primary)?
            }
        };
        let mut logins = Vec::with_capacity(file.logins.len());
        for stored in file.logins {
            let (Ok(username), Ok(password)) = (
                key.open(&stored.encrypted_username),
                key.open(&stored.encrypted_password),
            ) else {
                return Err(LoginsError::Damaged(format!(
                    "the login {} can't be opened with the key",
                    stored.guid
                )));
            };
            logins.push(Login {
                guid: stored.guid,
                origin: stored.origin,
                form_action_origin: stored.form_action_origin,
                http_realm: stored.http_realm,
                username,
                password,
                username_field: stored.username_field,
                password_field: stored.password_field,
                time_created: stored.time_created,
                time_last_used: stored.time_last_used,
                time_password_changed: stored.time_password_changed,
                times_used: stored.times_used,
            });
        }
        Ok(Self {
            logins,
            never_save: file.never_save,
            primary_password: file.primary_password,
        })
    }

    /// Writes them to `path`, sealed with `key` (the unlocked key: the keyring's, or the primary password's),
    /// readable only by the user, through a temporary file so a crash never leaves half a file.
    pub fn save(&self, path: &Path, key: &LoginsKey) -> Result<(), String> {
        let mut stored = Vec::with_capacity(self.logins.len());
        for login in &self.logins {
            stored.push(StoredLogin {
                guid: login.guid.clone(),
                origin: login.origin.clone(),
                form_action_origin: login.form_action_origin.clone(),
                http_realm: login.http_realm.clone(),
                encrypted_username: key.seal(&login.username)?,
                encrypted_password: key.seal(&login.password)?,
                username_field: login.username_field.clone(),
                password_field: login.password_field.clone(),
                time_created: login.time_created,
                time_last_used: login.time_last_used,
                time_password_changed: login.time_password_changed,
                times_used: login.times_used,
            });
        }
        let file = LoginsFile {
            version: LOGINS_VERSION,
            logins: stored,
            never_save: self.never_save.clone(),
            primary_password: self.primary_password.clone(),
        };
        let text = serde_json::to_string_pretty(&file).map_err(|error| error.to_string())?;
        write_private(path, text.as_bytes())
    }

    /// The key the logins are sealed with once unlocked: the primary password's, or the keyring's.
    pub fn unlocked_key(&self, keyring_key: &LoginsKey, primary: Option<&str>) -> Result<LoginsKey, LoginsError> {
        match &self.primary_password {
            None => Ok(keyring_key.clone()),
            Some(sealed) => unseal_primary(sealed, primary.ok_or(LoginsError::Locked)?),
        }
    }

    /// Sets (or with `None`, removes) the primary password; returns the key to seal with from now on. A new
    /// primary password gets a key of its own, so the keyring alone no longer opens the file.
    pub fn set_primary_password(
        &mut self,
        password: Option<&str>,
        keyring_key: &LoginsKey,
    ) -> Result<LoginsKey, String> {
        match password.filter(|p| !p.is_empty()) {
            None => {
                self.primary_password = None;
                Ok(keyring_key.clone())
            }
            Some(password) => {
                let key = LoginsKey::generate()?;
                let mut salt = [0u8; 16];
                SystemRandom::new()
                    .fill(&mut salt)
                    .map_err(|_| "no secure random numbers".to_string())?;
                let wrapping = primary_key(password, &salt);
                let sealed = seal_with(&wrapping, &key.0)?;
                self.primary_password = Some(format!("{}:{sealed}", b64().encode(salt)));
                Ok(key)
            }
        }
    }
}

fn unseal_primary(sealed: &str, primary: &str) -> Result<LoginsKey, LoginsError> {
    let (salt, sealed) = sealed
        .split_once(':')
        .ok_or_else(|| LoginsError::Damaged("the primary password record".to_string()))?;
    let salt = b64()
        .decode(salt)
        .map_err(|_| LoginsError::Damaged("the primary password salt".to_string()))?;
    let wrapping = primary_key(primary, &salt);
    let bytes = open_with(&wrapping, sealed).map_err(|_| LoginsError::WrongPrimaryPassword)?;
    Ok(LoginsKey(
        bytes
            .try_into()
            .map_err(|_| LoginsError::Damaged("the sealed key".to_string()))?,
    ))
}

/// Writes `bytes` to `path` with mode 0600, through a temporary file renamed into place.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temporary = path.with_extension("json.tmp");
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary).map_err(|error| error.to_string())?;
        file.write_all(bytes).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
    }
    std::fs::rename(&temporary, path).map_err(|error| error.to_string())
}

/// `<profile>/logins.json` for the active profile.
pub fn logins_profile_path() -> Option<PathBuf> {
    crate::profiles::active_profile_file(LOGINS_FILE)
}

/// A new Sync-style GUID.
pub fn new_guid() -> String {
    let mut bytes = [0u8; 16];
    let _ = SystemRandom::new().fill(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{{{}-{}-{}-{}-{}}}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// `millis` (since the epoch) as the manager shows a date: "December 7, 2026", in the desktop's time zone.
pub fn display_date(millis: i64) -> String {
    jiff::Timestamp::from_millisecond(millis)
        .map(|timestamp| {
            timestamp
                .to_zoned(jiff::tz::TimeZone::system())
                .strftime("%B %-d, %Y")
                .to_string()
        })
        .unwrap_or_default()
}

pub fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The origin of `url` (`https://example.com:8443`), or `None` for a URL without one.
pub fn origin_of(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    match url.origin() {
        url::Origin::Tuple(..) => Some(url.origin().ascii_serialization()),
        url::Origin::Opaque(_) => None,
    }
}

pub fn host_of(origin_or_url: &str) -> Option<String> {
    url::Url::parse(origin_or_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
}

fn scheme_of(origin: &str) -> &str {
    origin.split("://").next().unwrap_or_default()
}

/// The registrable domain of a host when the engine is not asked: its last two labels, or three under a known
/// two-part suffix. [`crate::tab_source::TabSource::base_domain`] gives the public suffix list's answer.
pub fn naive_base_domain(host: &str) -> String {
    const TWO_PART: &[&str] = &[
        "co.uk", "org.uk", "ac.uk", "gov.uk", "com.au", "net.au", "org.au", "co.jp", "ne.jp", "or.jp", "co.nz",
        "com.br", "com.cn", "com.mx", "co.in", "co.id", "com.tr", "co.kr", "com.sg", "co.za",
    ];
    if host.parse::<std::net::IpAddr>().is_ok() || !host.contains('.') {
        return host.to_string();
    }
    let labels: Vec<&str> = host.split('.').collect();
    let n = labels.len();
    if n >= 3 && TWO_PART.contains(&format!("{}.{}", labels[n - 2], labels[n - 1]).as_str()) {
        return labels[n - 3..].join(".");
    }
    labels[n.saturating_sub(2)..].join(".")
}

/// How a saved login relates to the page asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LoginMatch {
    /// Saved for this very origin.
    Exact,
    /// Saved for `http` and used on `https` of the same host (`signon.schemeUpgrades`).
    SchemeUpgrade,
    /// Saved for another subdomain of the same site (`signon.includeOtherSubdomainsInLookup`).
    OtherSubdomain,
}

/// The logins a page at `page_origin` may use, best first, one per username. `base_domain` gives a host's
/// registrable domain. `http_realm` asks for an HTTP login prompt's logins instead of a form's.
pub fn logins_for<'a>(
    logins: &'a [Login],
    page_origin: &str,
    http_realm: Option<&str>,
    base_domain: &dyn Fn(&str) -> String,
) -> Vec<(&'a Login, LoginMatch)> {
    let Some(page_host) = host_of(page_origin) else {
        return Vec::new();
    };
    let page_scheme = scheme_of(page_origin);
    let page_site = base_domain(&page_host);
    let mut found: Vec<(&Login, LoginMatch)> = logins
        .iter()
        .filter(|login| match http_realm {
            Some(realm) => login.http_realm.as_deref() == Some(realm),
            None => login.http_realm.is_none(),
        })
        .filter_map(|login| {
            let host = host_of(&login.origin)?;
            let scheme = scheme_of(&login.origin);
            let same_port = url::Url::parse(&login.origin).ok()?.port_or_known_default()
                == url::Url::parse(page_origin).ok()?.port_or_known_default();
            if login.origin == page_origin {
                Some((login, LoginMatch::Exact))
            } else if host == page_host && scheme == "http" && page_scheme == "https" {
                Some((login, LoginMatch::SchemeUpgrade))
            } else if http_realm.is_none()
                && host != page_host
                && scheme == page_scheme
                && same_port
                && base_domain(&host) == page_site
            {
                Some((login, LoginMatch::OtherSubdomain))
            } else {
                None
            }
        })
        .collect();
    // NB: The best login for each username wins: the closest match, then the one used last (Firefox's
    // `dedupeLogins` by username with `["scheme", "timePasswordChanged"]`, its own first).
    found.sort_by(|(a, ma), (b, mb)| ma.cmp(mb).then(b.time_last_used.cmp(&a.time_last_used)));
    let mut seen = BTreeSet::new();
    found.retain(|(login, _)| seen.insert(login.username.clone()));
    found
}

/// A login form the page sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmittedLogin {
    pub origin: String,
    pub form_action_origin: Option<String>,
    pub http_realm: Option<String>,
    pub username: String,
    pub password: String,
    /// The password the user had to give to change it, in a change-password form.
    pub old_password: Option<String>,
    pub username_field: String,
    pub password_field: String,
}

/// What a sent login form leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureDecision {
    /// Nothing to ask: saving is off, the site is set to Never save, or there is no password.
    Ignore,
    /// The login is saved already: it was used once more.
    Touch { guid: String },
    /// "Save password for {host}?"
    Save,
    /// "Update password for {host}?" for this login.
    Update { guid: String },
    /// "Add username to saved password?": a saved login without a username got one.
    AddUsername { guid: String },
}

/// Decides what a sent login form does, as Firefox's `LoginManagerParent` does.
pub fn capture_decision(
    logins: &Logins,
    submitted: &SubmittedLogin,
    remember_signons: bool,
    base_domain: &dyn Fn(&str) -> String,
) -> CaptureDecision {
    if !remember_signons || submitted.password.is_empty() || logins.never_save.contains(&submitted.origin) {
        return CaptureDecision::Ignore;
    }
    let candidates: Vec<&Login> = logins_for(
        &logins.logins,
        &submitted.origin,
        submitted.http_realm.as_deref(),
        base_domain,
    )
    .into_iter()
    .filter(|(_, how)| *how != LoginMatch::OtherSubdomain)
    .map(|(login, _)| login)
    .collect();
    // A change-password form updates the login whose password was the old one.
    if let Some(old) = submitted.old_password.as_deref().filter(|old| !old.is_empty()) {
        let with_old: Vec<&&Login> = candidates
            .iter()
            .filter(|login| {
                login.password == old && (submitted.username.is_empty() || login.username == submitted.username)
            })
            .collect();
        if let [login] = with_old.as_slice() {
            return if login.password == submitted.password {
                CaptureDecision::Touch {
                    guid: login.guid.clone(),
                }
            } else {
                CaptureDecision::Update {
                    guid: login.guid.clone(),
                }
            };
        }
    }
    if submitted.username.is_empty() {
        if let Some(same) = candidates.iter().find(|login| login.password == submitted.password) {
            return CaptureDecision::Touch {
                guid: same.guid.clone(),
            };
        }
        if let [only] = candidates.as_slice() {
            return CaptureDecision::Update {
                guid: only.guid.clone(),
            };
        }
        return CaptureDecision::Save;
    }
    if let Some(same_user) = candidates.iter().find(|login| login.username == submitted.username) {
        return if same_user.password == submitted.password {
            CaptureDecision::Touch {
                guid: same_user.guid.clone(),
            }
        } else {
            CaptureDecision::Update {
                guid: same_user.guid.clone(),
            }
        };
    }
    if let Some(no_user) = candidates
        .iter()
        .find(|login| login.username.is_empty() && login.password == submitted.password)
    {
        return CaptureDecision::AddUsername {
            guid: no_user.guid.clone(),
        };
    }
    CaptureDecision::Save
}

/// Whether logins fill by themselves on this page: one login, a secure page (`signon.autofillForms.http` off).
pub fn autofills(page_origin: &str, matches: usize, autofill_forms: bool) -> bool {
    autofill_forms && matches == 1 && is_secure_origin(page_origin)
}

/// Whether a page's origin is potentially trustworthy (HTTPS, or loopback over HTTP), as Firefox decides where
/// logins fill by themselves.
pub fn is_secure_origin(origin: &str) -> bool {
    if scheme_of(origin) != "http" {
        return true;
    }
    host_of(origin).is_some_and(|host| {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        host == "localhost"
            || host.ends_with(".localhost")
            || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
    })
}

const LOWER_CASE_ALPHA: &str = "abcdefghijkmnpqrstuvwxyz";
const UPPER_CASE_ALPHA: &str = "ABCDEFGHJKLMNPQRSTUVWXYZ";
const DIGITS: &str = "23456789";
const SPECIAL_CHARACTERS: &str = "-~!@#$%^&*_+=)}:;\"'>,.?]";

/// A page's `passwordrules` (WHATWG's proposal, Apple's format): what a generated password must hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasswordRules {
    pub min_length: usize,
    pub max_length: usize,
    /// Each class one character must come from.
    pub required: Vec<String>,
    /// Characters it may use besides the required ones.
    pub allowed: String,
    pub max_consecutive: Option<usize>,
}

impl Default for PasswordRules {
    fn default() -> Self {
        Self {
            min_length: 4,
            max_length: 255,
            required: vec![
                UPPER_CASE_ALPHA.to_string(),
                LOWER_CASE_ALPHA.to_string(),
                DIGITS.to_string(),
                SPECIAL_CHARACTERS.to_string(),
            ],
            allowed: String::new(),
            max_consecutive: None,
        }
    }
}

impl PasswordRules {
    /// Reads `minlength: 8; required: lower, upper; required: digit; allowed: [-_]; max-consecutive: 2`. Rules it
    /// does not know are left out, as Firefox's parser does.
    pub fn parse(text: &str) -> Self {
        let mut rules = Self::default();
        let mut required: Vec<String> = Vec::new();
        let mut allowed = String::new();
        for rule in text.split(';') {
            let Some((name, value)) = rule.split_once(':') else {
                continue;
            };
            let value = value.trim();
            match name.trim().to_ascii_lowercase().as_str() {
                "minlength" => {
                    if let Ok(n) = value.parse() {
                        rules.min_length = n;
                    }
                }
                "maxlength" => {
                    if let Ok(n) = value.parse() {
                        rules.max_length = n;
                    }
                }
                "max-consecutive" => rules.max_consecutive = value.parse().ok(),
                "required" => {
                    let classes: String = value
                        .split(',')
                        .filter_map(|class| character_class(class.trim()))
                        .collect();
                    if !classes.is_empty() {
                        required.push(classes);
                    }
                }
                "allowed" => {
                    for class in value.split(',') {
                        if let Some(chars) = character_class(class.trim()) {
                            allowed.push_str(&chars);
                        }
                    }
                }
                _ => {}
            }
        }
        if !required.is_empty() {
            rules.required = required;
        }
        rules.allowed = allowed;
        rules
    }
}

fn character_class(name: &str) -> Option<String> {
    match name.to_ascii_lowercase().as_str() {
        "upper" => Some(UPPER_CASE_ALPHA.to_string()),
        "lower" => Some(LOWER_CASE_ALPHA.to_string()),
        "digit" => Some(DIGITS.to_string()),
        "special" => Some(SPECIAL_CHARACTERS.to_string()),
        "ascii-printable" | "unicode" => Some(format!(
            "{LOWER_CASE_ALPHA}{UPPER_CASE_ALPHA}{DIGITS}{SPECIAL_CHARACTERS}"
        )),
        bracketed if bracketed.starts_with('[') && bracketed.ends_with(']') && bracketed.len() > 2 => {
            Some(name[1..name.len() - 1].to_string())
        }
        _ => None,
    }
}

/// A random index below `range`, without bias.
fn random_index(rng: &SystemRandom, range: usize) -> usize {
    let range = range.max(1) as u32;
    let limit = u32::MAX - u32::MAX % range;
    loop {
        let mut bytes = [0u8; 4];
        let _ = rng.fill(&mut bytes);
        let value = u32::from_le_bytes(bytes);
        if value < limit {
            return (value % range) as usize;
        }
    }
}

/// A strong password, as Firefox's generator makes one: `length` characters (15), one of each required class,
/// the rest from all of them, shuffled, kept within the page's `maxlength`.
pub fn generate_password(rules: &PasswordRules, input_max_length: Option<usize>) -> String {
    let rng = SystemRandom::new();
    let mut length = GENERATED_LENGTH.max(rules.min_length).min(rules.max_length);
    if let Some(max) = input_max_length.filter(|max| *max > 0 && *max < length) {
        length = max;
    }
    let mut all: Vec<char> = Vec::new();
    let mut password: Vec<char> = Vec::with_capacity(length);
    for class in &rules.required {
        let chars: Vec<char> = class.chars().collect();
        if chars.is_empty() {
            continue;
        }
        password.push(chars[random_index(&rng, chars.len())]);
        all.extend(&chars);
    }
    all.extend(rules.allowed.chars());
    if all.is_empty() {
        all = format!("{LOWER_CASE_ALPHA}{UPPER_CASE_ALPHA}{DIGITS}")
            .chars()
            .collect();
    }
    while password.len() < length {
        password.push(all[random_index(&rng, all.len())]);
    }
    password.truncate(length.max(rules.required.len().min(password.len())));
    let shuffle = |password: &mut Vec<char>| {
        for i in (1..password.len()).rev() {
            let j = random_index(&rng, i + 1);
            password.swap(i, j);
        }
    };
    shuffle(&mut password);
    if let Some(max) = rules.max_consecutive.filter(|max| *max > 0) {
        for _ in 0..15 {
            if !has_run_longer_than(&password, max) {
                break;
            }
            shuffle(&mut password);
        }
    }
    password.into_iter().collect()
}

fn has_run_longer_than(password: &[char], max: usize) -> bool {
    let mut run = 1;
    for pair in password.windows(2) {
        run = if pair[0] == pair[1] { run + 1 } else { 1 };
        if run > max {
            return true;
        }
    }
    false
}

/// Whether a password is easy to guess: short, of few kinds of character, or built on a well-known one. The
/// manager warns about these.
pub fn is_weak(password: &str) -> bool {
    let classes = [
        password.chars().any(|c| c.is_ascii_lowercase()),
        password.chars().any(|c| c.is_ascii_uppercase()),
        password.chars().any(|c| c.is_ascii_digit()),
        password.chars().any(|c| !c.is_ascii_alphanumeric()),
    ]
    .iter()
    .filter(|has| **has)
    .count();
    const COMMON: &[&str] = &[
        "password", "123456", "qwerty", "letmein", "welcome", "iloveyou", "abc123", "admin",
    ];
    let lower = password.to_lowercase();
    password.chars().count() < 8
        || (password.chars().count() < 12 && classes < 3)
        || COMMON.iter().any(|common| lower.contains(common))
}

/// The GUIDs of logins whose password another site uses too.
pub fn reused(logins: &[Login]) -> BTreeSet<String> {
    let mut by_password: std::collections::BTreeMap<&str, BTreeSet<String>> = Default::default();
    for login in logins {
        let site = host_of(&login.origin)
            .map(|host| naive_base_domain(&host))
            .unwrap_or_default();
        by_password.entry(&login.password).or_default().insert(site);
    }
    logins
        .iter()
        .filter(|login| {
            by_password
                .get(login.password.as_str())
                .is_some_and(|sites| sites.len() > 1)
        })
        .map(|login| login.guid.clone())
        .collect()
}

/// Logins as CSV in Firefox's export format (`url,username,password,httpRealm,formActionOrigin,guid,timeCreated,
/// timeLastUsed,timePasswordChanged`).
pub fn export_csv(logins: &[Login]) -> String {
    let mut out = String::from(
        "\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\",\"guid\",\"timeCreated\",\
         \"timeLastUsed\",\"timePasswordChanged\"\r\n",
    );
    for login in logins {
        let fields = [
            login.origin.clone(),
            login.username.clone(),
            login.password.clone(),
            login.http_realm.clone().unwrap_or_default(),
            login.form_action_origin.clone().unwrap_or_default(),
            login.guid.clone(),
            login.time_created.to_string(),
            login.time_last_used.to_string(),
            login.time_password_changed.to_string(),
        ];
        let line: Vec<String> = fields
            .iter()
            .map(|field| format!("\"{}\"", field.replace('"', "\"\"")))
            .collect();
        out.push_str(&line.join(","));
        out.push_str("\r\n");
    }
    out
}

/// Splits CSV text into rows of fields (RFC 4180: quotes, doubled quotes, line breaks inside quotes).
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                if row.iter().any(|f| !f.is_empty()) {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
            }
            _ => field.push(c),
        }
    }
    row.push(field);
    if row.iter().any(|f| !f.is_empty()) {
        rows.push(row);
    }
    rows
}

/// Logins from a CSV export of Firefox, Chrome, Edge, Safari, Bitwarden or 1Password: the columns are found by
/// their header, under each one's names (`url`/`origin`/`login_uri`/`website`, `username`/`login_username`,
/// `password`/`login_password`).
pub fn import_csv(text: &str) -> Result<Vec<Login>, String> {
    let rows = parse_csv(text);
    let Some((header, rows)) = rows.split_first() else {
        return Err("the file is empty".to_string());
    };
    let header: Vec<String> = header.iter().map(|h| h.trim().to_ascii_lowercase()).collect();
    let column = |names: &[&str]| header.iter().position(|h| names.contains(&h.as_str()));
    let url = column(&["url", "origin", "login_uri", "website", "web site", "hostname"])
        .ok_or("no URL column (url, origin, login_uri or website)")?;
    let username = column(&["username", "login_username", "user", "login", "email"]);
    let password = column(&["password", "login_password"]).ok_or("no password column")?;
    let realm = column(&["httprealm"]);
    let action = column(&["formactionorigin"]);
    let guid = column(&["guid"]);
    let created = column(&["timecreated"]);
    let used = column(&["timelastused"]);
    let changed = column(&["timepasswordchanged"]);
    let now = now_millis();
    let mut logins = Vec::new();
    for row in rows {
        let get = |index: Option<usize>| index.and_then(|i| row.get(i)).map(|v| v.trim().to_string());
        let Some(origin) = get(Some(url)).and_then(|url| {
            let url = if url.contains("://") {
                url
            } else {
                format!("https://{url}")
            };
            origin_of(&url)
        }) else {
            continue;
        };
        let password = get(Some(password)).unwrap_or_default();
        if password.is_empty() {
            continue;
        }
        let time = |index: Option<usize>| get(index).and_then(|v| v.parse::<i64>().ok()).unwrap_or(now);
        logins.push(Login {
            guid: get(guid).filter(|g| !g.is_empty()).unwrap_or_else(new_guid),
            origin,
            form_action_origin: get(action).filter(|a| !a.is_empty()),
            http_realm: get(realm).filter(|r| !r.is_empty()),
            username: get(username).unwrap_or_default(),
            password,
            username_field: String::new(),
            password_field: String::new(),
            time_created: time(created),
            time_last_used: time(used),
            time_password_changed: time(changed),
            times_used: 1,
        });
    }
    Ok(logins)
}

/// Adds `imported` to `logins`: one with the same origin, realm and username replaces the saved one when it is
/// newer, as Firefox's import does. Returns how many were added and how many updated.
pub fn merge_imported(logins: &mut Vec<Login>, imported: Vec<Login>) -> (usize, usize) {
    let (mut added, mut updated) = (0, 0);
    for login in imported {
        if let Some(saved) = logins.iter_mut().find(|saved| {
            saved.origin == login.origin && saved.http_realm == login.http_realm && saved.username == login.username
        }) {
            if saved.password != login.password && login.time_password_changed >= saved.time_password_changed {
                saved.password = login.password;
                saved.time_password_changed = login.time_password_changed;
                updated += 1;
            }
        } else {
            logins.push(login);
            added += 1;
        }
    }
    (added, updated)
}

/// Where the old Zendia (Firefox) read known breaches: Mozilla's Remote Settings copy of Have I Been Pwned's list.
pub const BREACHES_URL: &str = "https://firefox.settings.services.mozilla.com/v1/buckets/main/collections/fxmonitor-breaches/changeset?_expected=0";

/// A site that leaked data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Breach {
    pub name: String,
    /// The site's domain (`adobe.com`).
    pub domain: String,
    /// When it happened, in milliseconds since the epoch.
    pub breach_date: i64,
    /// Passwords were among what leaked.
    pub leaked_passwords: bool,
}

/// Reads Remote Settings' answer (`{"changes": [...]}` or `{"data": [...]}`).
pub fn parse_breaches(json: &str) -> Result<Vec<Breach>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|error| error.to_string())?;
    let records = value
        .get("changes")
        .or_else(|| value.get("data"))
        .and_then(|records| records.as_array())
        .ok_or("no breach records")?;
    Ok(records
        .iter()
        .filter_map(|record| {
            let domain = record.get("Domain")?.as_str()?.trim().to_ascii_lowercase();
            if domain.is_empty() {
                return None;
            }
            let date = record.get("BreachDate")?.as_str()?;
            let breach_date = jiff::civil::Date::strptime("%Y-%m-%d", date)
                .ok()?
                .to_zoned(jiff::tz::TimeZone::UTC)
                .ok()?
                .timestamp()
                .as_millisecond();
            let leaked_passwords = record
                .get("DataClasses")
                .and_then(|classes| classes.as_array())
                .is_some_and(|classes| classes.iter().any(|c| c.as_str() == Some("Passwords")));
            Some(Breach {
                name: record
                    .get("Name")
                    .and_then(|n| n.as_str())
                    .unwrap_or(&domain)
                    .to_string(),
                domain,
                breach_date,
                leaked_passwords,
            })
        })
        .collect())
}

/// The logins of sites that leaked passwords after the login's password last changed (Firefox's
/// `LoginBreaches.getPotentialBreachesByLoginGUID`): their GUIDs, with the breach.
pub fn breached_logins<'a>(
    logins: &[Login],
    breaches: &'a [Breach],
    base_domain: &dyn Fn(&str) -> String,
) -> std::collections::BTreeMap<String, &'a Breach> {
    let mut found = std::collections::BTreeMap::new();
    for login in logins {
        let Some(host) = host_of(&login.origin) else {
            continue;
        };
        let site = base_domain(&host);
        if let Some(breach) = breaches
            .iter()
            .filter(|breach| breach.leaked_passwords && breach.domain == site)
            .find(|breach| breach.breach_date > login.time_password_changed)
        {
            found.insert(login.guid.clone(), breach);
        }
    }
    found
}

/// What a password prompt asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasswordPromptKind {
    /// "Save password for {host}?"
    Save,
    /// "Update password for {host}?"
    Update { guid: String },
    /// "Add username to saved password?"
    AddUsername { guid: String },
}

/// The prompt after a login form was sent, anchored to the address bar's key. Dismissed, it folds into the key and
/// stays for the page (Firefox's doorhanger: kept through page changes for 10 seconds, and while open).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasswordPrompt {
    pub tab_id: crate::model::TabId,
    pub seq: u64,
    pub kind: PasswordPromptKind,
    pub origin: String,
    pub host: String,
    /// What will be saved; the prompt lets the user edit both.
    pub username: String,
    pub password: String,
    pub form_action_origin: Option<String>,
    pub http_realm: Option<String>,
    pub username_field: String,
    pub password_field: String,
    /// Shown open (rather than folded into the key).
    pub open: bool,
    /// When it was made, for how long page changes leave it.
    pub created_at_millis: i64,
}

impl PasswordPrompt {
    pub fn message(&self) -> String {
        match self.kind {
            PasswordPromptKind::Save => format!("Save password for {}?", self.host),
            PasswordPromptKind::Update { .. } => format!("Update password for {}?", self.host),
            PasswordPromptKind::AddUsername { .. } => "Add username to saved password?".to_string(),
        }
    }
}

/// The answer to a password prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordPromptAction {
    Save,
    Update,
    NotNow,
    /// Never save for this site.
    Never,
    /// "Remove saved password" (an update prompt's menu).
    Remove,
}

impl PasswordPromptAction {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text.trim().to_ascii_lowercase().as_str() {
            "save" => Self::Save,
            "update" => Self::Update,
            "not_now" | "not-now" | "notnow" | "dismiss" => Self::NotNow,
            "never" => Self::Never,
            "remove" => Self::Remove,
            _ => return None,
        })
    }
}

/// How long page changes leave a folded prompt (`NOTIFICATION_TIMEOUT_MS`).
pub const PROMPT_KEEP_MILLIS: i64 = 10_000;

/// One row of the list under a login field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginDropdownEntry {
    /// A saved login: its username (or "No username"), and where it is from when not this page.
    Login {
        guid: String,
        username: String,
        from: Option<String>,
    },
    /// "Use a Securely Generated Password", with the password shown under it.
    Generated { password: String },
    /// The saved logins are locked by a primary password: picking this asks for it.
    Unlock,
    /// A saved address: the focused field's value, and the rest of the address.
    Address {
        guid: String,
        primary: String,
        secondary: String,
    },
    /// A saved card: its masked number and network, and the name and expiry.
    Card {
        guid: String,
        primary: String,
        secondary: String,
    },
    /// Something typed in this field before (form history).
    History { value: String },
}

/// The row at the foot of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropdownFooter {
    ManagePasswords,
    ManageAddresses,
    ManageCards,
    None,
}

/// The login field currently focused or right-clicked in a tab, for context-menu actions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusedLoginField {
    pub origin: String,
    pub role: String,
    pub field_ref: u64,
    pub username_ref: u64,
    pub password_ref: u64,
    pub confirm_ref: u64,
    pub password_rules: String,
    pub max_length: u32,
    /// Saved logins matching `origin`: `(guid, display_label)`.
    pub matching_logins: Vec<(String, String)>,
}

/// The list under a focused login field: saved logins, a generated password, and Manage Passwords.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginDropdown {
    pub tab_id: crate::model::TabId,
    pub seq: u64,
    pub entries: Vec<LoginDropdownEntry>,
    /// The row the keys point at; `entries.len()` is the Manage Passwords footer.
    pub selected: Option<usize>,
    /// The field's box in the page's viewport CSS pixels: `(x, y, width, height)`.
    pub anchor: (i32, i32, i32, i32),
    pub field_ref: u64,
    pub username_ref: u64,
    pub password_ref: u64,
    /// Optional confirmation password field alongside a new-password field.
    pub confirm_ref: u64,
    /// The field is for a new password (sign-up or change).
    pub new_password: bool,
    pub footer: DropdownFooter,
    /// The field's name, for forgetting a form history row (Shift+Delete).
    pub field_name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(origin: &str, username: &str, password: &str) -> Login {
        Login {
            guid: new_guid(),
            origin: origin.to_string(),
            form_action_origin: None,
            http_realm: None,
            username: username.to_string(),
            password: password.to_string(),
            username_field: "user".into(),
            password_field: "pass".into(),
            time_created: 1,
            time_last_used: 1,
            time_password_changed: 1,
            times_used: 1,
        }
    }

    fn submitted(origin: &str, username: &str, password: &str) -> SubmittedLogin {
        SubmittedLogin {
            origin: origin.into(),
            form_action_origin: None,
            http_realm: None,
            username: username.into(),
            password: password.into(),
            old_password: None,
            username_field: "user".into(),
            password_field: "pass".into(),
        }
    }

    fn base(host: &str) -> String {
        naive_base_domain(host)
    }

    #[test]
    fn the_store_round_trips_sealed_and_needs_the_key() {
        let dir = std::env::temp_dir().join(format!("zendia-logins-{}", new_guid()));
        let path = dir.join(LOGINS_FILE);
        let key = LoginsKey::generate().unwrap();
        let mut logins = Logins::default();
        logins.logins.push(login("https://a.test", "ada", "s3cret!"));
        logins.never_save.insert("https://b.test".into());
        logins.save(&path, &key).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("s3cret!") && !text.contains("\"ada\""),
            "nothing secret in the clear"
        );
        assert_eq!(Logins::load(&path, &key, None).unwrap(), logins);
        let other = LoginsKey::generate().unwrap();
        assert!(matches!(
            Logins::load(&path, &other, None),
            Err(LoginsError::Damaged(_))
        ));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_primary_password_locks_the_store() {
        let dir = std::env::temp_dir().join(format!("zendia-logins-{}", new_guid()));
        let path = dir.join(LOGINS_FILE);
        let keyring = LoginsKey::generate().unwrap();
        let mut logins = Logins::default();
        logins.logins.push(login("https://a.test", "ada", "pw"));
        let key = logins.set_primary_password(Some("correct horse"), &keyring).unwrap();
        logins.save(&path, &key).unwrap();
        assert_eq!(Logins::load(&path, &keyring, None), Err(LoginsError::Locked));
        assert_eq!(
            Logins::load(&path, &keyring, Some("wrong")),
            Err(LoginsError::WrongPrimaryPassword)
        );
        let opened = Logins::load(&path, &keyring, Some("correct horse")).unwrap();
        assert_eq!(opened.logins, logins.logins);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lookups_prefer_the_page_then_upgrades_then_subdomains() {
        let logins = vec![
            login("https://accounts.example.com", "ada", "1"),
            login("http://www.example.com", "bob", "2"),
            login("https://www.example.com", "cy", "3"),
            login("https://other.test", "dan", "4"),
        ];
        let found = logins_for(&logins, "https://www.example.com", None, &base);
        let users: Vec<(&str, LoginMatch)> = found.iter().map(|(l, m)| (l.username.as_str(), *m)).collect();
        assert_eq!(
            users,
            vec![
                ("cy", LoginMatch::Exact),
                ("bob", LoginMatch::SchemeUpgrade),
                ("ada", LoginMatch::OtherSubdomain),
            ]
        );
        // An https login is not offered on http.
        assert!(
            logins_for(&logins, "http://accounts.example.com", None, &base)
                .iter()
                .all(|(l, _)| l.origin.starts_with("http://"))
        );
    }

    #[test]
    fn sent_forms_save_update_touch_or_add_a_username() {
        let mut logins = Logins::default();
        let site = "https://a.test";
        assert_eq!(
            capture_decision(&logins, &submitted(site, "ada", "pw1"), true, &base),
            CaptureDecision::Save
        );
        logins.logins.push(login(site, "ada", "pw1"));
        let guid = logins.logins[0].guid.clone();
        assert_eq!(
            capture_decision(&logins, &submitted(site, "ada", "pw1"), true, &base),
            CaptureDecision::Touch { guid: guid.clone() }
        );
        assert_eq!(
            capture_decision(&logins, &submitted(site, "ada", "pw2"), true, &base),
            CaptureDecision::Update { guid: guid.clone() }
        );
        assert_eq!(
            capture_decision(&logins, &submitted(site, "bob", "pw1"), true, &base),
            CaptureDecision::Save
        );
        assert_eq!(
            capture_decision(&logins, &submitted(site, "", "pw9"), true, &base),
            CaptureDecision::Update { guid: guid.clone() },
            "a password-only form with one saved login updates it"
        );
        let mut change = submitted(site, "", "new");
        change.old_password = Some("pw1".into());
        assert_eq!(
            capture_decision(&logins, &change, true, &base),
            CaptureDecision::Update { guid }
        );
        logins.never_save.insert(site.into());
        assert_eq!(
            capture_decision(&logins, &submitted(site, "x", "y"), true, &base),
            CaptureDecision::Ignore
        );
        assert_eq!(
            capture_decision(&Logins::default(), &submitted(site, "x", "y"), false, &base),
            CaptureDecision::Ignore
        );
        let mut no_user = Logins::default();
        no_user.logins.push(login(site, "", "pw"));
        let id = no_user.logins[0].guid.clone();
        assert_eq!(
            capture_decision(&no_user, &submitted(site, "ada", "pw"), true, &base),
            CaptureDecision::AddUsername { guid: id }
        );
    }

    #[test]
    fn autofill_needs_one_login_and_a_secure_page() {
        assert!(autofills("https://a.test", 1, true));
        assert!(!autofills("http://a.test", 1, true));
        assert!(autofills("http://127.0.0.1:8765", 1, true));
        assert!(autofills("http://localhost", 1, true));
        assert!(!autofills("https://a.test", 2, true));
        assert!(!autofills("https://a.test", 1, false));
    }

    #[test]
    fn generated_passwords_follow_firefoxs_rules() {
        let rules = PasswordRules::default();
        for _ in 0..50 {
            let password = generate_password(&rules, None);
            assert_eq!(password.chars().count(), GENERATED_LENGTH);
            assert!(password.chars().any(|c| LOWER_CASE_ALPHA.contains(c)));
            assert!(password.chars().any(|c| UPPER_CASE_ALPHA.contains(c)));
            assert!(password.chars().any(|c| DIGITS.contains(c)));
            assert!(password.chars().any(|c| SPECIAL_CHARACTERS.contains(c)));
            assert!(!password.contains(['l', 'o', 'I', 'O', '0', '1']));
        }
        assert_eq!(generate_password(&rules, Some(10)).chars().count(), 10);
        let site = PasswordRules::parse("minlength: 20; required: lower; required: digit; max-consecutive: 2");
        let password = generate_password(&site, None);
        assert_eq!(password.chars().count(), 20);
        assert!(
            password
                .chars()
                .all(|c| LOWER_CASE_ALPHA.contains(c) || DIGITS.contains(c))
        );
        let bracketed = PasswordRules::parse("required: [-_]; required: upper");
        assert!(generate_password(&bracketed, None).contains(['-', '_']));
    }

    #[test]
    fn csv_round_trips_and_reads_other_browsers() {
        let mut saved = login("https://a.test", "ada \"the\" one", "p,w\nx");
        saved.http_realm = None;
        let text = export_csv(std::slice::from_ref(&saved));
        let back = import_csv(&text).unwrap();
        assert_eq!(back[0].origin, saved.origin);
        assert_eq!(back[0].username, saved.username);
        assert_eq!(back[0].password, saved.password);
        assert_eq!(back[0].guid, saved.guid);
        let chrome = "name,url,username,password,note\nA,https://www.b.test/login,bob,pw,\n";
        let logins = import_csv(chrome).unwrap();
        assert_eq!(logins[0].origin, "https://www.b.test");
        assert_eq!(logins[0].username, "bob");
        let mut all = vec![login("https://www.b.test", "bob", "old")];
        let (added, updated) = merge_imported(&mut all, logins);
        assert_eq!((added, updated), (0, 1));
        assert_eq!(all[0].password, "pw");
        assert!(import_csv("a,b\n1,2\n").is_err());
    }

    #[test]
    fn weak_and_reused_passwords_are_found() {
        assert!(is_weak("hunter2"));
        assert!(is_weak("password1234"));
        assert!(!is_weak("Tr0ub4dor&3xyz"));
        let logins = vec![
            login("https://a.test", "x", "same"),
            login("https://b.test", "y", "same"),
            login("https://c.test", "z", "unique"),
        ];
        assert_eq!(reused(&logins).len(), 2);
    }

    #[test]
    fn breaches_match_sites_that_leaked_after_the_last_change() {
        let json = r#"{"changes":[{"Name":"Adobe","Domain":"adobe.com","BreachDate":"2013-10-04",
            "DataClasses":["Email addresses","Passwords"]},{"Name":"Quiz","Domain":"quiz.test","BreachDate":"2020-01-01",
            "DataClasses":["Email addresses"]}]}"#;
        let breaches = parse_breaches(json).unwrap();
        assert_eq!(breaches.len(), 2);
        let mut old = login("https://www.adobe.com", "ada", "pw");
        old.time_password_changed = 0;
        let mut renewed = login("https://accounts.adobe.com", "bob", "pw2");
        renewed.time_password_changed = now_millis();
        let quiz = login("https://quiz.test", "cy", "pw3");
        let found = breached_logins(&[old.clone(), renewed, quiz], &breaches, &naive_base_domain);
        assert_eq!(found.keys().collect::<Vec<_>>(), vec![&old.guid]);
    }

    #[test]
    fn guids_look_like_firefoxs() {
        let guid = new_guid();
        assert_eq!(guid.len(), 38);
        assert!(guid.starts_with('{') && guid.ends_with('}'));
    }
}
