// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Debrid accounts in the core: the accounts in their order, the hosts each one's service unlocks (as the service
//! said), the sign-in sheet, and which account a link goes through. Secrets live in the keychain under the account's
//! key; only their keys are kept here.

use serde::{Deserialize, Serialize};

/// Settings -> Downloads -> Accounts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountsPrefs {
    /// Download supported file-host links through these accounts.
    pub enabled: bool,
    /// Send torrents and magnet links to the first account whose service takes them, instead of to peers.
    pub torrents: bool,
    /// Asked in this order: each link uses the earliest account whose service handles the link's site.
    pub accounts: Vec<DebridAccount>,
}

impl Default for AccountsPrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            torrents: false,
            accounts: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DebridAccount {
    pub id: u64,
    /// `real-debrid`, `alldebrid`, `premiumize`, `torbox`, `mega-debrid`.
    pub service: String,
    pub name: String,
    /// `None` when the service does not say.
    pub premium: Option<bool>,
    pub premium_until: Option<i64>,
    pub traffic_left: Option<u64>,
    /// The hosts the service unlocks, as it last said.
    pub hosts: Vec<String>,
    pub checked_at: u64,
    /// The last check's failure (sign in again, and the like).
    pub problem: Option<String>,
}

impl DebridAccount {
    /// The keychain key of the account's secret.
    pub fn secret_key(&self) -> String {
        secret_key(self.id)
    }
}

pub fn secret_key(id: u64) -> String {
    format!("downloads/debrid/{id}")
}

/// The services, with their names and how one signs in.
pub const SERVICES: [(&str, &str, SignInWay); 5] = [
    ("real-debrid", "Real-Debrid", SignInWay::Code),
    ("alldebrid", "AllDebrid", SignInWay::Code),
    ("premiumize", "Premiumize", SignInWay::Token),
    ("torbox", "TorBox", SignInWay::Code),
    ("mega-debrid", "Mega-Debrid", SignInWay::Password),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInWay {
    /// A code typed on the service's page (or a token).
    Code,
    Token,
    /// A user name and password (or an application key).
    Password,
}

pub fn service_name(id: &str) -> &str {
    SERVICES.iter().find(|s| s.0 == id).map(|s| s.1).unwrap_or(id)
}

/// Whether a service fetches torrents.
pub fn takes_torrents(id: &str) -> bool {
    id != "mega-debrid"
}

/// The page that shows the person's token.
pub fn token_page(id: &str) -> &'static str {
    match id {
        "real-debrid" => "https://real-debrid.com/apitoken",
        "alldebrid" => "https://alldebrid.com/apikeys/",
        "premiumize" => "https://www.premiumize.me/account",
        "torbox" => "https://torbox.app/settings",
        _ => "https://www.mega-debrid.eu/index.php?page=applications",
    }
}

/// The add-account sheet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignInState {
    pub request_id: u64,
    pub service: String,
    pub phase: SignInPhase,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum SignInPhase {
    /// Choosing how to sign in.
    Choose,
    /// Asking the service for a code.
    Starting,
    /// The code to type on the service's page.
    Code {
        user_code: String,
        url: String,
        expires_at: u64,
    },
    /// Checking the account.
    Checking,
    Failed {
        message: String,
    },
}

/// The account a link goes through: the first, in order, whose service supports the link's host.
pub fn account_for<'a>(prefs: &'a AccountsPrefs, url: &str) -> Option<&'a DebridAccount> {
    if !prefs.enabled {
        return None;
    }
    let host = url::Url::parse(url)
        .ok()?
        .host_str()?
        .trim_start_matches("www.")
        .to_ascii_lowercase();
    prefs
        .accounts
        .iter()
        .find(|a| a.hosts.iter().any(|h| host == *h || host.ends_with(&format!(".{h}"))))
}

/// The account torrents go to, when Settings send them to one.
pub fn torrent_account(prefs: &AccountsPrefs) -> Option<&DebridAccount> {
    if !prefs.torrents {
        return None;
    }
    prefs.accounts.iter().find(|a| takes_torrents(&a.service))
}

/// The service a download goes through, for its row ("via Real-Debrid"): none when it comes directly (set so, or
/// started by the browser) or no account supports its host.
pub fn via(prefs: &AccountsPrefs, download: &crate::model::Download) -> Option<String> {
    if download.debrid_direct || download.owner == crate::model::DownloadOwner::Page {
        return None;
    }
    if let Some(job) = download.debrid_torrent.as_deref()
        && let Ok(j) = serde_json::from_str::<zendia_download_protocol::debrid::DebridTorrentJob>(job)
    {
        return Some(service_name(&j.service).to_string());
    }
    account_for(prefs, &download.url).map(|a| service_name(&a.service).to_string())
}

/// The row menu's choice: download directly, or through the account again (not while it runs).
pub fn menu_item(prefs: &AccountsPrefs, download: &crate::model::Download) -> Option<crate::menus::ResolvedMenuItem> {
    if download.debrid_torrent.is_some() || download.owner == crate::model::DownloadOwner::Page {
        return None;
    }
    let account = account_for(prefs, &download.url)?;
    let name = service_name(&account.service);
    let running = matches!(download.status, crate::model::DownloadStatus::InProgress);
    let (label, direct) = if download.debrid_direct {
        (format!("Download Through {name}"), false)
    } else {
        ("Download Directly (Not Through the Account)".to_string(), true)
    };
    let mut item = crate::menus::ResolvedMenuItem::action("download.ctx.debrid", label, "download.set_direct")
        .with_arg("download_id", download.id.0.to_string())
        .with_arg("direct", direct.to_string())
        .with_enabled(!running);
    item.icon = Some("reload".to_string());
    Some(item)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acc(id: u64, service: &str, hosts: &[&str]) -> DebridAccount {
        DebridAccount {
            id,
            service: service.into(),
            hosts: hosts.iter().map(|h| h.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_link_goes_through_the_first_account_that_supports_its_host() {
        let mut prefs = AccountsPrefs {
            accounts: vec![
                acc(1, "mega-debrid", &["uptobox.com"]),
                acc(2, "real-debrid", &["1fichier.com", "uptobox.com"]),
            ],
            ..Default::default()
        };
        assert_eq!(account_for(&prefs, "https://uptobox.com/a").unwrap().id, 1);
        assert_eq!(account_for(&prefs, "https://www.1fichier.com/?x").unwrap().id, 2);
        assert!(account_for(&prefs, "https://example.org/a.zip").is_none());
        assert!(torrent_account(&prefs).is_none(), "off by default");
        prefs.torrents = true;
        assert_eq!(torrent_account(&prefs).unwrap().id, 2, "Mega-Debrid takes no torrents");
        let row = crate::model::Download {
            url: "https://1fichier.com/?x".into(),
            ..Default::default()
        };
        assert_eq!(via(&prefs, &row).as_deref(), Some("Real-Debrid"));
        let item = menu_item(&prefs, &row).unwrap();
        assert!(item.label.contains("Directly"));
        let direct = crate::model::Download {
            debrid_direct: true,
            ..row.clone()
        };
        assert!(via(&prefs, &direct).is_none());
        assert!(
            menu_item(&prefs, &direct)
                .unwrap()
                .label
                .contains("Through Real-Debrid")
        );
        prefs.enabled = false;
        assert!(account_for(&prefs, "https://uptobox.com/a").is_none());
    }
}
