// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The password manager in the core (`passwords.rs`): the encrypted store, what pages' login forms report, the save
//! and update prompts, filling, the list under login fields, and the manager's commands.

use super::StubBackend;
use crate::BrowserCore;
use crate::commands::{Command, CommandError, CommandResult};
use crate::download_prefs::SecretStore;
use crate::events::Event;
use crate::model::TabId;
use crate::passwords::{
    self, CaptureDecision, FocusedLoginField, Login, LoginDropdown, LoginDropdownEntry, LoginMatch, Logins,
    LoginsError, LoginsKey, PasswordPrompt, PasswordPromptAction, PasswordPromptKind, PasswordRules, SubmittedLogin,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use zendia_automation::{AutomationRequest, LoginFormInfo};

/// A username-only first step counts for the password page that follows within this long.
const USERNAME_STEP_KEEP: Duration = Duration::from_secs(10 * 60);

/// The password manager's working state.
#[derive(Default)]
pub(super) struct LoginsRuntime {
    path: Option<PathBuf>,
    secrets: Option<Arc<dyn SecretStore>>,
    /// The key from the keyring.
    pub(super) keyring_key: Option<LoginsKey>,
    /// The key the store is sealed with, once unlocked.
    pub(super) key: Option<LoginsKey>,
    pub(super) logins: Logins,
    /// The store could not be read: nothing is saved over it.
    pub(super) damaged: bool,
    /// Each tab's login forms, as its page last reported them.
    forms: BTreeMap<TabId, (String, Vec<LoginFormInfo>)>,
    /// A username sent alone, per tab: `(site, username, when)`.
    username_steps: BTreeMap<TabId, (String, String, Instant)>,
    /// The generated password offered to each tab while its new-password field has focus.
    generated: BTreeMap<TabId, String>,
    /// Known breaches, once fetched (`passwords.breach_alerts`).
    breaches: Vec<passwords::Breach>,
    /// Origins that called `navigator.credentials.preventSilentAccess()` this session.
    prevent_silent_access: std::collections::HashSet<String>,
    next_seq: u64,
}

impl std::fmt::Debug for LoginsRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginsRuntime")
            .field("logins", &self.logins.logins.len())
            .finish_non_exhaustive()
    }
}

impl StubBackend {
    /// Opens the logins at `path` with the key in `secrets` (made there the first time).
    pub fn attach_logins(&self, path: Option<PathBuf>, secrets: Arc<dyn SecretStore>) {
        let keyring_key = match secrets
            .get(passwords::LOGINS_KEY)
            .and_then(|k| LoginsKey::from_base64(&k))
        {
            Some(key) => Some(key),
            None => {
                let file_exists = path.as_deref().is_some_and(std::path::Path::exists);
                if file_exists {
                    // NB: The file is there but its key is gone (another keyring): keep the file, save nothing.
                    eprintln!("zendia: logins.json exists but its key is not in the keyring");
                    None
                } else {
                    // NB: Logins saved under a key that is not kept could never be read again.
                    LoginsKey::generate().ok().filter(|key| {
                        secrets
                            .set(passwords::LOGINS_KEY, "Zendia saved logins", &key.to_base64())
                            .inspect_err(|error| eprintln!("zendia: could not keep the logins' key: {error}"))
                            .is_ok()
                    })
                }
            }
        };
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let runtime = &mut state.logins_runtime;
            runtime.path = path.clone();
            runtime.secrets = Some(secrets);
            runtime.keyring_key = keyring_key.clone();
            match (&path, &keyring_key) {
                (Some(path), Some(key)) => match Logins::load(path, key, None) {
                    Ok(logins) => {
                        runtime.logins = logins;
                        runtime.key = Some(key.clone());
                    }
                    Err(LoginsError::Locked) => {
                        // NB: Read the never-save list and the lock; the logins wait for the primary password.
                        runtime.logins = Logins::default();
                        runtime.key = None;
                        runtime.damaged = false;
                    }
                    Err(error) => {
                        eprintln!("zendia: {error}");
                        runtime.damaged = true;
                    }
                },
                _ => runtime.damaged = path.as_deref().is_some_and(std::path::Path::exists),
            }
        }
        self.unseal_autofill_cards();
        self.publish_logins();
    }

    /// Takes the list of known breaches (fetched by the UI's adapter).
    pub fn feed_breaches(&self, breaches: Vec<passwords::Breach>) {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .logins_runtime
            .breaches = breaches;
        self.publish_logins();
    }

    pub(super) fn publish_logins(&self) {
        let (logins, never_save, has_primary_password, locked, breaches, alerts_on) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let runtime = &state.logins_runtime;
            let has_primary = runtime.logins.has_primary_password() || primary_password_on_disk(runtime);
            (
                runtime.logins.logins.clone(),
                runtime.logins.never_save.clone(),
                has_primary,
                runtime.key.is_none() && has_primary,
                runtime.breaches.clone(),
                state.model.settings.passwords_breach_alerts,
            )
        };
        let breached: BTreeMap<String, String> = if alerts_on {
            let base = |host: &str| self.base_domain(host);
            passwords::breached_logins(&logins, &breaches, &base)
                .into_iter()
                .map(|(guid, breach)| (guid, breach.name.clone()))
                .collect()
        } else {
            BTreeMap::new()
        };
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.logins = logins.clone();
            state.model.logins_never_save = never_save.clone();
            state.model.logins_have_primary_password = has_primary_password;
            state.model.logins_locked = locked;
            state.model.logins_breached = breached.clone();
        }
        self.bus.publish(Event::LoginsChanged {
            logins,
            never_save,
            has_primary_password,
            locked,
            breached,
        });
    }

    /// Writes the store after a change; refuses while it is locked or could not be read.
    pub(super) fn save_logins(&self) -> CommandResult {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let runtime = &state.logins_runtime;
        if runtime.damaged {
            return Err(CommandError::Failed(
                "Saved logins could not be read, so nothing is saved over them".to_string(),
            ));
        }
        let (Some(path), Some(key)) = (&runtime.path, &runtime.key) else {
            return Err(CommandError::Failed("Saved logins are locked".to_string()));
        };
        runtime.logins.save(path, key).map_err(CommandError::Failed)
    }

    /// Changes the logins with `change`, saves and tells the views.
    pub(super) fn change_logins(&self, change: impl FnOnce(&mut Logins)) -> CommandResult {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.logins_runtime.key.is_none() {
                return Err(CommandError::Failed("Saved logins are locked".to_string()));
            }
            let before: std::collections::HashMap<String, Login> = state
                .logins_runtime
                .logins
                .logins
                .iter()
                .map(|l| (l.guid.clone(), l.clone()))
                .collect();
            change(&mut state.logins_runtime.logins);
            let after_guids: std::collections::HashSet<String> = state
                .logins_runtime
                .logins
                .logins
                .iter()
                .map(|l| l.guid.clone())
                .collect();
            for old_guid in before.keys() {
                if !after_guids.contains(old_guid) {
                    state.sync_ids.mark_login_deleted(old_guid);
                }
            }
            let changed: Vec<String> = state
                .logins_runtime
                .logins
                .logins
                .iter()
                .filter(|l| before.get(&l.guid).is_none_or(|b| b != *l))
                .map(|l| l.guid.clone())
                .collect();
            for guid in changed {
                state.sync_ids.mark_login_changed(&guid);
            }
            Self::save_sync_ids_locked(&state);
        }
        let saved = self.save_logins();
        self.publish_logins();
        if saved.is_ok() {
            self.notify_sync_local_change("passwords");
        }
        saved
    }

    /// The unlocked key of the password manager, which also seals saved cards.
    pub(super) fn logins_key(&self) -> Option<LoginsKey> {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .logins_runtime
            .key
            .clone()
    }

    /// Merges logins imported from another browser or CSV file into the real encrypted logins store.
    ///
    /// If the profile's logins store has not been attached yet (for example in standalone headless tests),
    /// merges into the in-memory runtime store without requiring an on-disk key.
    pub(super) fn import_browser_logins(&self, imported: Vec<Login>) -> Result<(usize, usize), String> {
        if imported.is_empty() {
            return Ok((0, 0));
        }
        let (counts, has_key) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let has_path = state.logins_runtime.path.is_some();
            let has_key = state.logins_runtime.key.is_some();
            if has_path && !has_key {
                return Err("Saved logins are locked by a Primary Password".to_string());
            }
            let counts = passwords::merge_imported(&mut state.logins_runtime.logins.logins, imported);
            (counts, has_key)
        };
        if has_key {
            self.save_logins().map_err(|e| e.to_string())?;
        }
        self.publish_logins();
        Ok(counts)
    }

    pub(super) fn base_domain(&self, host: &str) -> String {
        self.current_tab_source()
            .and_then(|source| source.base_domain(host))
            .unwrap_or_else(|| passwords::naive_base_domain(host))
    }

    pub(super) fn toast(&self, message: &str) {
        let _ = self.invoke(Command::ToastShow {
            message: message.to_string(),
            action_label: None,
            action_command: None,
            timeout_ms: Some(3000),
        });
    }

    /// A page reported its login forms: fill when one saved login matches.
    pub(super) fn on_login_forms(&self, tab_id: TabId, origin: String, forms: Vec<LoginFormInfo>) {
        let fills: Vec<AutomationRequest> = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .logins_runtime
                .forms
                .insert(tab_id, (origin.clone(), forms.clone()));
            if state.logins_runtime.key.is_none() || !state.effective_passwords_autofill() {
                return;
            }
            let autofill = state.effective_passwords_autofill();
            let logins = state.logins_runtime.logins.logins.clone();
            drop(state);
            let base = |host: &str| self.base_domain(host);
            let matches = passwords::logins_for(&logins, &origin, None, &base);
            forms
                .iter()
                .filter(|form| form.password_ref != 0 && form.password_value.is_empty() && form.new_password_ref == 0)
                .filter_map(|form| {
                    let typed = form.username_value.trim();
                    let chosen: Vec<&(&Login, LoginMatch)> = if typed.is_empty() {
                        matches.iter().collect()
                    } else {
                        matches.iter().filter(|(login, _)| login.username == typed).collect()
                    };
                    if !passwords::autofills(&origin, chosen.len(), autofill) {
                        return None;
                    }
                    let login = chosen[0].0;
                    Some(AutomationRequest::LoginFill {
                        username_ref: form.username_ref,
                        password_ref: form.password_ref,
                        confirm_ref: 0,
                        username: Some(login.username.clone()),
                        password: Some(login.password.clone()),
                        overwrite: false,
                        confirm: false,
                    })
                })
                .collect()
        };
        if let Some(source) = self.current_tab_source() {
            for fill in fills {
                let _ = source.run_automation(tab_id, fill);
            }
        }
    }

    /// The first step of a login sent only a username: remember it for the password page.
    pub(super) fn on_login_username_step(&self, tab_id: TabId, origin: String, username: String) {
        let is_private = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.private_tabs.contains(&tab_id)
        };
        if is_private {
            return;
        }
        let site = passwords::host_of(&origin)
            .map(|host| self.base_domain(&host))
            .unwrap_or_default();
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .logins_runtime
            .username_steps
            .insert(tab_id, (site, username, Instant::now()));
    }

    /// A page sent a login: touch the saved one, or ask to save or update.
    pub(super) fn on_login_submitted(&self, tab_id: TabId, mut submitted: SubmittedLogin) {
        let decision = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.private_tabs.contains(&tab_id) || state.logins_runtime.key.is_none() {
                return;
            }
            if submitted.username.is_empty()
                && let Some((site, username, at)) = state.logins_runtime.username_steps.get(&tab_id).cloned()
                && at.elapsed() < USERNAME_STEP_KEEP
                && passwords::host_of(&submitted.origin).map(|host| self.base_domain(&host)) == Some(site)
            {
                submitted.username = username;
            }
            state.logins_runtime.username_steps.remove(&tab_id);
            let remember = state.effective_passwords_remember();
            let logins = state.logins_runtime.logins.clone();
            drop(state);
            let base = |host: &str| self.base_domain(host);
            passwords::capture_decision(&logins, &submitted, remember, &base)
        };
        let kind = match decision {
            CaptureDecision::Ignore => return,
            CaptureDecision::Touch { guid } => {
                let now = passwords::now_millis();
                let _ = self.change_logins(|logins| {
                    if let Some(login) = logins.logins.iter_mut().find(|l| l.guid == guid) {
                        login.time_last_used = now;
                        login.times_used += 1;
                    }
                });
                return;
            }
            CaptureDecision::Save => PasswordPromptKind::Save,
            CaptureDecision::Update { guid } => PasswordPromptKind::Update { guid },
            CaptureDecision::AddUsername { guid } => PasswordPromptKind::AddUsername { guid },
        };
        let prompt = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.logins_runtime.next_seq += 1;
            let prompt = PasswordPrompt {
                tab_id,
                seq: state.logins_runtime.next_seq,
                kind,
                host: passwords::host_of(&submitted.origin).unwrap_or_else(|| submitted.origin.clone()),
                origin: submitted.origin,
                username: submitted.username,
                password: submitted.password,
                form_action_origin: submitted.form_action_origin,
                http_realm: submitted.http_realm,
                username_field: submitted.username_field,
                password_field: submitted.password_field,
                open: true,
                created_at_millis: passwords::now_millis(),
            };
            state.model.password_prompts.insert(tab_id, prompt.clone());
            prompt
        };
        self.bus.publish(Event::PasswordPromptChanged {
            tab_id,
            prompt: Some(prompt),
        });
    }

    /// Handles `navigator.credentials.{get,store,preventSilentAccess}` requests for `PasswordCredential`
    /// (`zendia_page_request` kinds `"credentials.get"`, `"credentials.store"`, `"credentials.preventSilentAccess"`).
    pub fn feed_credentials_request(&self, tab_id: TabId, kind: &str, details_json: &str) -> String {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(details_json) else {
            return "{}".to_string();
        };
        let text = |key: &str| value.get(key).and_then(serde_json::Value::as_str).unwrap_or_default();
        let flag = |key: &str| value.get(key).and_then(serde_json::Value::as_bool).unwrap_or(false);
        let origin = crate::site_info::origin_for_url(text("origin"));
        if !flag("secure") || origin.is_empty() {
            return "{}".to_string();
        }
        match kind {
            "credentials.preventSilentAccess" => {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.logins_runtime.prevent_silent_access.insert(origin);
                "{}".to_string()
            }
            "credentials.store" => {
                if !flag("sameOriginWithAncestors") {
                    return "{}".to_string();
                }
                let username = text("id").to_string();
                let password = text("password").to_string();
                if password.is_empty() {
                    return "{}".to_string();
                }
                {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.logins_runtime.prevent_silent_access.remove(&origin);
                }
                self.on_login_submitted(
                    tab_id,
                    SubmittedLogin {
                        origin,
                        username,
                        password,
                        old_password: None,
                        form_action_origin: None,
                        http_realm: None,
                        username_field: String::new(),
                        password_field: String::new(),
                    },
                );
                "{}".to_string()
            }
            "credentials.get" => {
                if !flag("sameOriginWithAncestors") {
                    return "{}".to_string();
                }
                let mediation = text("mediation");
                // `required` and `conditional` never resolve silently without explicit user mediation.
                if matches!(mediation, "required" | "conditional") {
                    return "{}".to_string();
                }
                let (logins, autofill) = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if state.model.private_tabs.contains(&tab_id)
                        || state.logins_runtime.key.is_none()
                        || state.logins_runtime.prevent_silent_access.contains(&origin)
                    {
                        return "{}".to_string();
                    }
                    (
                        state.logins_runtime.logins.logins.clone(),
                        state.effective_passwords_autofill(),
                    )
                };
                if !autofill {
                    return "{}".to_string();
                }
                let base = |host: &str| self.base_domain(host);
                let matches = passwords::logins_for(&logins, &origin, None, &base);
                if matches.len() != 1 {
                    return "{}".to_string();
                }
                let login = matches[0].0;
                if login.username.is_empty() || login.password.is_empty() {
                    return "{}".to_string();
                }
                serde_json::json!({
                    "id": login.username,
                    "password": login.password,
                })
                .to_string()
            }
            _ => "{}".to_string(),
        }
    }

    /// The tab began loading a page: a folded prompt older than Firefox's 10 seconds goes, an open one stays.
    pub(super) fn on_login_page_change(&self, tab_id: TabId) {
        let (removed, had_focused) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.logins_runtime.forms.remove(&tab_id);
            state.logins_runtime.generated.remove(&tab_id);
            let had_focused = state.model.focused_login_fields.remove(&tab_id).is_some();
            let stale = state.model.password_prompts.get(&tab_id).is_some_and(|prompt| {
                !prompt.open && passwords::now_millis() - prompt.created_at_millis > passwords::PROMPT_KEEP_MILLIS
            });
            if stale {
                state.model.password_prompts.remove(&tab_id);
            }
            (stale, had_focused)
        };
        if had_focused {
            self.bus
                .publish(Event::FocusedLoginFieldChanged { tab_id, field: None });
        }
        if removed {
            self.bus.publish(Event::PasswordPromptChanged { tab_id, prompt: None });
        }
        self.close_login_dropdown_of(tab_id);
    }

    fn set_focused_login_field(&self, tab_id: TabId, field: Option<FocusedLoginField>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let changed = match &field {
                Some(f) => {
                    if state.model.focused_login_fields.get(&tab_id) == Some(f) {
                        false
                    } else {
                        state.model.focused_login_fields.insert(tab_id, f.clone());
                        true
                    }
                }
                None => state.model.focused_login_fields.remove(&tab_id).is_some(),
            };
            if !changed {
                return;
            }
        }
        self.bus.publish(Event::FocusedLoginFieldChanged { tab_id, field });
    }

    pub(super) fn on_login_context_clear(&self, tab_id: TabId) {
        self.set_focused_login_field(tab_id, None);
        self.close_login_dropdown_of(tab_id);
    }

    /// A login field took focus or was right-clicked: offer saved logins or a generated password for a new one.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn on_login_field_focus(
        &self,
        tab_id: TabId,
        origin: String,
        role: String,
        field_ref: u64,
        username_ref: u64,
        password_ref: u64,
        confirm_ref: u64,
        anchor: (i32, i32, i32, i32),
        value: String,
        rules: String,
        max_length: u32,
        context_menu: bool,
    ) {
        let base = |host: &str| self.base_domain(host);
        let (focused, dropdown) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let new_password = role == "new_password";
            let resolved_password_ref = if new_password && password_ref == 0 {
                field_ref
            } else {
                password_ref
            };
            if state.logins_runtime.key.is_none() {
                let locked = state.model.logins_locked;
                let allow_autofill = state.effective_passwords_autofill();
                state.logins_runtime.next_seq += 1;
                let seq = state.logins_runtime.next_seq;
                drop(state);
                let focused = FocusedLoginField {
                    origin,
                    role: role.clone(),
                    field_ref,
                    username_ref,
                    password_ref: resolved_password_ref,
                    confirm_ref,
                    password_rules: rules,
                    max_length,
                    matching_logins: Vec::new(),
                };
                self.set_focused_login_field(tab_id, Some(focused));
                if context_menu || !allow_autofill {
                    self.close_login_dropdown_of(tab_id);
                    return;
                }
                if locked && role != "new_password" {
                    self.set_login_dropdown(Some(LoginDropdown {
                        tab_id,
                        seq,
                        entries: vec![LoginDropdownEntry::Unlock],
                        selected: None,
                        anchor,
                        field_ref,
                        username_ref,
                        password_ref: resolved_password_ref,
                        confirm_ref: 0,
                        new_password: false,
                        footer: passwords::DropdownFooter::None,
                        field_name: String::new(),
                    }));
                }
                return;
            }
            let allow_autofill = state.effective_passwords_autofill();
            let generate = state.effective_passwords_generate();
            let logins = state.logins_runtime.logins.logins.clone();
            let generated = if !context_menu && new_password && generate && value.is_empty() {
                let password = state
                    .logins_runtime
                    .generated
                    .entry(tab_id)
                    .or_insert_with(|| {
                        let rules = PasswordRules::parse(&rules);
                        passwords::generate_password(&rules, (max_length > 0).then_some(max_length as usize))
                    })
                    .clone();
                Some(password)
            } else {
                None
            };
            state.logins_runtime.next_seq += 1;
            let seq = state.logins_runtime.next_seq;
            drop(state);
            let matching_all = passwords::logins_for(&logins, &origin, None, &base);
            let matching_logins = matching_all
                .iter()
                .map(|(login, how)| {
                    let user = if login.username.is_empty() {
                        "No username".to_string()
                    } else {
                        login.username.clone()
                    };
                    let label = if *how != LoginMatch::Exact {
                        format!("{user} ({})", login.display_host())
                    } else {
                        user
                    };
                    (login.guid.clone(), label)
                })
                .collect();
            let focused = FocusedLoginField {
                origin: origin.clone(),
                role: role.clone(),
                field_ref,
                username_ref,
                password_ref: resolved_password_ref,
                confirm_ref,
                password_rules: rules,
                max_length,
                matching_logins,
            };
            if context_menu {
                (focused, None)
            } else {
                let mut entries: Vec<LoginDropdownEntry> = if new_password || !allow_autofill {
                    Vec::new()
                } else {
                    let typed = value.trim().to_lowercase();
                    matching_all
                        .into_iter()
                        // NB: In the username field, what is typed narrows the list, as Firefox's autocomplete does.
                        .filter(|(login, _)| role != "username" || login.username.to_lowercase().starts_with(&typed))
                        .map(|(login, how)| LoginDropdownEntry::Login {
                            guid: login.guid.clone(),
                            username: login.username.clone(),
                            from: (how != LoginMatch::Exact).then(|| login.display_host()),
                        })
                        .collect()
                };
                if let Some(password) = generated {
                    entries.push(LoginDropdownEntry::Generated { password });
                }
                let dropdown = (!entries.is_empty()).then_some(LoginDropdown {
                    tab_id,
                    seq,
                    entries,
                    selected: None,
                    anchor,
                    field_ref,
                    username_ref,
                    password_ref: resolved_password_ref,
                    confirm_ref,
                    new_password,
                    footer: passwords::DropdownFooter::ManagePasswords,
                    field_name: String::new(),
                });
                (focused, dropdown)
            }
        };
        self.set_focused_login_field(tab_id, Some(focused));
        self.set_login_dropdown(dropdown);
    }

    pub(super) fn on_login_field_blur(&self, tab_id: TabId) {
        self.close_login_dropdown_of(tab_id);
    }

    /// Yields the built-in login/autofill/form-history dropdown whenever an extension overlay (e.g. a password
    /// manager's inline popup) covers the focused field's dropdown zone.
    pub(super) fn on_field_overlay_changed(&self, tab_id: TabId, field_ref: u64, obscured: bool) {
        let should_close = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(focused) = state.autofill_runtime.focused.as_mut()
                && focused.tab_id == tab_id
                && (field_ref == 0 || focused.field.field_ref == field_ref)
            {
                focused.overlay_obscured = obscured;
            }
            obscured
                && state.model.login_dropdown.as_ref().is_some_and(|dropdown| {
                    dropdown.tab_id == tab_id && (field_ref == 0 || dropdown.field_ref == field_ref)
                })
        };
        if should_close {
            self.set_login_dropdown(None);
        }
    }

    /// Moves the open login/autofill dropdown when its focused field shifts (scroll, resize, or CSS transition).
    pub(super) fn on_field_anchor_changed(&self, tab_id: TabId, field_ref: u64, anchor: (i32, i32, i32, i32)) {
        let updated = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(focused) = state.autofill_runtime.focused.as_mut()
                && focused.tab_id == tab_id
                && focused.field.field_ref == field_ref
            {
                focused.anchor = anchor;
            }
            if let Some(dropdown) = state.model.login_dropdown.as_mut()
                && dropdown.tab_id == tab_id
                && dropdown.field_ref == field_ref
                && dropdown.anchor != anchor
            {
                dropdown.anchor = anchor;
                Some(dropdown.clone())
            } else {
                None
            }
        };
        if let Some(dropdown) = updated {
            self.bus.publish(Event::LoginDropdownChanged {
                dropdown: Some(dropdown),
            });
        }
    }

    fn close_login_dropdown_of(&self, tab_id: TabId) {
        let open = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .login_dropdown
            .as_ref()
            .is_some_and(|dropdown| dropdown.tab_id == tab_id);
        if open {
            self.set_login_dropdown(None);
        }
    }

    pub(super) fn set_login_dropdown(&self, dropdown: Option<LoginDropdown>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.login_dropdown == dropdown {
                return;
            }
            state.model.login_dropdown = dropdown.clone();
        }
        self.bus.publish(Event::LoginDropdownChanged { dropdown });
    }

    pub(super) fn handle_passwords_command(&self, command: Command) -> CommandResult {
        match command {
            Command::PasswordsOpen => self.invoke(Command::LibraryOpen {
                section: Some(crate::library::LibrarySection::Passwords),
            }),
            Command::PasswordPromptShow { tab_id, open } => {
                let tab_id = self.resolve_prompt_tab(tab_id, "password.prompt.show")?;
                let prompt = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(prompt) = state.model.password_prompts.get_mut(&tab_id) else {
                        return Ok(());
                    };
                    if prompt.open == open {
                        return Ok(());
                    }
                    prompt.open = open;
                    // NB: Folding restarts the clock, as Firefox's dismissed doorhanger keeps its own timeout.
                    prompt.created_at_millis = passwords::now_millis();
                    prompt.clone()
                };
                self.bus.publish(Event::PasswordPromptChanged {
                    tab_id,
                    prompt: Some(prompt),
                });
                Ok(())
            }
            Command::PasswordPromptAnswer {
                tab_id,
                action,
                username,
                password,
            } => self.answer_password_prompt(tab_id, action, username, password),
            Command::LoginSave {
                guid,
                origin,
                username,
                password,
            } => {
                let origin = passwords::origin_of(&origin)
                    .or_else(|| passwords::origin_of(&format!("https://{origin}")))
                    .ok_or_else(|| CommandError::InvalidArgument {
                        command: "login.save".to_string(),
                        message: format!("{origin:?} is not a web address"),
                    })?;
                if password.is_empty() {
                    return Err(CommandError::InvalidArgument {
                        command: "login.save".to_string(),
                        message: "a login needs a password".to_string(),
                    });
                }
                let now = passwords::now_millis();
                self.change_logins(|logins| {
                    match guid
                        .as_deref()
                        .and_then(|guid| logins.logins.iter_mut().find(|l| l.guid == guid))
                    {
                        Some(login) => {
                            if login.password != password {
                                login.time_password_changed = now;
                            }
                            login.origin = origin;
                            login.username = username;
                            login.password = password;
                        }
                        None => logins.logins.push(new_login(origin, username, password, now)),
                    }
                })
            }
            Command::LoginRemove { guid } => self.change_logins(|logins| logins.logins.retain(|l| l.guid != guid)),
            Command::LoginsRemoveAll => self.change_logins(|logins| logins.logins.clear()),
            Command::LoginNeverSaveRemove { origin } => self.change_logins(|logins| {
                logins.never_save.remove(&origin);
            }),
            Command::LoginsImport { path } => {
                let text = std::fs::read_to_string(&path)
                    .map_err(|error| CommandError::Failed(format!("Could not read {path}: {error}")))?;
                let imported = passwords::import_csv(&text).map_err(CommandError::Failed)?;
                let mut counts = (0, 0);
                self.change_logins(|logins| counts = passwords::merge_imported(&mut logins.logins, imported))?;
                self.toast(&format!(
                    "Imported {} new {} and updated {}",
                    counts.0,
                    if counts.0 == 1 { "login" } else { "logins" },
                    counts.1
                ));
                Ok(())
            }
            Command::LoginsExport { path } => {
                let csv = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if state.logins_runtime.key.is_none() {
                        return Err(CommandError::Failed("Saved logins are locked".to_string()));
                    }
                    passwords::export_csv(&state.logins_runtime.logins.logins)
                };
                passwords::write_private(std::path::Path::new(&path), csv.as_bytes())
                    .map_err(|error| CommandError::Failed(format!("Could not write {path}: {error}")))?;
                self.toast("Logins exported");
                Ok(())
            }
            Command::LoginDropdownMove { delta } => {
                let dropdown = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(mut dropdown) = state.model.login_dropdown.clone() else {
                        return Ok(());
                    };
                    // NB: The rows, then the footer when there is one.
                    let rows =
                        dropdown.entries.len() as i32 + i32::from(dropdown.footer != passwords::DropdownFooter::None);
                    let at = match dropdown.selected {
                        None if delta >= 0 => 0,
                        None => rows - 1,
                        Some(at) => (at as i32 + delta).rem_euclid(rows),
                    };
                    dropdown.selected = Some(at as usize);
                    dropdown
                };
                self.set_login_dropdown(Some(dropdown));
                Ok(())
            }
            Command::LoginDropdownPick { index } => self.pick_login_dropdown(index),
            Command::LoginDropdownClose => {
                self.set_login_dropdown(None);
                Ok(())
            }
            Command::LoginGeneratePassword { tab_id } => self.generate_password_for_tab(tab_id),
            Command::LoginFillSaved { tab_id, guid } => self.fill_saved_login_for_tab(tab_id, &guid),
            Command::PasswordsSetPrimary { current, new } => self.set_primary_password(current, new),
            Command::PasswordsUnlock { password } => self.unlock_logins(&password),
            other => Err(CommandError::UnknownCommand(other.name().to_string())),
        }
    }

    fn resolve_prompt_tab(&self, tab_id: Option<TabId>, command: &str) -> Result<TabId, CommandError> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        tab_id
            .or(state.model.active_tab)
            .ok_or_else(|| CommandError::TargetNotFound {
                command: command.to_string(),
                target: "active tab".to_string(),
            })
    }

    fn answer_password_prompt(
        &self,
        tab_id: Option<TabId>,
        action: PasswordPromptAction,
        username: Option<String>,
        password: Option<String>,
    ) -> CommandResult {
        let tab_id = self.resolve_prompt_tab(tab_id, "password.prompt.answer")?;
        let Some(prompt) = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .password_prompts
            .remove(&tab_id)
        else {
            return Ok(());
        };
        self.bus.publish(Event::PasswordPromptChanged { tab_id, prompt: None });
        let username = username.unwrap_or_else(|| prompt.username.clone());
        let password = password
            .filter(|password| !password.is_empty())
            .unwrap_or_else(|| prompt.password.clone());
        let now = passwords::now_millis();
        match action {
            PasswordPromptAction::NotNow => Ok(()),
            PasswordPromptAction::Never => self.change_logins(|logins| {
                logins.never_save.insert(prompt.origin.clone());
            }),
            PasswordPromptAction::Remove => {
                let PasswordPromptKind::Update { guid } = &prompt.kind else {
                    return Ok(());
                };
                let guid = guid.clone();
                self.change_logins(|logins| logins.logins.retain(|l| l.guid != guid))?;
                self.toast("Password removed!");
                Ok(())
            }
            PasswordPromptAction::Save | PasswordPromptAction::Update => {
                let target = match &prompt.kind {
                    PasswordPromptKind::Save => None,
                    PasswordPromptKind::Update { guid } | PasswordPromptKind::AddUsername { guid } => {
                        Some(guid.clone())
                    }
                };
                let updated = target.is_some();
                self.change_logins(|logins| {
                    // NB: Saving a username that already has a login updates that one instead of adding a twin.
                    let existing = target.as_deref().map(str::to_string).or_else(|| {
                        logins
                            .logins
                            .iter()
                            .find(|l| {
                                l.origin == prompt.origin && l.http_realm == prompt.http_realm && l.username == username
                            })
                            .map(|l| l.guid.clone())
                    });
                    match existing.and_then(|guid| logins.logins.iter_mut().find(|l| l.guid == guid)) {
                        Some(login) => {
                            if login.password != password {
                                login.time_password_changed = now;
                            }
                            login.username = username.clone();
                            login.password = password.clone();
                            login.time_last_used = now;
                            login.times_used += 1;
                        }
                        None => {
                            let mut login = new_login(prompt.origin.clone(), username.clone(), password.clone(), now);
                            login.form_action_origin = prompt.form_action_origin.clone();
                            login.http_realm = prompt.http_realm.clone();
                            login.username_field = prompt.username_field.clone();
                            login.password_field = prompt.password_field.clone();
                            logins.logins.push(login);
                        }
                    }
                })?;
                if updated {
                    self.toast("Password updated");
                }
                Ok(())
            }
        }
    }

    fn pick_login_dropdown(&self, index: Option<usize>) -> CommandResult {
        let Some(dropdown) = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .login_dropdown
            .clone()
        else {
            return Ok(());
        };
        let Some(at) = index.or(dropdown.selected) else {
            return Ok(());
        };
        self.set_login_dropdown(None);
        if at >= dropdown.entries.len() {
            return match dropdown.footer {
                passwords::DropdownFooter::ManagePasswords => self.invoke(Command::PasswordsOpen),
                passwords::DropdownFooter::ManageAddresses | passwords::DropdownFooter::ManageCards => {
                    self.invoke(Command::LibraryOpen {
                        section: Some(crate::library::LibrarySection::Passwords),
                    })
                }
                passwords::DropdownFooter::None => Ok(()),
            };
        }
        let tab_id = dropdown.tab_id;
        let request = match &dropdown.entries[at] {
            entry @ (LoginDropdownEntry::Address { .. }
            | LoginDropdownEntry::Card { .. }
            | LoginDropdownEntry::History { .. }) => return self.pick_autofill_entry(&dropdown, entry.clone()),
            LoginDropdownEntry::Unlock => {
                return self.invoke(Command::SettingsOpen {
                    group: Some(crate::settings::SettingsGroupId::Passwords),
                });
            }
            LoginDropdownEntry::Login { guid, .. } => {
                let Some(req) = self.fill_saved_login_request(guid, dropdown.username_ref, dropdown.password_ref)
                else {
                    return Ok(());
                };
                req
            }
            LoginDropdownEntry::Generated { password } => self.apply_generated_password(
                tab_id,
                "",
                dropdown.field_ref,
                dropdown.username_ref,
                dropdown.password_ref,
                dropdown.confirm_ref,
                password.clone(),
            ),
        };
        match self.current_tab_source() {
            Some(source) => source.run_automation(tab_id, request),
            None => Ok(()),
        }
    }

    fn fill_saved_login_request(&self, guid: &str, username_ref: u64, password_ref: u64) -> Option<AutomationRequest> {
        let login = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .logins_runtime
                .logins
                .logins
                .iter()
                .find(|l| l.guid == guid)
                .cloned()
        }?;
        let now = passwords::now_millis();
        let used = login.guid.clone();
        let _ = self.change_logins(|logins| {
            if let Some(login) = logins.logins.iter_mut().find(|l| l.guid == used) {
                login.time_last_used = now;
                login.times_used += 1;
            }
        });
        Some(AutomationRequest::LoginFill {
            username_ref,
            password_ref,
            confirm_ref: 0,
            username: Some(login.username),
            password: Some(login.password),
            overwrite: true,
            confirm: false,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_generated_password(
        &self,
        tab_id: TabId,
        origin_hint: &str,
        field_ref: u64,
        username_ref: u64,
        password_ref: u64,
        confirm_ref: u64,
        password: String,
    ) -> AutomationRequest {
        // A generated password is saved best-effort at once (Firefox's `generatedPasswordFilled`), without aborting fill
        // if storage is unavailable or read-only.
        let (origin, username, has_key) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let origin = state
                .model
                .tab(tab_id)
                .and_then(|tab| passwords::origin_of(&tab.url))
                .or_else(|| passwords::origin_of(origin_hint))
                .unwrap_or_default();
            let username = state
                .logins_runtime
                .forms
                .get(&tab_id)
                .and_then(|(_, forms)| {
                    forms.iter().find(|form| {
                        (password_ref != 0 && form.new_password_ref == password_ref)
                            || (field_ref != 0
                                && (form.new_password_ref == field_ref || form.password_ref == field_ref))
                            || (username_ref != 0 && form.username_ref == username_ref)
                    })
                })
                .map(|form| form.username_value.clone())
                .filter(|u| !u.is_empty())
                .or_else(|| {
                    let site = passwords::host_of(&origin).map(|host| self.base_domain(&host))?;
                    state
                        .logins_runtime
                        .username_steps
                        .get(&tab_id)
                        .filter(|(step_site, _, at)| *step_site == site && at.elapsed() <= USERNAME_STEP_KEEP)
                        .map(|(_, user, _)| user.clone())
                })
                .unwrap_or_default();
            (origin, username, state.logins_runtime.key.is_some())
        };
        if !origin.is_empty() && has_key {
            let now = passwords::now_millis();
            let password_saved = password.clone();
            if self
                .change_logins(|logins| {
                    logins.logins.push(new_login(origin, username, password_saved, now));
                })
                .is_ok()
            {
                self.toast("Password saved");
            }
        }
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .logins_runtime
            .generated
            .remove(&tab_id);
        let fill_password_ref = if password_ref != 0 { password_ref } else { field_ref };
        let fill_confirm_ref = if confirm_ref != fill_password_ref {
            confirm_ref
        } else {
            0
        };
        AutomationRequest::LoginFill {
            username_ref: 0,
            password_ref: fill_password_ref,
            confirm_ref: fill_confirm_ref,
            username: None,
            password: Some(password),
            overwrite: true,
            confirm: true,
        }
    }

    fn generate_password_for_tab(&self, tab_id: Option<TabId>) -> CommandResult {
        let tab_id = self.resolve_prompt_tab(tab_id, "login.generate_password")?;
        self.close_login_dropdown_of(tab_id);
        let (focused, password) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(focused) = state.model.focused_login_fields.get(&tab_id).cloned() else {
                return Ok(());
            };
            let password = state
                .logins_runtime
                .generated
                .entry(tab_id)
                .or_insert_with(|| {
                    let rules = PasswordRules::parse(&focused.password_rules);
                    passwords::generate_password(
                        &rules,
                        (focused.max_length > 0).then_some(focused.max_length as usize),
                    )
                })
                .clone();
            (focused, password)
        };
        let request = self.apply_generated_password(
            tab_id,
            &focused.origin,
            focused.field_ref,
            focused.username_ref,
            focused.password_ref,
            focused.confirm_ref,
            password,
        );
        match self.current_tab_source() {
            Some(source) => source.run_automation(tab_id, request),
            None => Ok(()),
        }
    }

    fn fill_saved_login_for_tab(&self, tab_id: Option<TabId>, guid: &str) -> CommandResult {
        let tab_id = self.resolve_prompt_tab(tab_id, "login.fill_saved")?;
        self.close_login_dropdown_of(tab_id);
        let focused = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.focused_login_fields.get(&tab_id).cloned()
        };
        let Some(focused) = focused else {
            return Ok(());
        };
        let password_ref = if focused.password_ref != 0 {
            focused.password_ref
        } else {
            focused.field_ref
        };
        let Some(request) = self.fill_saved_login_request(guid, focused.username_ref, password_ref) else {
            return Ok(());
        };
        match self.current_tab_source() {
            Some(source) => source.run_automation(tab_id, request),
            None => Ok(()),
        }
    }

    fn set_primary_password(&self, current: Option<String>, new: Option<String>) -> CommandResult {
        let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let state = &mut *guard;
        let runtime = &mut state.logins_runtime;
        let Some(keyring_key) = runtime.keyring_key.clone() else {
            return Err(CommandError::Failed("Saved logins have no key".to_string()));
        };
        let path = runtime
            .path
            .clone()
            .ok_or_else(|| CommandError::Failed("No profile".to_string()))?;
        let mut logins = runtime.logins.clone();
        let mut cards = state.autofill_runtime.store.clone();
        if logins.has_primary_password() || primary_password_on_disk(runtime) {
            let given = current.as_deref().unwrap_or_default();
            logins = Logins::load(&path, &keyring_key, Some(given)).map_err(|error| match error {
                LoginsError::WrongPrimaryPassword | LoginsError::Locked => {
                    CommandError::Failed("The current primary password is wrong".to_string())
                }
                other => CommandError::Failed(other.to_string()),
            })?;
            if runtime.key.is_none() {
                let old_key = logins
                    .unlocked_key(&keyring_key, Some(given))
                    .map_err(|error| CommandError::Failed(error.to_string()))?;
                cards.unseal(&old_key);
            }
        }
        cards.unseal(&keyring_key);
        // NB: The two files can't change at once. In between, the cards are under the keyring's key, which opens them
        // whichever primary password a crash leaves behind.
        let has_cards = !cards.cards.is_empty();
        if has_cards && let Some(path) = &state.autofill_runtime.path {
            cards.save(path, Some(&keyring_key)).map_err(CommandError::Failed)?;
        }
        let key = logins
            .set_primary_password(new.as_deref(), &keyring_key)
            .map_err(CommandError::Failed)?;
        logins.save(&path, &key).map_err(CommandError::Failed)?;
        runtime.logins = logins;
        runtime.key = Some(key);
        runtime.damaged = false;
        state.autofill_runtime.store = cards;
        drop(guard);
        self.publish_logins();
        if has_cards {
            self.publish_autofill();
            self.save_autofill()?;
        }
        self.toast(if new.is_some() {
            "Primary password set"
        } else {
            "Primary password removed"
        });
        Ok(())
    }

    fn unlock_logins(&self, password: &str) -> CommandResult {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let runtime = &mut state.logins_runtime;
        let (Some(path), Some(keyring_key)) = (runtime.path.clone(), runtime.keyring_key.clone()) else {
            return Err(CommandError::Failed("Saved logins have no key".to_string()));
        };
        let logins = Logins::load(&path, &keyring_key, Some(password)).map_err(|error| match error {
            LoginsError::WrongPrimaryPassword => CommandError::Failed("Wrong primary password".to_string()),
            other => CommandError::Failed(other.to_string()),
        })?;
        let key = logins
            .unlocked_key(&keyring_key, Some(password))
            .map_err(|error| CommandError::Failed(error.to_string()))?;
        runtime.logins = logins;
        runtime.key = Some(key);
        drop(state);
        self.unseal_autofill_cards();
        self.publish_logins();
        Ok(())
    }

    /// The tab closed.
    pub(super) fn forget_tab_logins(&self, tab_id: TabId) {
        let had_focused = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let runtime = &mut state.logins_runtime;
            runtime.forms.remove(&tab_id);
            runtime.username_steps.remove(&tab_id);
            runtime.generated.remove(&tab_id);
            state.model.focused_login_fields.remove(&tab_id).is_some()
        };
        if had_focused {
            self.bus
                .publish(Event::FocusedLoginFieldChanged { tab_id, field: None });
        }
    }
}

fn primary_password_on_disk(runtime: &LoginsRuntime) -> bool {
    runtime.key.is_none()
        && runtime.path.as_deref().is_some_and(|path| {
            std::fs::read_to_string(path).is_ok_and(|text| text.contains("\"primaryPassword\": \""))
        })
}

pub(super) fn new_login(origin: String, username: String, password: String, now: i64) -> Login {
    Login {
        guid: passwords::new_guid(),
        origin,
        form_action_origin: None,
        http_realm: None,
        username,
        password,
        username_field: String::new(),
        password_field: String::new(),
        time_created: now,
        time_last_used: now,
        time_password_changed: now,
        times_used: 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::download_prefs::SecretStore;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemorySecrets(Mutex<BTreeMap<String, String>>);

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

    struct SilentSecrets;

    impl SecretStore for SilentSecrets {
        fn get(&self, _: &str) -> Option<String> {
            None
        }
        fn set(&self, _: &str, _: &str, _: &str) -> Result<(), String> {
            Err("The keychain does not answer".to_string())
        }
        fn delete(&self, _: &str) -> Result<(), String> {
            Err("The keychain does not answer".to_string())
        }
        fn location(&self) -> String {
            "nowhere".to_string()
        }
    }

    #[test]
    fn no_logins_are_written_under_a_key_that_is_not_kept() {
        let dir = std::env::temp_dir().join(format!("zendia-stub-logins-{}", passwords::new_guid()));
        let path = dir.join(passwords::LOGINS_FILE);
        let core = StubBackend::new();
        core.attach_logins(Some(path.clone()), Arc::new(SilentSecrets));
        let state = core.state.lock().unwrap_or_else(|error| error.into_inner());
        assert!(state.logins_runtime.key.is_none());
        assert!(state.logins_runtime.keyring_key.is_none());
        assert!(!path.exists());
    }

    fn core_with_logins() -> (StubBackend, PathBuf, Arc<MemorySecrets>) {
        let dir = std::env::temp_dir().join(format!("zendia-stub-logins-{}", passwords::new_guid()));
        let path = dir.join(passwords::LOGINS_FILE);
        let secrets = Arc::new(MemorySecrets::default());
        let core = StubBackend::new();
        core.attach_logins(Some(path.clone()), secrets.clone());
        (core, path, secrets)
    }

    fn sent(username: &str, password: &str) -> SubmittedLogin {
        SubmittedLogin {
            origin: "https://login.example.org".into(),
            form_action_origin: None,
            http_realm: None,
            username: username.into(),
            password: password.into(),
            old_password: None,
            username_field: "u".into(),
            password_field: "p".into(),
        }
    }

    #[test]
    fn a_sent_login_asks_and_saving_persists_it() {
        let (core, path, secrets) = core_with_logins();
        let tab = core.model().tabs[0].id;
        core.on_login_submitted(tab, sent("ada", "pw1"));
        let prompt = core.model().password_prompts.get(&tab).cloned().unwrap();
        assert_eq!(prompt.message(), "Save password for login.example.org?");
        core.invoke(Command::PasswordPromptAnswer {
            tab_id: Some(tab),
            action: PasswordPromptAction::Save,
            username: None,
            password: None,
        })
        .unwrap();
        assert_eq!(core.model().logins.len(), 1);
        assert!(core.model().password_prompts.is_empty());
        // A second core reads it back with the same keyring.
        let again = StubBackend::new();
        again.attach_logins(Some(path.clone()), secrets);
        assert_eq!(again.model().logins[0].username, "ada");
        // The same login again only touches it; a new password asks to update.
        core.on_login_submitted(tab, sent("ada", "pw1"));
        assert!(core.model().password_prompts.is_empty());
        assert_eq!(core.model().logins[0].times_used, 2);
        core.on_login_submitted(tab, sent("ada", "pw2"));
        assert!(matches!(
            core.model().password_prompts[&tab].kind,
            PasswordPromptKind::Update { .. }
        ));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn never_save_stops_the_prompts() {
        let (core, path, _) = core_with_logins();
        let tab = core.model().tabs[0].id;
        core.on_login_submitted(tab, sent("ada", "pw"));
        core.invoke(Command::PasswordPromptAnswer {
            tab_id: Some(tab),
            action: PasswordPromptAction::Never,
            username: None,
            password: None,
        })
        .unwrap();
        core.on_login_submitted(tab, sent("bob", "pw"));
        assert!(core.model().password_prompts.is_empty());
        assert!(core.model().logins_never_save.contains("https://login.example.org"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_username_step_completes_the_password_page() {
        let (core, path, _) = core_with_logins();
        let tab = core.model().tabs[0].id;
        core.on_login_username_step(tab, "https://login.example.org".into(), "ada@example.org".into());
        core.on_login_submitted(tab, sent("", "pw"));
        assert_eq!(core.model().password_prompts[&tab].username, "ada@example.org");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_primary_password_locks_and_unlocks() {
        let (core, path, secrets) = core_with_logins();
        core.invoke(Command::LoginSave {
            guid: None,
            origin: "https://a.test".into(),
            username: "ada".into(),
            password: "pw".into(),
        })
        .unwrap();
        core.invoke(Command::PasswordsSetPrimary {
            current: None,
            new: Some("hunter22".into()),
        })
        .unwrap();
        let fresh = StubBackend::new();
        fresh.attach_logins(Some(path.clone()), secrets);
        assert!(fresh.model().logins_locked);
        assert!(fresh.model().logins.is_empty());
        assert!(
            fresh
                .invoke(Command::PasswordsUnlock {
                    password: "nope".into()
                })
                .is_err()
        );
        fresh
            .invoke(Command::PasswordsUnlock {
                password: "hunter22".into(),
            })
            .unwrap();
        assert!(!fresh.model().logins_locked);
        assert_eq!(fresh.model().logins[0].username, "ada");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_dropdown_offers_logins_and_a_generated_password() {
        let (core, path, _) = core_with_logins();
        let tab = core.model().tabs[0].id;
        core.invoke(Command::LoginSave {
            guid: None,
            origin: "https://login.example.org".into(),
            username: "ada".into(),
            password: "pw".into(),
        })
        .unwrap();
        core.on_login_field_focus(
            tab,
            "https://login.example.org".into(),
            "username".into(),
            1,
            1,
            2,
            0,
            (0, 0, 100, 20),
            String::new(),
            String::new(),
            0,
            false,
        );
        let dropdown = core.model().login_dropdown.clone().unwrap();
        assert_eq!(dropdown.anchor, (0, 0, 100, 20));

        // Moving a different field or tab must not disturb the open dropdown.
        core.on_field_anchor_changed(tab, 999, (400, 50, 200, 40));
        assert_eq!(core.model().login_dropdown.as_ref().unwrap().anchor, (0, 0, 100, 20));

        // Moving the focused field updates the open dropdown anchor without replacing seq.
        core.on_field_anchor_changed(tab, dropdown.field_ref, (520, 180, 240, 44));
        let moved = core.model().login_dropdown.clone().unwrap();
        assert_eq!(moved.anchor, (520, 180, 240, 44));
        assert_eq!(moved.seq, dropdown.seq);
        assert_eq!(dropdown.entries.len(), 1);
        core.invoke(Command::LoginDropdownMove { delta: 1 }).unwrap();
        assert_eq!(core.model().login_dropdown.as_ref().unwrap().selected, Some(0));
        core.on_login_field_focus(
            tab,
            "https://login.example.org".into(),
            "new_password".into(),
            3,
            1,
            3,
            0,
            (0, 0, 100, 20),
            String::new(),
            "minlength: 20".into(),
            0,
            false,
        );
        let dropdown = core.model().login_dropdown.clone().unwrap();
        match &dropdown.entries[0] {
            LoginDropdownEntry::Generated { password } => assert_eq!(password.chars().count(), 20),
            other => panic!("expected a generated password, got {other:?}"),
        }
        core.invoke(Command::LoginDropdownPick { index: Some(0) }).unwrap();
        assert_eq!(core.model().logins.len(), 2, "the generated password was saved at once");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn csv_export_and_import_round_trip_through_commands() {
        let (core, path, _) = core_with_logins();
        core.invoke(Command::LoginSave {
            guid: None,
            origin: "a.test".into(),
            username: "ada".into(),
            password: "pw".into(),
        })
        .unwrap();
        let csv = path.parent().unwrap().join("export.csv");
        core.invoke(Command::LoginsExport {
            path: csv.to_string_lossy().into(),
        })
        .unwrap();
        core.invoke(Command::LoginsRemoveAll).unwrap();
        assert!(core.model().logins.is_empty());
        core.invoke(Command::LoginsImport {
            path: csv.to_string_lossy().into(),
        })
        .unwrap();
        assert_eq!(core.model().logins[0].origin, "https://a.test");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn password_credential_api_gets_stores_and_respects_prevent_silent_access() {
        let (core, path, _) = core_with_logins();
        let tab = core.model().tabs[0].id;
        core.invoke(Command::LoginSave {
            guid: None,
            origin: "https://app.example.org".into(),
            username: "ada".into(),
            password: "s3cr3t!".into(),
        })
        .unwrap();

        let get_details = r#"{"origin":"https://app.example.org","secure":true,"mediation":"optional","sameOriginWithAncestors":true}"#;
        let got: serde_json::Value =
            serde_json::from_str(&core.feed_credentials_request(tab, "credentials.get", get_details)).unwrap();
        assert_eq!(got["id"], "ada");
        assert_eq!(got["password"], "s3cr3t!");

        // preventSilentAccess blocks subsequent silent/optional gets for the origin.
        core.feed_credentials_request(
            tab,
            "credentials.preventSilentAccess",
            r#"{"origin":"https://app.example.org","secure":true}"#,
        );
        assert_eq!(core.feed_credentials_request(tab, "credentials.get", get_details), "{}");

        // Storing a credential clears preventSilentAccess and opens a save/update prompt for a new login.
        core.feed_credentials_request(
            tab,
            "credentials.store",
            r#"{"origin":"https://app.example.org","secure":true,"sameOriginWithAncestors":true,"id":"grace","password":"new-password"}"#,
        );
        assert!(core.model().password_prompts.contains_key(&tab));
        // Still only 1 saved login until prompt is accepted, and silent access is unblocked again.
        let got_after: serde_json::Value =
            serde_json::from_str(&core.feed_credentials_request(tab, "credentials.get", get_details)).unwrap();
        assert_eq!(got_after["id"], "ada");

        // Private tabs never return credentials.
        core.state.lock().unwrap().model.private_tabs.insert(tab);
        assert_eq!(core.feed_credentials_request(tab, "credentials.get", get_details), "{}");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn generated_password_fills_confirm_field_and_works_when_context_menu_triggered_or_store_locked() {
        #[derive(Default)]
        struct CaptureAutomation(Mutex<Vec<AutomationRequest>>);
        impl crate::tab_source::TabSource for CaptureAutomation {
            fn new_tab(&self, _: Option<&str>, _: Option<TabId>, _: bool) -> CommandResult {
                Ok(())
            }
            fn close_tab(&self, _: TabId, _: bool) -> CommandResult {
                Ok(())
            }
            fn activate_tab(&self, _: TabId) -> CommandResult {
                Ok(())
            }
            fn navigate_back(&self, _: TabId) -> CommandResult {
                Ok(())
            }
            fn navigate_forward(&self, _: TabId) -> CommandResult {
                Ok(())
            }
            fn reload(&self, _: TabId, _: bool) -> CommandResult {
                Ok(())
            }
            fn stop_loading(&self, _: TabId) -> CommandResult {
                Ok(())
            }
            fn load_url(&self, _: TabId, _: &str) -> CommandResult {
                Ok(())
            }
            fn run_automation(&self, _: TabId, request: AutomationRequest) -> CommandResult {
                self.0.lock().unwrap().push(request);
                Ok(())
            }
        }

        let (core, path, _) = core_with_logins();
        let src = Arc::new(CaptureAutomation::default());
        core.attach_tab_source(Arc::clone(&src) as Arc<dyn crate::tab_source::TabSource>);
        let tab = core.model().tabs[0].id;
        core.feed_tab_updated(
            tab,
            crate::tab_source::TabUpdate {
                url: Some("https://accounts.example.org/signup".into()),
                ..Default::default()
            },
        );
        core.on_login_username_step(tab, "https://accounts.example.org".into(), "ada@example.org".into());

        // Focus confirm field (ref 20) while fresh field (ref 10) is empty: password_ref stays 10, confirm_ref is 20.
        core.on_login_field_focus(
            tab,
            "https://accounts.example.org".into(),
            "new_password".into(),
            20,
            0,
            10,
            20,
            (0, 0, 100, 20),
            String::new(),
            String::new(),
            0,
            false,
        );
        core.invoke(Command::LoginDropdownPick { index: Some(0) }).unwrap();
        let sent_req = src.0.lock().unwrap().pop().unwrap();
        match sent_req {
            AutomationRequest::LoginFill {
                password_ref,
                confirm_ref,
                password: Some(pw),
                confirm: true,
                overwrite: true,
                ..
            } => {
                assert_eq!(password_ref, 10);
                assert_eq!(confirm_ref, 20);
                assert!(!pw.is_empty());
            }
            other => panic!("expected LoginFill, got {other:?}"),
        }
        assert_eq!(core.model().logins[0].username, "ada@example.org");

        // Context-menu right-click updates focused_login_fields without opening dropdown, and LoginGeneratePassword fills
        // even when no disk store is writable/unlocked.
        let bare = StubBackend::new();
        let bare_src = Arc::new(CaptureAutomation::default());
        bare.attach_tab_source(Arc::clone(&bare_src) as Arc<dyn crate::tab_source::TabSource>);
        let bare_tab = bare.model().tabs[0].id;
        bare.on_login_field_focus(
            bare_tab,
            "https://accounts.example.org".into(),
            "new_password".into(),
            10,
            0,
            10,
            20,
            (0, 0, 100, 20),
            String::new(),
            String::new(),
            0,
            true,
        );
        assert!(bare.model().login_dropdown.is_none());
        assert!(bare.model().focused_login_fields.contains_key(&bare_tab));
        bare.invoke(Command::LoginGeneratePassword { tab_id: Some(bare_tab) })
            .unwrap();
        let bare_req = bare_src.0.lock().unwrap().pop().unwrap();
        match bare_req {
            AutomationRequest::LoginFill {
                password_ref,
                confirm_ref,
                password: Some(pw),
                confirm: true,
                ..
            } => {
                assert_eq!(password_ref, 10);
                assert_eq!(confirm_ref, 20);
                assert!(!pw.is_empty());
            }
            other => panic!("expected LoginFill, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn extension_privacy_override_and_overlay_suppress_login_dropdown() {
        let (core, path, _) = core_with_logins();
        let tab = core.model().tabs[0].id;
        core.invoke(Command::LoginSave {
            guid: None,
            origin: "https://example.org".into(),
            username: "ada@example.org".into(),
            password: "secret".into(),
        })
        .unwrap();

        // Normally focuses and opens dropdown.
        core.on_login_field_focus(
            tab,
            "https://example.org".into(),
            "username".into(),
            1,
            1,
            2,
            0,
            (10, 20, 200, 30),
            String::new(),
            String::new(),
            0,
            false,
        );
        assert!(core.model().login_dropdown.is_some());

        // An extension inline overlay covering the field closes the built-in dropdown immediately.
        core.on_field_overlay_changed(tab, 1, true);
        assert!(core.model().login_dropdown.is_none());

        // Re-focusing when no overlay is present shows it again.
        core.on_login_field_focus(
            tab,
            "https://example.org".into(),
            "username".into(),
            1,
            1,
            2,
            0,
            (10, 20, 200, 30),
            String::new(),
            String::new(),
            0,
            false,
        );
        assert!(core.model().login_dropdown.is_some());

        // Extension disabling chrome.privacy.services.passwordSavingEnabled closes and suppresses it
        // while keeping focused_login_fields populated for right-click actions.
        core.feed_extension_privacy_overrides(crate::modules::ExtensionPrivacyOverrides {
            password_saving_enabled: Some(false),
            ..Default::default()
        });
        assert!(core.model().login_dropdown.is_none());

        core.on_login_field_focus(
            tab,
            "https://example.org".into(),
            "username".into(),
            1,
            1,
            2,
            0,
            (10, 20, 200, 30),
            String::new(),
            String::new(),
            0,
            false,
        );
        assert!(core.model().login_dropdown.is_none());
        assert!(core.model().focused_login_fields.contains_key(&tab));

        // Clearing the extension override restores normal behavior without modifying user settings.
        core.feed_extension_privacy_overrides(Default::default());
        core.on_login_field_focus(
            tab,
            "https://example.org".into(),
            "username".into(),
            1,
            1,
            2,
            0,
            (10, 20, 200, 30),
            String::new(),
            String::new(),
            0,
            false,
        );
        assert!(core.model().login_dropdown.is_some());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
