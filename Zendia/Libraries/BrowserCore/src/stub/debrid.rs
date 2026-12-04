// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Debrid accounts: adding one (a code typed on the service's page, a token, or a user name and password), checking
//! it and the hosts it unlocks, its order, which link goes through which account (or directly), and torrents sent to
//! an account instead of to peers. Secrets go to the keychain; the core keeps their keys.

use super::StubBackend;
use crate::commands::{Command, CommandError, CommandResult};
use crate::download_prefs;
use crate::downloads::add::StartWhen;
use crate::downloads::debrid::{
    AccountsPrefs, DebridAccount, SignInPhase, SignInState, account_for, secret_key, torrent_account,
};
use crate::events::Event;
use crate::model::{Download, DownloadId, DownloadKind, DownloadOwner};
use zendia_download_protocol::DownloadSpec;
use zendia_download_protocol::debrid::{DebridAccountInfo, DebridTorrentJob};

/// What a check request is for.
#[derive(Clone, Debug)]
pub(super) enum DebridCheck {
    /// A new account: its service and secret (kept in the keychain only once the check passes).
    Add { service: String, secret: String },
    /// An account already in the list.
    Refresh { id: u64 },
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl StubBackend {
    fn set_sign_in(&self, state: Option<SignInState>) {
        self.lock_state().model.debrid_sign_in = state.clone();
        self.bus.publish(Event::DebridSignInChanged { state });
    }

    fn sign_in_phase(&self, request_id: u64, phase: SignInPhase) {
        let current = self.lock_state().model.debrid_sign_in.clone();
        if let Some(mut s) = current.filter(|s| s.request_id == request_id) {
            s.phase = phase;
            self.set_sign_in(Some(s));
        }
    }

    fn next_request(&self) -> u64 {
        let mut s = self.lock_state();
        s.next_add_request_id += 1;
        s.next_add_request_id
    }

    fn save_accounts(&self, change: impl FnOnce(&mut AccountsPrefs)) -> CommandResult {
        let (all, path) = {
            let mut state = self.lock_state();
            change(&mut state.model.download_prefs.accounts);
            (state.model.download_prefs.clone(), state.download_prefs_path.clone())
        };
        if let Some(path) = path {
            download_prefs::save_download_prefs(&path, &all)
                .map_err(|e| CommandError::Failed(format!("Could not save the download settings: {e}")))?;
        }
        self.bus.publish(Event::DownloadPrefsChanged { prefs: all });
        Ok(())
    }

    fn src(&self) -> Result<std::sync::Arc<dyn crate::download_source::DownloadSource>, CommandError> {
        self.current_download_source()
            .ok_or_else(|| CommandError::Failed("The download server is not running".into()))
    }

    fn check_account(&self, service: &str, secret: &str, what: DebridCheck) -> CommandResult {
        let request_id = match &what {
            DebridCheck::Add { .. } => self.lock_state().model.debrid_sign_in.as_ref().map(|s| s.request_id),
            DebridCheck::Refresh { .. } => None,
        }
        .unwrap_or_else(|| self.next_request());
        self.lock_state().debrid_checks.insert(request_id, what);
        self.src()?.debrid_check(request_id, service, secret)
    }

    /// Checks every account again (at the download server's start, and on request): state and hosts.
    pub fn refresh_debrid_accounts(&self) {
        let (accounts, secrets) = {
            let s = self.lock_state();
            (s.model.download_prefs.accounts.accounts.clone(), self.secrets())
        };
        let Some(secrets) = secrets else {
            return;
        };
        for a in accounts {
            match secrets.get(&a.secret_key()) {
                Some(secret) => {
                    let _ = self.check_account(&a.service, &secret, DebridCheck::Refresh { id: a.id });
                }
                None => {
                    let id = a.id;
                    let _ = self.save_accounts(|p| {
                        if let Some(x) = p.accounts.iter_mut().find(|x| x.id == id) {
                            x.problem = Some("Its sign-in is not in the keychain: sign in again".into());
                        }
                    });
                }
            }
        }
    }

    pub fn feed_debrid_checked(
        &self,
        request_id: u64,
        info: Option<DebridAccountInfo>,
        hosts: Vec<String>,
        error: Option<String>,
    ) {
        let Some(what) = self.lock_state().debrid_checks.remove(&request_id) else {
            return;
        };
        match (what, info) {
            (DebridCheck::Add { service, secret }, Some(info)) => {
                let id = {
                    let s = self.lock_state();
                    s.model
                        .download_prefs
                        .accounts
                        .accounts
                        .iter()
                        .map(|a| a.id)
                        .max()
                        .unwrap_or(0)
                        + 1
                };
                let stored = self.secrets().ok_or_else(|| "no keychain".to_string()).and_then(|s| {
                    s.set(
                        &secret_key(id),
                        &format!("Zendia: {} account", crate::downloads::debrid::service_name(&service)),
                        &secret,
                    )
                });
                if let Err(e) = stored {
                    self.sign_in_phase(
                        request_id,
                        SignInPhase::Failed {
                            message: format!("The sign-in could not be kept: {e}"),
                        },
                    );
                    return;
                }
                let account = DebridAccount {
                    id,
                    service,
                    name: info.name,
                    premium: info.premium,
                    premium_until: info.premium_until,
                    traffic_left: info.traffic_left,
                    hosts,
                    checked_at: now(),
                    problem: None,
                };
                let _ = self.save_accounts(|p| p.accounts.push(account));
                self.set_sign_in(None);
            }
            (DebridCheck::Add { .. }, None) => {
                self.sign_in_phase(
                    request_id,
                    SignInPhase::Failed {
                        message: error.unwrap_or_else(|| "The account could not be checked".into()),
                    },
                );
            }
            (DebridCheck::Refresh { id }, info) => {
                let _ = self.save_accounts(|p| {
                    if let Some(a) = p.accounts.iter_mut().find(|a| a.id == id) {
                        a.checked_at = now();
                        match info {
                            Some(info) => {
                                if !info.name.is_empty() {
                                    a.name = info.name;
                                }
                                a.premium = info.premium;
                                a.premium_until = info.premium_until;
                                a.traffic_left = info.traffic_left;
                                if !hosts.is_empty() {
                                    a.hosts = hosts;
                                }
                                a.problem = None;
                            }
                            None => a.problem = error,
                        }
                    }
                });
            }
        }
    }

    pub fn feed_debrid_device_code(&self, request_id: u64, user_code: String, url: String, expires_in_secs: u64) {
        self.sign_in_phase(
            request_id,
            SignInPhase::Code {
                user_code,
                url,
                expires_at: now() + expires_in_secs,
            },
        );
    }

    pub fn feed_debrid_signed(&self, request_id: u64, secret: String) {
        let service = self
            .lock_state()
            .model
            .debrid_sign_in
            .as_ref()
            .filter(|s| s.request_id == request_id)
            .map(|s| s.service.clone());
        let Some(service) = service else {
            return;
        };
        self.sign_in_phase(request_id, SignInPhase::Checking);
        let what = DebridCheck::Add {
            service: service.clone(),
            secret: secret.clone(),
        };
        if let Err(e) = self.check_account(&service, &secret, what) {
            self.sign_in_phase(request_id, SignInPhase::Failed { message: e.to_string() });
        }
    }

    pub fn feed_debrid_sign_in_failed(&self, request_id: u64, message: String) {
        self.sign_in_phase(request_id, SignInPhase::Failed { message });
    }

    /// A torrent's id at the service, kept with its row so a restart does not send it again.
    pub fn feed_debrid_remote_id(&self, id: DownloadId, remote_id: String) {
        let updated = {
            let mut state = self.lock_state();
            let Some(row) = state.model.downloads.iter_mut().find(|d| d.id == id) else {
                return;
            };
            let Some(mut job) = row
                .debrid_torrent
                .as_deref()
                .and_then(|j| serde_json::from_str::<DebridTorrentJob>(j).ok())
            else {
                return;
            };
            job.remote_id = Some(remote_id);
            job.secret.clear();
            row.debrid_torrent = serde_json::to_string(&job).ok();
            row.clone()
        };
        self.bus.publish(Event::DownloadUpdated { download: updated });
    }

    /// The account a download goes through, with its secret: none when Settings turn accounts off, the download
    /// was set to come directly, or the browser had already started it.
    pub fn debrid_for(&self, download: Option<&Download>, url: &str) -> Option<(String, String)> {
        if download.is_some_and(|d| d.debrid_direct || d.owner == DownloadOwner::Page) {
            return None;
        }
        let account = {
            let s = self.lock_state();
            account_for(&s.model.download_prefs.accounts, url).cloned()
        }?;
        let secret = self.secrets()?.get(&account.secret_key())?;
        Some((account.service, secret))
    }

    /// Fills a spec's account (the secret goes with this download only).
    pub fn apply_debrid(&self, download: Option<&Download>, spec: &mut DownloadSpec) {
        if let Some((service, secret)) = self.debrid_for(download, &spec.url) {
            spec.debrid_service = Some(service);
            spec.debrid_token = Some(secret);
        }
    }

    /// The service a download goes through, for its row ("via Real-Debrid").
    pub fn debrid_label(&self, download: &Download) -> Option<String> {
        if download.debrid_direct || download.owner == DownloadOwner::Page {
            return None;
        }
        let s = self.lock_state();
        account_for(&s.model.download_prefs.accounts, &download.url)
            .map(|a| crate::downloads::debrid::service_name(&a.service).to_string())
    }

    /// A debrid torrent row's job, with the secret of the first account of its service.
    pub fn debrid_torrent_job(&self, download: &Download) -> Option<Result<DebridTorrentJob, CommandError>> {
        let mut job: DebridTorrentJob = serde_json::from_str(download.debrid_torrent.as_deref()?).ok()?;
        let account = {
            let s = self.lock_state();
            s.model
                .download_prefs
                .accounts
                .accounts
                .iter()
                .find(|a| a.service == job.service)
                .cloned()
        };
        let Some(account) = account else {
            return Some(Err(CommandError::Failed(format!(
                "The {} account is no longer in Settings",
                crate::downloads::debrid::service_name(&job.service)
            ))));
        };
        match self.secrets().and_then(|s| s.get(&account.secret_key())) {
            Some(secret) => {
                job.secret = secret;
                Some(Ok(job))
            }
            None => Some(Err(CommandError::Failed(
                "The account's sign-in is not in the keychain: sign in again".into(),
            ))),
        }
    }

    /// A torrent sent to the first account that takes torrents, when Settings say so; whether it was.
    pub(super) fn send_torrent_to_debrid(
        &self,
        magnet: &str,
        name: Option<String>,
        later: bool,
    ) -> Result<bool, CommandError> {
        let account = {
            let s = self.lock_state();
            torrent_account(&s.model.download_prefs.accounts).cloned()
        };
        let Some(account) = account else {
            return Ok(false);
        };
        let name = name
            .filter(|n| !n.trim().is_empty())
            .or_else(|| zendia_download_protocol::torrent::magnet_display_name(magnet))
            .unwrap_or_else(|| "Torrent".into());
        // The Torrents folder, as the torrent dialog would use.
        let folder = self.default_folder();
        let job = DebridTorrentJob {
            service: account.service.clone(),
            secret: String::new(),
            magnet: magnet.to_string(),
            folder: folder.clone(),
            name: name.clone(),
            remote_id: None,
        };
        let json = serde_json::to_string(&job).map_err(|e| CommandError::Failed(e.to_string()))?;
        let magnet = magnet.to_string();
        let start = if later { StartWhen::Later } else { StartWhen::Now };
        // A placeholder address for the add path (which sends magnets to the torrent dialog); the row keeps the
        // magnet.
        self.add_managed_with(
            &format!("https://debrid.invalid/{}", account.service),
            Some(name),
            Some(folder),
            None,
            None,
            &start,
            false,
            move |row| {
                row.url = magnet;
                row.kind = DownloadKind::Http;
                row.debrid_torrent = Some(json);
            },
        )?;
        Ok(true)
    }

    pub(super) fn handle_debrid_command(&self, command: Command) -> CommandResult {
        match command {
            Command::DownloadAccountsChoose { service } => {
                let request_id = self.next_request();
                self.set_sign_in(Some(SignInState {
                    request_id,
                    service,
                    phase: SignInPhase::Choose,
                }));
                Ok(())
            }
            Command::DownloadAccountsSignIn { service } => {
                let request_id = self.next_request();
                self.set_sign_in(Some(SignInState {
                    request_id,
                    service: service.clone(),
                    phase: SignInPhase::Starting,
                }));
                self.src()?.debrid_device_start(request_id, &service)
            }
            Command::DownloadAccountsAddToken { service, token } => {
                let token = token.trim().to_string();
                if token.is_empty() {
                    return Err(CommandError::Failed("Paste the token first".into()));
                }
                let request_id = self.next_request();
                self.set_sign_in(Some(SignInState {
                    request_id,
                    service: service.clone(),
                    phase: SignInPhase::Checking,
                }));
                self.check_account(
                    &service,
                    &token.clone(),
                    DebridCheck::Add {
                        service: service.clone(),
                        secret: token,
                    },
                )
            }
            Command::DownloadAccountsSignInPassword {
                service,
                login,
                password,
            } => {
                let request_id = self.next_request();
                self.set_sign_in(Some(SignInState {
                    request_id,
                    service: service.clone(),
                    phase: SignInPhase::Checking,
                }));
                self.src()?.debrid_password(request_id, &service, &login, &password)
            }
            Command::DownloadAccountsCancelSignIn => {
                if let Some(s) = self.lock_state().model.debrid_sign_in.clone()
                    && let Some(src) = self.current_download_source()
                {
                    let _ = src.debrid_device_cancel(s.request_id);
                }
                self.set_sign_in(None);
                Ok(())
            }
            Command::DownloadAccountsRemove { id } => {
                if let Some(s) = self.secrets() {
                    let _ = s.delete(&secret_key(id));
                }
                self.save_accounts(|p| p.accounts.retain(|a| a.id != id))
            }
            Command::DownloadAccountsMove { id, up } => self.save_accounts(|p| {
                if let Some(i) = p.accounts.iter().position(|a| a.id == id) {
                    let j = if up {
                        i.checked_sub(1)
                    } else {
                        (i + 1 < p.accounts.len()).then_some(i + 1)
                    };
                    if let Some(j) = j {
                        p.accounts.swap(i, j);
                    }
                }
            }),
            Command::DownloadAccountsRefresh => {
                self.refresh_debrid_accounts();
                Ok(())
            }
            Command::DownloadPrefsSetAccounts { enabled, torrents } => self.save_accounts(|p| {
                p.enabled = enabled;
                p.torrents = torrents;
            }),
            Command::DownloadSetDirect { download_id, direct } => {
                let updated = {
                    let mut state = self.lock_state();
                    let row = state
                        .model
                        .downloads
                        .iter_mut()
                        .find(|d| d.id.0 == download_id)
                        .ok_or_else(|| CommandError::Failed("No such download".into()))?;
                    row.debrid_direct = direct;
                    row.clone()
                };
                self.bus.publish(Event::DownloadUpdated { download: updated });
                Ok(())
            }
            Command::DownloadPrefsSetOutside { prefs } => {
                let mut p = *prefs;
                p.aria2_port = p.aria2_port.max(1024);
                p.aria2_origins
                    .retain(|o| o.starts_with("http://") || o.starts_with("https://"));
                self.save_outside(|o| *o = p)
            }
            Command::DownloadAria2NewSecret => {
                self.aria2_secret(true)
                    .ok_or_else(|| CommandError::Failed("The secret could not be kept".into()))?;
                // Republished so the running server takes the new one.
                self.save_outside(|_| {})
            }
            other => Err(CommandError::UnknownCommand(other.name().to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::download_prefs::SecretStore;
    use crate::download_source::DownloadSource;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Keys(Mutex<HashMap<String, String>>);
    impl SecretStore for Keys {
        fn get(&self, key: &str) -> Option<String> {
            self.0.lock().unwrap().get(key).cloned()
        }
        fn set(&self, key: &str, _: &str, value: &str) -> Result<(), String> {
            self.0.lock().unwrap().insert(key.into(), value.into());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<(), String> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
        fn location(&self) -> String {
            "memory".into()
        }
    }

    #[derive(Default)]
    struct Fake {
        checks: Mutex<Vec<(u64, String, String)>>,
        devices: Mutex<Vec<(u64, String)>>,
    }
    impl DownloadSource for Fake {
        fn default_download_dir(&self) -> PathBuf {
            PathBuf::from("/dl")
        }
        fn start(&self, _: &Download, _: DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn pause(&self, _: &Download) -> CommandResult {
            Ok(())
        }
        fn resume(&self, _: &Download, _: DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn retry(&self, _: &Download, _: DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn cancel(&self, _: &Download) -> CommandResult {
            Ok(())
        }
        fn remove(&self, _: &Download, _: bool) -> CommandResult {
            Ok(())
        }
        fn debrid_check(&self, request_id: u64, service: &str, secret: &str) -> CommandResult {
            self.checks
                .lock()
                .unwrap()
                .push((request_id, service.into(), secret.into()));
            Ok(())
        }
        fn debrid_device_start(&self, request_id: u64, service: &str) -> CommandResult {
            self.devices.lock().unwrap().push((request_id, service.into()));
            Ok(())
        }
    }

    fn core() -> (StubBackend, Arc<Fake>, Arc<Keys>) {
        let core = StubBackend::new();
        let fake = Arc::new(Fake::default());
        let keys = Arc::new(Keys::default());
        core.attach_download_source(fake.clone() as Arc<dyn DownloadSource>);
        core.set_secret_store(keys.clone() as Arc<dyn SecretStore>);
        (core, fake, keys)
    }

    fn info(name: &str) -> Option<DebridAccountInfo> {
        Some(DebridAccountInfo {
            name: name.into(),
            premium: Some(true),
            premium_until: Some(4_102_444_800),
            traffic_left: None,
        })
    }

    #[test]
    fn a_token_is_checked_then_kept_in_the_keychain_and_links_go_through_it() {
        let (core, fake, keys) = core();
        core.invoke(Command::DownloadAccountsAddToken {
            service: "real-debrid".into(),
            token: " TOK ".into(),
        })
        .unwrap();
        let (req, service, secret) = fake.checks.lock().unwrap()[0].clone();
        assert_eq!((service.as_str(), secret.as_str()), ("real-debrid", "TOK"));
        assert!(
            keys.0.lock().unwrap().is_empty(),
            "nothing kept before the check passes"
        );
        core.feed_debrid_checked(req, info("ana"), vec!["1fichier.com".into()], None);
        let m = core.model();
        assert!(m.debrid_sign_in.is_none());
        let a = &m.download_prefs.accounts.accounts[0];
        assert_eq!((a.name.as_str(), a.premium), ("ana", Some(true)));
        assert_eq!(keys.get(&a.secret_key()).as_deref(), Some("TOK"));
        // A supported host goes through it; another host, or a row set to come directly, does not.
        let mut spec = DownloadSpec::new("https://1fichier.com/?x", "/dl");
        core.apply_debrid(None, &mut spec);
        assert_eq!(spec.debrid_service.as_deref(), Some("real-debrid"));
        assert_eq!(spec.debrid_token.as_deref(), Some("TOK"));
        let mut other = DownloadSpec::new("https://example.org/a.zip", "/dl");
        core.apply_debrid(None, &mut other);
        assert!(other.debrid_token.is_none());
        let row = Download {
            url: "https://1fichier.com/?x".into(),
            debrid_direct: true,
            ..Download::default()
        };
        assert!(core.debrid_for(Some(&row), &row.url).is_none());
        assert_eq!(
            core.debrid_label(&Download {
                url: row.url.clone(),
                ..Download::default()
            })
            .as_deref(),
            Some("Real-Debrid")
        );
        // Removed: its secret leaves the keychain.
        core.invoke(Command::DownloadAccountsRemove { id: a.id }).unwrap();
        assert!(keys.0.lock().unwrap().is_empty());
    }

    #[test]
    fn a_code_sign_in_shows_the_code_then_adds_the_account() {
        let (core, fake, _) = core();
        core.invoke(Command::DownloadAccountsSignIn {
            service: "alldebrid".into(),
        })
        .unwrap();
        let (req, _) = fake.devices.lock().unwrap()[0].clone();
        core.feed_debrid_device_code(req, "ABCD".into(), "https://alldebrid.com/pin/?pin=ABCD".into(), 600);
        assert!(
            matches!(core.model().debrid_sign_in.unwrap().phase, SignInPhase::Code { ref user_code, .. } if user_code == "ABCD")
        );
        core.feed_debrid_signed(req, "APIKEY".into());
        assert!(matches!(
            core.model().debrid_sign_in.unwrap().phase,
            SignInPhase::Checking
        ));
        let (check_req, _, secret) = fake.checks.lock().unwrap()[0].clone();
        assert_eq!(secret, "APIKEY");
        core.feed_debrid_checked(check_req, None, vec![], Some("AllDebrid: sign in again".into()));
        assert!(matches!(
            core.model().debrid_sign_in.unwrap().phase,
            SignInPhase::Failed { .. }
        ));
    }

    #[test]
    fn a_magnet_goes_to_the_account_when_settings_say_so() {
        let (core, fake, _) = core();
        core.invoke(Command::DownloadAccountsAddToken {
            service: "torbox".into(),
            token: "TB".into(),
        })
        .unwrap();
        let req = fake.checks.lock().unwrap()[0].0;
        core.feed_debrid_checked(req, info("t@b"), vec![], None);
        core.invoke(Command::DownloadPrefsSetAccounts {
            enabled: true,
            torrents: true,
        })
        .unwrap();
        core.invoke(Command::DownloadTorrentOpen {
            source: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Big+Album".into(),
        })
        .unwrap();
        assert!(
            core.model().torrent_add.is_none(),
            "no torrent dialog: the account takes it"
        );
        let row = core
            .model()
            .downloads
            .into_iter()
            .find(|d| d.debrid_torrent.is_some())
            .unwrap();
        assert!(row.url.starts_with("magnet:"));
        assert_eq!(row.filename, "Big Album");
        let job = core.debrid_torrent_job(&row).unwrap().unwrap();
        assert_eq!((job.service.as_str(), job.secret.as_str()), ("torbox", "TB"));
        core.feed_debrid_remote_id(row.id, "77".into());
        let row = core.model().downloads.into_iter().find(|d| d.id == row.id).unwrap();
        let kept: DebridTorrentJob = serde_json::from_str(row.debrid_torrent.as_deref().unwrap()).unwrap();
        assert_eq!(kept.remote_id.as_deref(), Some("77"));
        assert!(kept.secret.is_empty(), "the row keeps no secret");
    }
}
