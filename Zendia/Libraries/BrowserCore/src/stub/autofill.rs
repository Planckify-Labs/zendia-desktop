// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Form autofill in the core (`autofill.rs`): the address and card stores, what pages' forms report, the list
//! under a focused field (saved addresses, cards, or form history), the save prompts and the manager's commands.

use super::StubBackend;
use crate::BrowserCore;
use crate::autofill::{
    self, Address, AutofillCapture, AutofillPrompt, AutofillPromptAction, AutofillStore, CreditCard, FieldKind,
    FormHistory,
    fields::{self, FormField},
};
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::Event;
use crate::model::TabId;
use crate::passwords::{DropdownFooter, LoginDropdown, LoginDropdownEntry, now_millis};
use std::collections::BTreeMap;
use std::path::PathBuf;
use zendia_automation::{AutomationRequest, FieldValue, PageField};

/// How many form history values the list shows (`browser.formfill.maxRows`... Firefox shows its popup's rows).
const HISTORY_ROWS: usize = 6;

/// The field with focus. When it is part of an address or a card: its kind, and the fields a pick fills.
#[derive(Clone, Debug)]
pub(super) struct FocusedField {
    pub(super) tab_id: TabId,
    pub(super) field: PageField,
    kind: Option<FieldKind>,
    fills: Vec<FormField>,
    pub(super) anchor: (i32, i32, i32, i32),
    /// True while an extension's inline overlay (e.g. password manager popup) covers this field's dropdown area.
    pub(super) overlay_obscured: bool,
}

#[derive(Default)]
pub(super) struct AutofillRuntime {
    pub(super) path: Option<PathBuf>,
    pub(super) history_path: Option<PathBuf>,
    pub(super) store: AutofillStore,
    pub(super) history: FormHistory,
    /// The form history's file could not be read, so what is missing from `history` was not necessarily cleared.
    pub(super) history_unread: bool,
    pub(super) focused: Option<FocusedField>,
    next_seq: u64,
}

impl std::fmt::Debug for AutofillRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutofillRuntime").finish_non_exhaustive()
    }
}

impl StubBackend {
    /// Opens the address and card store and the form history. Cards open with the password manager's key; until
    /// [`StubBackend::attach_logins`] or the primary password brings it, they stay sealed.
    pub fn attach_autofill(&self, mut path: Option<PathBuf>, history_path: Option<PathBuf>) {
        let store = match path.as_deref().map(AutofillStore::load) {
            Some(Ok(store)) => store,
            Some(Err(error)) => {
                eprintln!("zendia: autofill.json is unreadable, so nothing is saved over it: {error}");
                path = None;
                AutofillStore::default()
            }
            None => AutofillStore::default(),
        };
        let (history, history_unread) = match history_path.as_deref().map(FormHistory::load) {
            Some(Ok(history)) => (history, false),
            Some(Err(error)) => {
                eprintln!("zendia: could not read formhistory.json: {error}");
                (FormHistory::default(), true)
            }
            None => (FormHistory::default(), false),
        };
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let runtime = &mut state.autofill_runtime;
            runtime.path = path;
            runtime.history_path = history_path;
            runtime.store = store;
            runtime.history = history;
            runtime.history_unread = history_unread;
        }
        self.unseal_autofill_cards();
        self.publish_autofill();
    }

    /// Opens the cards that waited for the password manager's key, now that there is one.
    pub(super) fn unseal_autofill_cards(&self) {
        let (opened, stale) = {
            let mut guard = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let state = &mut *guard;
            let Some(key) = &state.logins_runtime.key else {
                return;
            };
            let store = &mut state.autofill_runtime.store;
            let opened = store.unseal(key);
            // NB: Zendia up to 0.3.1 left the cards under the keyring's key when a primary password was set, and a crash
            // while it is set still does.
            let stale = state
                .logins_runtime
                .keyring_key
                .as_ref()
                .is_some_and(|key| store.unseal(key));
            (opened, stale)
        };
        if stale && let Err(error) = self.save_autofill() {
            eprintln!("zendia: could not seal the saved cards again: {error}");
        }
        if opened || stale {
            self.publish_autofill();
        }
    }

    pub(super) fn publish_autofill(&self) {
        let (addresses, cards) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let addresses = state.autofill_runtime.store.addresses.clone();
            let cards = state.autofill_runtime.store.cards.clone();
            state.model.autofill_addresses = addresses.clone();
            state.model.autofill_cards = cards.clone();
            (addresses, cards)
        };
        self.bus.publish(Event::AutofillChanged { addresses, cards });
    }

    pub(super) fn save_autofill(&self) -> CommandResult {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let runtime = &state.autofill_runtime;
        let Some(path) = &runtime.path else {
            return Ok(());
        };
        let key = state.logins_runtime.key.as_ref();
        runtime.store.save(path, key).map_err(CommandError::Failed)
    }

    fn change_autofill(&self, change: impl FnOnce(&mut AutofillStore)) -> CommandResult {
        let (addr_dirty, card_dirty) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let before_addrs: std::collections::HashMap<String, Address> = state
                .autofill_runtime
                .store
                .addresses
                .iter()
                .map(|a| (a.guid.clone(), a.clone()))
                .collect();
            let before_cards: std::collections::HashMap<String, CreditCard> = state
                .autofill_runtime
                .store
                .cards
                .iter()
                .map(|c| (c.guid.clone(), c.clone()))
                .collect();
            change(&mut state.autofill_runtime.store);
            let after_addrs: std::collections::HashSet<String> = state
                .autofill_runtime
                .store
                .addresses
                .iter()
                .map(|a| a.guid.clone())
                .collect();
            let after_cards: std::collections::HashSet<String> = state
                .autofill_runtime
                .store
                .cards
                .iter()
                .map(|c| c.guid.clone())
                .collect();
            let mut addr_dirty = false;
            for g in before_addrs.keys() {
                if !after_addrs.contains(g) {
                    state.sync_ids.mark_address_deleted(g);
                    addr_dirty = true;
                }
            }
            let addr_changes: Vec<String> = state
                .autofill_runtime
                .store
                .addresses
                .iter()
                .filter(|a| before_addrs.get(&a.guid).is_none_or(|b| b != *a))
                .map(|a| a.guid.clone())
                .collect();
            for g in addr_changes {
                state.sync_ids.mark_address_changed(&g);
                addr_dirty = true;
            }
            let mut card_dirty = false;
            for g in before_cards.keys() {
                if !after_cards.contains(g) {
                    state.sync_ids.mark_card_deleted(g);
                    card_dirty = true;
                }
            }
            let card_changes: Vec<String> = state
                .autofill_runtime
                .store
                .cards
                .iter()
                .filter(|c| before_cards.get(&c.guid).is_none_or(|b| b != *c))
                .map(|c| c.guid.clone())
                .collect();
            for g in card_changes {
                state.sync_ids.mark_card_changed(&g);
                card_dirty = true;
            }
            if addr_dirty || card_dirty {
                Self::save_sync_ids_locked(&state);
            }
            (addr_dirty, card_dirty)
        };
        let saved = self.save_autofill();
        self.publish_autofill();
        if saved.is_ok() {
            if addr_dirty {
                self.notify_sync_local_change("addresses");
            }
            if card_dirty {
                self.notify_sync_local_change("creditcards");
            }
        }
        saved
    }

    pub(super) fn save_form_history(&self) {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(path) = &state.autofill_runtime.history_path
            && let Err(error) = state.autofill_runtime.history.save(path)
        {
            eprintln!("zendia: failed to save formhistory.json: {error}");
        }
    }

    /// A form field took focus: list the saved records of its kind, or what was typed in it before.
    pub(super) fn on_field_focus(
        &self,
        tab_id: TabId,
        _origin: String,
        anchor: (i32, i32, i32, i32),
        field: PageField,
        mut siblings: Vec<PageField>,
        suppress_dropdown: bool,
    ) {
        if !siblings.iter().any(|each| each.field_ref == field.field_ref) {
            siblings.push(field.clone());
        }
        let section = fields::sections(&siblings)
            .into_iter()
            .find(|section| section.field(field.field_ref).is_some());
        let kind = section
            .as_ref()
            .and_then(|section| section.field(field.field_ref))
            .map(|found| found.kind);
        let fills = section.map(|section| section.fields_to_fill()).unwrap_or_default();
        let focused = FocusedField {
            tab_id,
            field,
            kind,
            fills,
            anchor,
            overlay_obscured: suppress_dropdown,
        };
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .autofill_runtime
            .focused = Some(focused.clone());
        self.show_field_dropdown(&focused, None);
    }

    pub(super) fn on_field_input(&self, tab_id: TabId, field_ref: u64, value: String) {
        let focused = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(focused) = state.autofill_runtime.focused.as_mut() else {
                return;
            };
            if focused.tab_id != tab_id || focused.field.field_ref != field_ref {
                return;
            }
            focused.field.value = value.clone();
            focused.clone()
        };
        self.show_field_dropdown(&focused, Some(&value));
    }

    pub(super) fn on_field_blur(&self, tab_id: TabId) {
        let had = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let had = state
                .autofill_runtime
                .focused
                .as_ref()
                .is_some_and(|focused| focused.tab_id == tab_id);
            if had {
                state.autofill_runtime.focused = None;
            }
            had
        };
        let open_here = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .login_dropdown
            .as_ref()
            .is_some_and(|dropdown| dropdown.tab_id == tab_id);
        if had && open_here {
            self.set_login_dropdown(None);
        }
    }

    /// The list for the focused field: records of its kind when it has one and records exist, else form history.
    fn show_field_dropdown(&self, focused: &FocusedField, typed: Option<&str>) {
        let dropdown = if focused.overlay_obscured {
            None
        } else {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let cards_allowed = state.effective_autofill_cards();
            let addresses_allowed = state.effective_autofill_addresses();
            let form_history_allowed = state.effective_form_history();
            let typed = typed.unwrap_or(&focused.field.value).to_lowercase();
            let mut entries = Vec::new();
            let mut footer = DropdownFooter::None;
            match focused.kind {
                Some(kind) if kind.is_card() && kind != FieldKind::CcCsc && cards_allowed => {
                    for card in &state.autofill_runtime.store.cards {
                        let primary = format!("{} {}", card.network(), card.masked());
                        entries.push(LoginDropdownEntry::Card {
                            guid: card.guid.clone(),
                            primary,
                            secondary: [card.name.clone(), card.value_for(FieldKind::CcExp)]
                                .into_iter()
                                .filter(|s| !s.is_empty())
                                .collect::<Vec<_>>()
                                .join(" · "),
                        });
                    }
                    footer = DropdownFooter::ManageCards;
                }
                Some(kind) if !kind.is_card() && addresses_allowed => {
                    for address in &state.autofill_runtime.store.addresses {
                        let primary = address.value_for(kind);
                        if primary.is_empty() || !primary.to_lowercase().starts_with(&typed) {
                            continue;
                        }
                        entries.push(LoginDropdownEntry::Address {
                            guid: address.guid.clone(),
                            primary,
                            secondary: address.summary(),
                        });
                    }
                    footer = DropdownFooter::ManageAddresses;
                }
                _ => {}
            }
            if entries.is_empty() {
                footer = DropdownFooter::None;
                if form_history_allowed && !focused.field.autocomplete_off {
                    let field_name = focused.field.field_name.clone();
                    entries = state
                        .autofill_runtime
                        .history
                        .suggestions(&field_name, &typed, now_millis(), HISTORY_ROWS)
                        .into_iter()
                        .map(|value| LoginDropdownEntry::History { value })
                        .collect();
                }
            }
            if entries.is_empty() {
                None
            } else {
                state.autofill_runtime.next_seq += 1;
                Some(LoginDropdown {
                    tab_id: focused.tab_id,
                    seq: state.autofill_runtime.next_seq,
                    entries,
                    selected: None,
                    anchor: focused.anchor,
                    field_ref: focused.field.field_ref,
                    username_ref: 0,
                    password_ref: 0,
                    confirm_ref: 0,
                    new_password: false,
                    footer,
                    field_name: focused.field.field_name.clone(),
                })
            }
        };
        let closing_ours = dropdown.is_none()
            && self
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .model
                .login_dropdown
                .as_ref()
                .is_some_and(|d| d.tab_id == focused.tab_id && d.field_ref == focused.field.field_ref);
        if dropdown.is_some() || closing_ours {
            self.set_login_dropdown(dropdown);
        }
    }

    /// The list's address, card or history row was picked.
    pub(super) fn pick_autofill_entry(&self, dropdown: &LoginDropdown, entry: LoginDropdownEntry) -> CommandResult {
        let (values, touched) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let fills = state
                .autofill_runtime
                .focused
                .as_ref()
                .map(|focused| focused.fills.clone())
                .unwrap_or_default();
            match &entry {
                LoginDropdownEntry::History { value } => (
                    vec![FieldValue {
                        field_ref: dropdown.field_ref,
                        value: value.clone(),
                    }],
                    None,
                ),
                LoginDropdownEntry::Address { guid, .. } => {
                    let Some(address) = state.autofill_runtime.store.addresses.iter().find(|a| &a.guid == guid) else {
                        return Ok(());
                    };
                    (
                        fills
                            .iter()
                            .map(|field| FieldValue {
                                field_ref: field.field_ref,
                                value: address.value_for(field.kind),
                            })
                            .collect(),
                        Some(guid.clone()),
                    )
                }
                LoginDropdownEntry::Card { guid, .. } => {
                    let Some(card) = state.autofill_runtime.store.cards.iter().find(|c| &c.guid == guid) else {
                        return Ok(());
                    };
                    (
                        fills
                            .iter()
                            .map(|field| FieldValue {
                                field_ref: field.field_ref,
                                value: match field.part {
                                    0 => card.value_for(field.kind),
                                    part => card.number_part(part),
                                },
                            })
                            .collect(),
                        Some(guid.clone()),
                    )
                }
                _ => return Ok(()),
            }
        };
        if let Some(guid) = touched {
            let now = now_millis();
            let _ = self.change_autofill(|store| {
                if let Some(a) = store.addresses.iter_mut().find(|a| a.guid == guid) {
                    a.time_last_used = now;
                    a.times_used += 1;
                }
                if let Some(c) = store.cards.iter_mut().find(|c| c.guid == guid) {
                    c.time_last_used = now;
                    c.times_used += 1;
                }
            });
        }
        match self.current_tab_source() {
            Some(source) => source.run_automation(dropdown.tab_id, AutomationRequest::FieldsFill { values }),
            None => Ok(()),
        }
    }

    /// A form was sent: remember what was typed, and offer to save an address or card in it.
    pub(super) fn on_form_submitted(&self, tab_id: TabId, _origin: String, form: Vec<PageField>) {
        let now = now_millis();
        let (history_on, addresses_on, cards_on) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.private_tabs.contains(&tab_id) {
                return;
            }
            (
                state.effective_form_history(),
                state.effective_autofill_addresses(),
                state.effective_autofill_cards() && state.logins_runtime.key.is_some(),
            )
        };
        let sections = fields::sections(&form);
        // What was sent in the first address, or the first card.
        let sent = |card: bool| {
            let mut by_kind: BTreeMap<FieldKind, String> = BTreeMap::new();
            let section = sections.iter().find(|section| section.card == card);
            for found in section.into_iter().flat_map(|section| &section.fields) {
                let value = form
                    .iter()
                    .find(|field| field.field_ref == found.field_ref)
                    .map(|field| field.value.trim())
                    .unwrap_or_default();
                if value.is_empty() {
                    continue;
                }
                let kept = by_kind.entry(found.kind).or_default();
                if kept.is_empty() || found.part > 1 {
                    kept.push_str(value);
                }
            }
            by_kind
        };
        if history_on {
            let mut recorded = false;
            {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                for field in &form {
                    let is_card = fields::is_security_code(field)
                        || sections
                            .iter()
                            .any(|section| section.card && section.field(field.field_ref).is_some());
                    if !field.value.trim().is_empty()
                        && !field.autocomplete_off
                        && !is_card
                        && field.input_type != "select"
                        && field.input_type != "number"
                    {
                        state.autofill_runtime.history.add(&field.field_name, &field.value, now);
                        state.sync_ids.mark_form_changed(&field.field_name, &field.value);
                        recorded = true;
                    }
                }
                if recorded {
                    Self::save_sync_ids_locked(&state);
                }
            }
            self.save_form_history();
            if recorded {
                self.notify_sync_local_change("forms");
            }
        }
        let card = cards_on.then(|| CreditCard::from_fields(&sent(true))).flatten();
        let address = (addresses_on && card.is_none())
            .then(|| Address::from_fields(&sent(false)))
            .filter(|a| a.filled_fields() >= autofill::ADDRESS_MIN_FIELDS);
        let (capture, address, card) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let store = &state.autofill_runtime.store;
            match (card, address) {
                (Some(card), _) => (autofill::card_capture(&store.cards, &card), None, Some(card)),
                (None, Some(address)) => (
                    autofill::address_capture(&store.addresses, &address),
                    Some(address),
                    None,
                ),
                _ => return,
            }
        };
        let update = match capture {
            AutofillCapture::Ignore => return,
            AutofillCapture::Touch { guid } => {
                let _ = self.change_autofill(|store| {
                    if let Some(a) = store.addresses.iter_mut().find(|a| a.guid == guid) {
                        a.time_last_used = now;
                        a.times_used += 1;
                    }
                    if let Some(c) = store.cards.iter_mut().find(|c| c.guid == guid) {
                        c.time_last_used = now;
                        c.times_used += 1;
                    }
                });
                return;
            }
            AutofillCapture::Save => None,
            AutofillCapture::Update { guid } => Some(guid),
        };
        let prompt = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.autofill_runtime.next_seq += 1;
            let prompt = AutofillPrompt {
                tab_id,
                seq: state.autofill_runtime.next_seq,
                update,
                address,
                card,
                open: true,
            };
            state.model.autofill_prompts.insert(tab_id, prompt.clone());
            prompt
        };
        self.bus.publish(Event::AutofillPromptChanged {
            tab_id,
            prompt: Some(prompt),
        });
    }

    pub(super) fn handle_autofill_command(&self, command: Command) -> CommandResult {
        match command {
            Command::AutofillPromptShow { tab_id, open } => {
                let tab_id = tab_id
                    .or(self.model().active_tab)
                    .ok_or_else(|| CommandError::TargetNotFound {
                        command: "autofill.prompt.show".to_string(),
                        target: "active tab".to_string(),
                    })?;
                let prompt = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(prompt) = state.model.autofill_prompts.get_mut(&tab_id) else {
                        return Ok(());
                    };
                    prompt.open = open;
                    prompt.clone()
                };
                self.bus.publish(Event::AutofillPromptChanged {
                    tab_id,
                    prompt: Some(prompt),
                });
                Ok(())
            }
            Command::AutofillPromptAnswer { tab_id, action } => {
                let tab_id = tab_id
                    .or(self.model().active_tab)
                    .ok_or_else(|| CommandError::TargetNotFound {
                        command: "autofill.prompt.answer".to_string(),
                        target: "active tab".to_string(),
                    })?;
                let Some(prompt) = self
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .model
                    .autofill_prompts
                    .remove(&tab_id)
                else {
                    return Ok(());
                };
                self.bus.publish(Event::AutofillPromptChanged { tab_id, prompt: None });
                let now = now_millis();
                match action {
                    AutofillPromptAction::NotNow => Ok(()),
                    AutofillPromptAction::Never => self.invoke(Command::SettingsSet {
                        key: if prompt.card.is_some() {
                            "autofill.cards".to_string()
                        } else {
                            "autofill.addresses".to_string()
                        },
                        value: "false".to_string(),
                    }),
                    AutofillPromptAction::Save => {
                        let update = prompt.update.clone();
                        self.change_autofill(|store| {
                            if let Some(address) = prompt.address {
                                autofill::upsert_address(&mut store.addresses, address, update.as_deref(), now);
                            }
                            if let Some(card) = prompt.card {
                                autofill::upsert_card(&mut store.cards, card, update.as_deref(), now);
                            }
                        })
                    }
                }
            }
            Command::AutofillAddressSave { address } => {
                let address = *address;
                if address.filled_fields() == 0 {
                    return Err(CommandError::InvalidArgument {
                        command: "autofill.address.save".to_string(),
                        message: "an address needs at least one field".to_string(),
                    });
                }
                let now = now_millis();
                self.change_autofill(|store| {
                    if let Some(existing) = store.addresses.iter_mut().find(|a| a.guid == address.guid) {
                        let (guid, created, used, times) = (
                            existing.guid.clone(),
                            existing.time_created,
                            existing.time_last_used,
                            existing.times_used,
                        );
                        *existing = Address {
                            guid,
                            time_created: created,
                            time_last_used: used,
                            times_used: times,
                            ..address
                        };
                    } else {
                        autofill::upsert_address(&mut store.addresses, address, None, now);
                    }
                })
            }
            Command::AutofillCardSave {
                guid,
                name,
                number,
                exp_month,
                exp_year,
            } => {
                let digits: String = number.chars().filter(char::is_ascii_digit).collect();
                if !autofill::luhn_valid(&digits) {
                    return Err(CommandError::InvalidArgument {
                        command: "autofill.card.save".to_string(),
                        message: "that is not a valid card number".to_string(),
                    });
                }
                if self.logins_key().is_none() {
                    return Err(CommandError::Failed(autofill::CARDS_LOCKED.to_string()));
                }
                let now = now_millis();
                self.change_autofill(|store| {
                    if let Some(existing) = guid
                        .as_deref()
                        .and_then(|g| store.cards.iter_mut().find(|c| c.guid == g))
                    {
                        existing.name = name;
                        existing.number = digits;
                        existing.exp_month = exp_month;
                        existing.exp_year = exp_year;
                    } else {
                        autofill::upsert_card(
                            &mut store.cards,
                            CreditCard {
                                name,
                                number: digits,
                                exp_month,
                                exp_year,
                                ..CreditCard::default()
                            },
                            None,
                            now,
                        );
                    }
                })
            }
            Command::AutofillRemove { guid } => self.change_autofill(|store| {
                store.addresses.retain(|a| a.guid != guid);
                store.cards.retain(|c| c.guid != guid);
            }),
            Command::FormHistoryRemove { field, value } => {
                let dropdown = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.autofill_runtime.history.remove(&field, &value);
                    state.sync_ids.mark_form_deleted(&field, &value);
                    Self::save_sync_ids_locked(&state);
                    Self::forget_cleared_sync_ids_locked(&mut state);
                    state.model.login_dropdown.clone()
                };
                self.save_form_history();
                self.notify_sync_local_change("forms");
                // The row goes from the open list too.
                if let Some(mut dropdown) = dropdown.filter(|d| d.field_name == field) {
                    dropdown
                        .entries
                        .retain(|entry| !matches!(entry, LoginDropdownEntry::History { value: v } if *v == value));
                    dropdown.selected = None;
                    self.set_login_dropdown((!dropdown.entries.is_empty()).then_some(dropdown));
                }
                Ok(())
            }
            Command::FormHistoryClear => {
                {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.autofill_runtime.history = FormHistory::default();
                    state.autofill_runtime.history_unread = false;
                    Self::forget_cleared_sync_ids_locked(&mut state);
                }
                self.save_form_history();
                Ok(())
            }
            other => Err(CommandError::UnknownCommand(other.name().to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::download_prefs::SecretStore;
    use crate::passwords::{LOGINS_FILE, LOGINS_KEY, LoginsKey};
    use std::path::Path;
    use std::sync::Arc;

    fn field(field_ref: u64, name: &str, autocomplete: &str, value: &str) -> PageField {
        PageField {
            field_ref,
            field_name: name.into(),
            autocomplete: autocomplete.into(),
            names: vec![name.into()],
            input_type: "text".into(),
            value: value.into(),
            visible: true,
            ..PageField::default()
        }
    }

    #[derive(Default)]
    struct Memory(std::sync::Mutex<BTreeMap<String, String>>);

    impl SecretStore for Memory {
        fn get(&self, key: &str) -> Option<String> {
            self.0.lock().unwrap().get(key).cloned()
        }
        fn set(&self, key: &str, _: &str, value: &str) -> Result<(), String> {
            self.0.lock().unwrap().insert(key.into(), value.into());
            Ok(())
        }
        fn delete(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn location(&self) -> String {
            String::new()
        }
    }

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("zendia-stub-autofill-{}", crate::passwords::new_guid()))
    }

    fn core() -> (StubBackend, PathBuf) {
        let dir = temp_dir();
        (start(&dir, &Arc::default()), dir)
    }

    /// Starts on the profile in `dir` as the app does: the cards are read before their key is.
    fn start(dir: &Path, secrets: &Arc<Memory>) -> StubBackend {
        let core = StubBackend::new();
        core.attach_autofill(
            Some(dir.join(autofill::AUTOFILL_FILE)),
            Some(dir.join(autofill::FORM_HISTORY_FILE)),
        );
        core.attach_logins(Some(dir.join(LOGINS_FILE)), secrets.clone());
        core
    }

    fn save_card(core: &StubBackend) -> CommandResult {
        core.invoke(Command::AutofillCardSave {
            guid: None,
            name: "Ada".into(),
            number: "4111111111111111".into(),
            exp_month: 8,
            exp_year: 2029,
        })
    }

    /// A profile with one saved card.
    fn profile_with_card() -> (PathBuf, Arc<Memory>) {
        let (dir, secrets) = (temp_dir(), Arc::default());
        save_card(&start(&dir, &secrets)).unwrap();
        (dir, secrets)
    }

    fn save_address(core: &StubBackend) {
        let address = Box::new(Address {
            name: "Ada".into(),
            ..Address::default()
        });
        core.invoke(Command::AutofillAddressSave { address }).unwrap();
    }

    fn set_primary(core: &StubBackend, current: Option<&str>, new: Option<&str>) {
        let (current, new) = (current.map(Into::into), new.map(Into::into));
        core.invoke(Command::PasswordsSetPrimary { current, new }).unwrap();
    }

    fn unlock(core: &StubBackend, password: &str) {
        let password = password.into();
        core.invoke(Command::PasswordsUnlock { password }).unwrap();
    }

    #[test]
    fn cards_outlive_restarts_and_primary_password_changes() {
        let (dir, secrets) = profile_with_card();
        for (current, new) in [
            (None, None),
            (None, Some("a")),
            (Some("a"), Some("b")),
            (Some("b"), None),
        ] {
            if current != new {
                set_primary(&start(&dir, &secrets), current, new);
            }
            let core = start(&dir, &secrets);
            assert_eq!(core.model().autofill_cards.len(), usize::from(new.is_none()));
            // While they are locked no card can be added. Saving something else keeps them.
            assert!(new.is_none() || save_card(&core).is_err());
            save_address(&core);
            let core = start(&dir, &secrets);
            if let Some(password) = new {
                unlock(&core, password);
            }
            let cards = core.model().autofill_cards.clone();
            assert_eq!((cards.len(), cards[0].number.as_str()), (1, "4111111111111111"));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cards_left_under_the_keyring_key_are_sealed_again() {
        let (dir, secrets) = profile_with_card();
        let path = dir.join(autofill::AUTOFILL_FILE);
        // Zendia up to 0.3.1 set a primary password without sealing the cards again.
        let old = std::fs::read_to_string(&path).unwrap();
        set_primary(&start(&dir, &secrets), None, Some("a"));
        std::fs::write(&path, &old).unwrap();
        let core = start(&dir, &secrets);
        unlock(&core, "a");
        assert_eq!(core.model().autofill_cards.len(), 1);
        let keyring_key = LoginsKey::from_base64(&secrets.get(LOGINS_KEY).unwrap()).unwrap();
        assert!(!AutofillStore::load(&path).unwrap().unseal(&keyring_key));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_primary_password_that_cannot_be_saved_changes_nothing() {
        let (dir, secrets) = profile_with_card();
        set_primary(&start(&dir, &secrets), None, Some("a"));
        let core = start(&dir, &secrets);
        unlock(&core, "a");
        // The logins can't be written while a folder has their temporary file's name.
        let blocker = dir.join(LOGINS_FILE).with_extension("json.tmp");
        std::fs::create_dir(&blocker).unwrap();
        let (current, new) = (Some("a".into()), Some("b".into()));
        assert!(core.invoke(Command::PasswordsSetPrimary { current, new }).is_err());
        save_address(&core);
        let core = start(&dir, &secrets);
        unlock(&core, "a");
        assert_eq!(core.model().autofill_cards.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_unreadable_file_is_not_overwritten() {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(autofill::AUTOFILL_FILE);
        std::fs::write(&path, "{ damaged").unwrap();
        save_address(&start(&dir, &Arc::default()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ damaged");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn locked_cards_are_removed_by_sync_and_by_the_wipe() {
        for wipe in [false, true] {
            let (dir, secrets) = profile_with_card();
            let first = start(&dir, &secrets);
            let guid = first.model().autofill_cards[0].guid.clone();
            set_primary(&first, None, Some("a"));
            let locked = start(&dir, &secrets);
            if wipe {
                locked.wipe_local_synced_data();
            } else {
                locked.apply_sync_remote_delta(zendia_sync_protocol::SyncRemoteDelta {
                    delete_card_guids: vec![guid.clone()],
                    ..Default::default()
                });
            }
            let text = std::fs::read_to_string(dir.join(autofill::AUTOFILL_FILE)).unwrap();
            assert!(!text.contains(&guid), "wipe: {wipe}");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_sent_address_is_offered_saved_and_then_listed_under_its_fields() {
        let (core, dir) = core();
        let tab = core.model().tabs[0].id;
        let sent = vec![
            field(1, "first_name", "given-name", "Ada"),
            field(2, "last_name", "family-name", "Lovelace"),
            field(3, "street", "address-line1", "12 St James's Square"),
            field(4, "city", "address-level2", "London"),
        ];
        core.on_form_submitted(tab, "https://shop.test".into(), sent.clone());
        assert_eq!(core.model().autofill_prompts[&tab].message(), "Save address?");
        core.invoke(Command::AutofillPromptAnswer {
            tab_id: Some(tab),
            action: AutofillPromptAction::Save,
        })
        .unwrap();
        assert_eq!(core.model().autofill_addresses.len(), 1);
        core.on_field_focus(
            tab,
            "https://shop.test".into(),
            (0, 0, 100, 20),
            field(9, "fname", "given-name", ""),
            sent,
            false,
        );
        let dropdown = core.model().login_dropdown.clone().unwrap();
        assert!(matches!(&dropdown.entries[0], LoginDropdownEntry::Address { primary, .. } if primary == "Ada"));
        assert_eq!(dropdown.footer, DropdownFooter::ManageAddresses);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn form_history_lists_what_was_typed_before() {
        let (core, dir) = core();
        let tab = core.model().tabs[0].id;
        core.on_form_submitted(
            tab,
            "https://search.test".into(),
            vec![field(1, "q", "", "zendia browser")],
        );
        core.on_field_focus(
            tab,
            "https://search.test".into(),
            (0, 0, 100, 20),
            field(1, "q", "", ""),
            Vec::new(),
            false,
        );
        assert!(matches!(
            &core.model().login_dropdown.clone().unwrap().entries[0],
            LoginDropdownEntry::History { value } if value == "zendia browser"
        ));
        core.on_field_input(tab, 1, "x".into());
        assert!(
            core.model().login_dropdown.is_none(),
            "nothing typed before starts with x"
        );
        // Saved to disk.
        assert!(dir.join(autofill::FORM_HISTORY_FILE).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_card_is_offered_and_its_code_never_kept() {
        let (core, dir) = core();
        let tab = core.model().tabs[0].id;
        core.on_form_submitted(
            tab,
            "https://pay.test".into(),
            vec![
                field(1, "cc", "cc-number", "4111 1111 1111 1111"),
                field(2, "exp", "cc-exp", "08/29"),
                field(3, "cvc", "cc-csc", "123"),
            ],
        );
        let prompt = core.model().autofill_prompts[&tab].clone();
        assert_eq!(prompt.message(), "Save card securely?");
        core.invoke(Command::AutofillPromptAnswer {
            tab_id: Some(tab),
            action: AutofillPromptAction::Save,
        })
        .unwrap();
        let text = std::fs::read_to_string(dir.join(autofill::AUTOFILL_FILE)).unwrap();
        assert!(!text.contains("4111111111111111") && !text.contains("123\""));
        // The card number is never form history.
        core.on_field_focus(
            tab,
            "https://pay.test".into(),
            (0, 0, 1, 1),
            field(1, "cc", "cc-number", ""),
            Vec::new(),
            false,
        );
        assert!(matches!(
            core.model().login_dropdown.clone().unwrap().entries[0],
            LoginDropdownEntry::Card { .. }
        ));
        // Extension overlay immediately suppresses and hides the built-in dropdown.
        core.on_field_overlay_changed(tab, 1, true);
        assert!(core.model().login_dropdown.is_none());
        // Typing while obscured keeps the built-in dropdown closed.
        core.on_field_input(tab, 1, "4".into());
        assert!(core.model().login_dropdown.is_none());
        // Extension privacy.services.autofillEnabled = false suppresses dropdowns until cleared.
        core.on_field_overlay_changed(tab, 1, false);
        core.feed_extension_privacy_overrides(crate::modules::ExtensionPrivacyOverrides {
            autofill_enabled: Some(false),
            ..Default::default()
        });
        core.on_field_focus(
            tab,
            "https://pay.test".into(),
            (0, 0, 1, 1),
            field(1, "cc", "cc-number", ""),
            Vec::new(),
            false,
        );
        assert!(core.model().login_dropdown.is_none());
        core.feed_extension_privacy_overrides(Default::default());
        core.on_field_focus(
            tab,
            "https://pay.test".into(),
            (0, 0, 1, 1),
            field(1, "cc", "cc-number", ""),
            Vec::new(),
            false,
        );
        assert!(core.model().login_dropdown.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }
}
