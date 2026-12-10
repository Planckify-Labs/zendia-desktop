// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Settings -> Downloads in the core: network preferences, capture rules, site rules and logins, the keychain, and
//! the network status DownloadServer reports.

use super::StubBackend;
use crate::commands::{Command, CommandError, CommandResult};
use crate::download_prefs::{
    self, CaptureDecision, CaptureOffer, DownloadNetworkStatus, DownloadPrefs, MANUAL_PROXY_SECRET_KEY,
    NetworkTestOutcome, SecretStore,
};
use crate::events::Event;
use std::path::PathBuf;
use std::sync::Arc;
use zendia_download_protocol::{
    DownloadSpec, LearnedHostCapInfo, NetworkAdapterInfo, NetworkConfigSpec, NetworkTestKind,
};

impl StubBackend {
    /// Loads the download preferences at startup and remembers where to save them.
    pub fn apply_download_prefs(&self, path: Option<PathBuf>, prefs: DownloadPrefs) {
        {
            let mut state = self.lock_state();
            state.download_prefs_path = path;
            state.model.download_prefs = prefs.clone();
        }
        self.bus.publish(Event::DownloadPrefsChanged { prefs });
    }

    /// Attaches the keychain (or its private-file fallback).
    pub fn set_secret_store(&self, store: Arc<dyn SecretStore>) {
        let location = store.location();
        *self.secret_store.lock().unwrap_or_else(|e| e.into_inner()) = Some(store);
        self.update_network_status(|status| status.secret_location = location);
    }

    pub(super) fn secrets(&self) -> Option<Arc<dyn SecretStore>> {
        self.secret_store.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The network settings for DownloadServer, the proxy password read from the keychain.
    pub fn download_network_config(&self) -> NetworkConfigSpec {
        let prefs = self.lock_state().model.download_prefs.clone();
        let secrets = self.secrets();
        download_prefs::network_config_for_server(&prefs, secrets.as_deref())
    }

    /// Completes a download's spec from Settings: its site rule, its site login (the password from the keychain),
    /// and the FTP and date settings.
    pub fn prepare_download_spec(&self, spec: &mut DownloadSpec) {
        let prefs = self.lock_state().model.download_prefs.clone();
        let secrets = self.secrets();
        download_prefs::apply_to_spec(&prefs, spec, secrets.as_deref());
    }

    /// Decides whether Zendia's engine takes a page download, by the capture rules.
    pub fn decide_page_download_capture(&self, offer: CaptureOffer) -> CaptureDecision {
        let rules = self.lock_state().model.download_prefs.capture.clone();
        download_prefs::decide_capture(&rules, &offer)
    }

    /// A link clicked with a capture key: `force` downloads it with the engine, otherwise the browser keeps it.
    pub(super) fn download_link_clicked(&self, tab_id: crate::model::TabId, url: String, force: bool) {
        if force {
            let is_private = {
                let state = self.lock_state();
                state.is_private || state.model.private_tabs.contains(&tab_id)
            };
            let _ = self.handle_library_media_command(Command::DownloadAddFromPage {
                tab_id: Some(tab_id),
                url,
                referrer: None,
                suggested_filename: None,
                cookie_header: None,
                user_agent: None,
                is_private,
                save_as: false,
            });
        } else if let Some(source) = self.current_download_source() {
            let _ = source.hand_to_browser(Some(tab_id), &url);
        }
    }

    /// DownloadServer's report of adapters, the bound adapter and learned host limits.
    pub fn feed_download_network_status(
        &self,
        adapters: Vec<NetworkAdapterInfo>,
        bound_interface: Option<String>,
        bound_interface_up: bool,
        reason: Option<String>,
        learned_hosts: Vec<LearnedHostCapInfo>,
    ) {
        self.update_network_status(|status| {
            status.adapters = adapters;
            status.bound_interface = bound_interface;
            status.bound_interface_up = bound_interface_up;
            status.reason = reason;
            status.learned_hosts = learned_hosts
                .into_iter()
                .map(|h| (h.host, h.limit, h.expires_at_unix))
                .collect();
        });
    }

    /// The result of a "Test" in Settings.
    pub fn feed_download_network_test(
        &self,
        request_id: u64,
        is_dns: bool,
        ok: bool,
        latency_ms: Option<u64>,
        detail: String,
    ) {
        self.update_network_status(|status| {
            let slot = if is_dns {
                &mut status.last_dns_test
            } else {
                &mut status.last_proxy_test
            };
            if slot.as_ref().is_some_and(|t| t.request_id == request_id) || slot.is_none() {
                *slot = Some(NetworkTestOutcome {
                    request_id,
                    running: false,
                    ok,
                    latency_ms,
                    detail,
                });
            }
        });
    }

    pub(super) fn update_network_status(&self, change: impl FnOnce(&mut DownloadNetworkStatus)) {
        let status = {
            let mut state = self.lock_state();
            change(&mut state.model.download_network);
            state.model.download_network.clone()
        };
        self.bus.publish(Event::DownloadNetworkStatusChanged { status });
    }

    /// Saves, publishes, and (for network changes) tells DownloadServer.
    fn commit_prefs(&self, change: impl FnOnce(&mut DownloadPrefs), network_changed: bool) -> CommandResult {
        let (prefs, path) = {
            let mut state = self.lock_state();
            change(&mut state.model.download_prefs);
            (state.model.download_prefs.clone(), state.download_prefs_path.clone())
        };
        if let Some(path) = path {
            download_prefs::save_download_prefs(&path, &prefs)
                .map_err(|e| CommandError::Failed(format!("Could not save the download settings: {e}")))?;
        }
        self.bus.publish(Event::DownloadPrefsChanged { prefs });
        if network_changed && let Some(source) = self.current_download_source() {
            source.apply_network_config(self.download_network_config())?;
        }
        Ok(())
    }

    pub(super) fn handle_download_prefs_command(&self, command: Command) -> CommandResult {
        match command {
            Command::DownloadPrefsSetNetwork { network } => {
                let mut network = *network;
                network.manual_proxy.password = None;
                network.default_connections = network.default_connections.clamp(1, 128);
                network.max_auto_retries = network.max_auto_retries.min(100);
                network.stall_timeout_secs = network.stall_timeout_secs.clamp(2, 600);
                self.commit_prefs(|p| p.network = network, true)
            }
            Command::DownloadPrefsSetProxyPassword { password } => {
                let secrets = self.secrets().ok_or_else(no_keychain)?;
                match password {
                    Some(pw) => secrets
                        .set(MANUAL_PROXY_SECRET_KEY, "Zendia download proxy", &pw)
                        .map_err(CommandError::Failed)?,
                    None => secrets.delete(MANUAL_PROXY_SECRET_KEY).map_err(CommandError::Failed)?,
                }
                self.commit_prefs(|_| {}, true)
            }
            Command::DownloadPrefsSetCapture { capture } => self.commit_prefs(|p| p.capture = *capture, false),
            Command::DownloadSiteRuleSave { rule } => {
                let mut rule = *rule;
                rule.pattern = rule.pattern.trim().to_string();
                if rule.pattern.is_empty() {
                    return Err(invalid("download.site_rule.save", "a site rule needs a site pattern"));
                }
                if let Some(conns) = rule.max_connections.as_mut() {
                    *conns = (*conns).clamp(1, 128);
                }
                rule.headers.retain(|(k, v)| {
                    !k.trim().is_empty() && !k.contains(['\r', '\n', ':']) && !v.contains(['\r', '\n'])
                });
                let proxy_changed = rule.proxy.is_some();
                self.commit_prefs(
                    |p| {
                        if rule.id == 0 {
                            rule.id = p.next_id.max(1);
                            p.next_id = rule.id + 1;
                            p.site_rules.push(rule);
                        } else if let Some(existing) = p.site_rules.iter_mut().find(|r| r.id == rule.id) {
                            *existing = rule;
                        } else {
                            p.next_id = p.next_id.max(rule.id + 1);
                            p.site_rules.push(rule);
                        }
                    },
                    proxy_changed,
                )
            }
            Command::DownloadSiteRuleRemove { id } => self.commit_prefs(|p| p.site_rules.retain(|r| r.id != id), false),
            Command::DownloadSiteLoginSave { login, password } => {
                let mut login = *login;
                login.pattern = login.pattern.trim().to_string();
                login.username = login.username.trim().to_string();
                if login.pattern.is_empty() || login.username.is_empty() {
                    return Err(invalid(
                        "download.site_login.save",
                        "a site login needs a site and a user name",
                    ));
                }
                let id = {
                    let state = self.lock_state();
                    if login.id == 0 {
                        state.model.download_prefs.next_id.max(1)
                    } else {
                        login.id
                    }
                };
                login.id = id;
                let had_password = self
                    .lock_state()
                    .model
                    .download_prefs
                    .site_logins
                    .iter()
                    .any(|l| l.id == id && l.has_password);
                match password {
                    Some(pw) if !pw.is_empty() => {
                        let secrets = self.secrets().ok_or_else(no_keychain)?;
                        secrets
                            .set(
                                &login.secret_key(),
                                &format!("Zendia download login for {}", login.pattern),
                                &pw,
                            )
                            .map_err(CommandError::Failed)?;
                        login.has_password = true;
                    }
                    Some(_) => {
                        if let Some(secrets) = self.secrets() {
                            let _ = secrets.delete(&login.secret_key());
                        }
                        login.has_password = false;
                    }
                    None => login.has_password = had_password,
                }
                self.commit_prefs(
                    |p| {
                        p.next_id = p.next_id.max(id + 1);
                        match p.site_logins.iter_mut().find(|l| l.id == id) {
                            Some(existing) => *existing = login,
                            None => p.site_logins.push(login),
                        }
                    },
                    false,
                )
            }
            Command::DownloadSiteLoginRemove { id } => {
                if let Some(secrets) = self.secrets() {
                    let key = crate::download_prefs::SiteLogin {
                        id,
                        ..Default::default()
                    }
                    .secret_key();
                    let _ = secrets.delete(&key);
                }
                self.commit_prefs(|p| p.site_logins.retain(|l| l.id != id), false)
            }
            Command::DownloadNetworkRefresh => match self.current_download_source() {
                Some(source) => source.refresh_network(),
                None => Ok(()),
            },
            Command::DownloadNetworkTest { dns, target } => {
                let config = self.download_network_config();
                let request_id = {
                    let mut state = self.lock_state();
                    let id = state.next_network_test_id;
                    state.next_network_test_id += 1;
                    id
                };
                self.update_network_status(|status| {
                    let running = Some(NetworkTestOutcome {
                        request_id,
                        running: true,
                        ok: false,
                        latency_ms: None,
                        detail: "Testing…".to_string(),
                    });
                    if dns {
                        status.last_dns_test = running;
                    } else {
                        status.last_proxy_test = running;
                    }
                });
                let kind = if dns {
                    NetworkTestKind::Dns {
                        config: Box::new(config.dns.clone()),
                        bound_interface: config.bound_interface.clone(),
                        test_host: target,
                    }
                } else {
                    NetworkTestKind::Proxy {
                        config: Box::new(config),
                        test_url: target,
                    }
                };
                match self.current_download_source() {
                    Some(source) => source.test_network(request_id, kind),
                    None => {
                        self.feed_download_network_test(
                            request_id,
                            dns,
                            false,
                            None,
                            "The download engine is not running".to_string(),
                        );
                        Ok(())
                    }
                }
            }
            Command::DownloadHostLimitClear { host } => match self.current_download_source() {
                Some(source) => source.clear_learned_host_limit(host),
                None => Ok(()),
            },
            other => Err(CommandError::Failed(format!(
                "not a download settings command: {}",
                other.name()
            ))),
        }
    }
}

fn no_keychain() -> CommandError {
    CommandError::BackendUnavailable("No keychain is available to store the password".to_string())
}

fn invalid(command: &str, message: &str) -> CommandError {
    CommandError::InvalidArgument {
        command: command.to_string(),
        message: message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use crate::BrowserCore;
    use crate::commands::Command;
    use crate::download_prefs::{CaptureDecision, CaptureOffer, SecretStore, SiteLogin};
    use crate::stub::StubBackend;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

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

    fn run(core: &StubBackend, name: &str, args: &[(&str, &str)]) {
        let args: Vec<(String, String)> = args.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let command = Command::from_name_and_args(name, &args).unwrap();
        core.invoke(command).unwrap();
    }

    #[test]
    fn site_rules_and_logins_flow_into_specs_with_secrets_from_the_keychain() {
        let core = StubBackend::new();
        let secrets = Arc::new(MemorySecrets::default());
        core.set_secret_store(secrets.clone());
        run(
            &core,
            "download.site_rule.save",
            &[(
                "rule",
                r#"{"id":0,"pattern":"files.example.org","max_connections":3,"headers":[["X-A","1"],["Bad\nName","x"]]}"#,
            )],
        );
        run(
            &core,
            "download.site_login.save",
            &[
                ("login", r#"{"id":0,"pattern":"files.example.org","username":"me"}"#),
                ("password", "pw1"),
            ],
        );
        let prefs = core.model().download_prefs;
        assert_eq!(prefs.site_rules.len(), 1);
        assert_eq!(
            prefs.site_rules[0].headers.len(),
            1,
            "a header with a line break is dropped"
        );
        let login: &SiteLogin = &prefs.site_logins[0];
        assert!(login.has_password);
        assert_ne!(login.id, prefs.site_rules[0].id);
        assert_eq!(secrets.get(&login.secret_key()).as_deref(), Some("pw1"));
        let json = serde_json::to_string(&prefs).unwrap();
        assert!(!json.contains("pw1"), "the password is not in the model");

        let mut spec = zendia_download_protocol::DownloadSpec::new("https://files.example.org/a.iso", "/tmp")
            .with_max_connections(8);
        core.prepare_download_spec(&mut spec);
        assert_eq!(spec.max_connections, 3);
        assert_eq!(spec.auth.unwrap().password, "pw1");

        // Saving without a password keeps the stored one; removing the login deletes it.
        let id = login.id.to_string();
        let login_json = format!(r#"{{"id":{id},"pattern":"files.example.org","username":"me2"}}"#);
        run(&core, "download.site_login.save", &[("login", &login_json)]);
        assert!(core.model().download_prefs.site_logins[0].has_password);
        run(&core, "download.site_login.remove", &[("id", &id)]);
        assert!(core.model().download_prefs.site_logins.is_empty());
        assert!(secrets.0.lock().unwrap().is_empty());
    }

    #[test]
    fn capture_rules_decide_page_downloads() {
        let core = StubBackend::new();
        let offer = |url: &str| CaptureOffer {
            url: url.to_string(),
            method: "GET".to_string(),
            filename: "x.zip".to_string(),
            ..CaptureOffer::default()
        };
        assert_eq!(
            core.decide_page_download_capture(offer("https://a.org/x.zip")),
            CaptureDecision::Take
        );
        run(
            &core,
            "download.prefs.set_capture",
            &[("capture", r#"{"enabled":false}"#)],
        );
        assert!(matches!(
            core.decide_page_download_capture(offer("https://a.org/y.zip")),
            CaptureDecision::Leave(_)
        ));
    }

    #[test]
    fn network_settings_are_clamped_and_tests_report_without_an_engine() {
        let core = StubBackend::new();
        run(
            &core,
            "download.prefs.set_network",
            &[(
                "network",
                r#"{"default_connections":999,"stall_timeout_secs":0,"proxy_mode":{"mode":"manual"}}"#,
            )],
        );
        let net = core.model().download_prefs.network;
        assert_eq!(net.default_connections, 128);
        assert_eq!(net.stall_timeout_secs, 2);
        run(
            &core,
            "download.network.test",
            &[("kind", "dns"), ("target", "example.com")],
        );
        let status = core.model().download_network;
        let test = status.last_dns_test.unwrap();
        assert!(!test.ok && !test.running);
        assert!(Command::from_name_and_args("download.prefs.set_network", &[("network".into(), "{".into())]).is_err());
    }
}
