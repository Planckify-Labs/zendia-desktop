/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Firefox account and Sync command handling, local snapshot extraction, remote delta merging, Send Tab / Close Tab
//! arrival, and local-data wipe inside [`StubBackend`].

use super::StubBackend;
use crate::BrowserCore;
use crate::autofill::{Address, AutofillStore, CreditCard, FormHistoryEntry};
use crate::bookmark_store;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::library::LibrarySection;
use crate::model::{
    BOOKMARKS_TOOLBAR, Bookmark, BookmarkFolder, BookmarkId, Essential, Folder, FolderId, PinnedTab, ServiceId,
    ServiceStatus, Space, SpaceGradient, SpaceId, SplitDirection, SplitGroup, SplitGroupId, Tab, TabId, TabKind,
    root_bookmark_folders,
};
use crate::passwords::Login;
use crate::sync::{
    MOBILE_BOOKMARKS, ReceivedTab, SyncAccountStatus, SyncExtensionSource, SyncIdIndex, SyncLocalSnapshot,
    SyncRemoteDelta, SyncState, SyncedAddress, SyncedBookmarkFolder, SyncedBookmarkItem, SyncedCreditCard,
    SyncedExtension, SyncedFormHistory, SyncedHistoryPlace, SyncedLogin, SyncedOpenTab, SyncedSpace, SyncedSpaceFolder,
    SyncedSpaceSplit, SyncedSpaceTab, SyncedSpacesDelta, SyncedSpacesLayout, SyncedSpacesSnapshot, SyncedVisit,
    SyncedWebExtStorage, apply_synced_prefs, bookmark_root_guid, bookmark_root_id_from_guid, export_synced_prefs,
    sanitize_device_name,
};
use crate::sync_source::SyncSource;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

impl StubBackend {
    /// Attaches the sandboxed `zendia-sync-server` adapter.
    pub fn attach_sync_source(&self, source: Arc<dyn SyncSource>) {
        *self.sync_source.lock().unwrap_or_else(|e| e.into_inner()) = Some(source);
    }

    pub(super) fn current_sync_source(&self) -> Option<Arc<dyn SyncSource>> {
        self.sync_source.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Loads or initializes `<profile>/sync-ids.json` for persistent Sync GUIDs, change counters, and tombstones.
    pub fn attach_sync_ids(&self, path: Option<PathBuf>) {
        let index = path.as_deref().map(SyncIdIndex::load).unwrap_or_default();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.sync_ids_path = path;
        state.sync_ids = index;
        Self::forget_cleared_sync_ids_locked(&mut state);
    }

    /// Drops the addresses and form values that are no longer in the history and form history from `sync-ids.json`, which
    /// would otherwise keep them readable. It leaves no tombstones: clearing this device (on every exit, if so set) is not
    /// a wish to clear the others.
    pub(super) fn forget_cleared_sync_ids_locked(state: &mut super::StubState) {
        let mut changed = state.sync_ids_hold_cleared;
        if let Some(store) = state.history_store.as_ref().filter(|store| store.is_complete()) {
            changed |= state.sync_ids.retain_history(|url| store.contains(url));
        }
        if state.autofill_runtime.history_path.is_some() && !state.autofill_runtime.history_unread {
            let kept: HashSet<String> = state
                .autofill_runtime
                .history
                .entries
                .iter()
                .map(|entry| format!("{}\0{}", entry.field, entry.value))
                .collect();
            changed |= state.sync_ids.retain_forms(|key| kept.contains(key));
        }
        if changed && let Some(path) = &state.sync_ids_path {
            let saved = state.sync_ids.save(path);
            if let Err(error) = &saved {
                eprintln!("zendia: could not save sync-ids.json: {error}");
            }
            state.sync_ids_hold_cleared = saved.is_err();
        }
    }

    pub(super) fn save_sync_ids_locked(state: &super::StubState) {
        if let Some(path) = &state.sync_ids_path {
            let _ = state.sync_ids.save(path);
        }
    }

    /// Notifies `SyncServer` that a local collection changed (only when signed in and Sync is enabled).
    pub fn notify_sync_local_change(&self, engine: &str) {
        let should_notify = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if engine == "spaces" {
                state.sync_ids.spaces_collection_stamp = state.sync_ids.spaces_collection_stamp.saturating_add(1);
                Self::save_sync_ids_locked(&state);
            }
            state.model.sync.sync_enabled && state.model.sync.status == SyncAccountStatus::SignedIn
        };
        if should_notify && let Some(src) = self.current_sync_source() {
            src.notify_local_change(engine);
        }
    }

    /// Feeds updated account, device, engine, and synced-tab state from `SyncServer` into the core model.
    pub fn feed_sync_state(&self, next: SyncState) {
        let (open_merge, open_space_delete) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let prev_merge = state.model.sync.pending_merge_warning.as_ref().map(|w| w.request_id);
            let next_merge = next.pending_merge_warning.as_ref().map(|w| w.request_id);
            let prev_del = state
                .model
                .sync
                .pending_remote_space_delete
                .as_ref()
                .map(|d| d.space_uuid.clone());
            let next_del = next.pending_remote_space_delete.as_ref().map(|d| d.space_uuid.clone());
            state.model.sync = next.clone();
            (
                next_merge.is_some() && next_merge != prev_merge,
                next_del.is_some() && next_del != prev_del,
            )
        };
        self.bus.publish(Event::SyncStateChanged { sync: Box::new(next) });
        if open_merge {
            self.request_view(ViewRequest::SyncMergeWarningPrompt);
        }
        if open_space_delete {
            self.request_view(ViewRequest::SyncRemoteSpaceDeletePrompt);
        }
    }

    /// Updates `ServiceId::SyncServer` health in `model.services`.
    pub fn feed_sync_service_status(&self, status: ServiceStatus) {
        self.set_service_state(crate::model::ServiceState {
            service: ServiceId::SyncServer,
            status,
        });
    }

    /// Handles incoming tabs received from FxA Send Tab (`open-uri`), opening them in a non-private window and showing
    /// Firefox's exact arrival notification/toast.
    pub fn feed_incoming_synced_tabs(&self, tabs: Vec<ReceivedTab>, sender_device_name: Option<String>) {
        if tabs.is_empty() {
            return;
        }
        let target_window = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .model
                .focused_window
                .filter(|wid| state.model.window(*wid).is_some_and(|w| !w.is_private))
                .or_else(|| state.model.windows.iter().find(|w| !w.is_private).map(|w| w.id))
        };
        for tab in &tabs {
            let cmd = Command::TabNew {
                url: Some(tab.url.clone()),
                after: None,
                activate: false,
            };
            let _ = match target_window {
                Some(wid) => self.invoke_in(wid, cmd),
                None => self.invoke(cmd),
            };
        }

        let (title, body) = format_received_tabs_notification(&tabs, sender_device_name.as_deref());
        self.deliver_sync_notification(&title, &body);
    }

    /// Handles incoming Close Tab commands (`close-uri/v1`), closing matching non-private tabs and notifying the user.
    pub fn feed_incoming_close_tabs(&self, urls: Vec<String>, _sender_device_name: Option<String>) {
        if urls.is_empty() {
            return;
        }
        let url_set: HashSet<&str> = urls.iter().map(String::as_str).collect();
        let tab_ids: Vec<TabId> = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .model
                .tabs
                .iter()
                .filter(|t| !state.model.private_tabs.contains(&t.id) && url_set.contains(t.url.as_str()))
                .map(|t| t.id)
                .collect()
        };
        let mut closed = 0usize;
        for id in tab_ids {
            if self
                .invoke(Command::TabClose {
                    tab_id: Some(id),
                    force: true,
                })
                .is_ok()
            {
                closed += 1;
            }
        }
        if closed > 0 {
            let title = if closed == 1 {
                "1 Zendia tab closed".to_string()
            } else {
                format!("{closed} Zendia tabs closed")
            };
            self.deliver_sync_notification(&title, "View recently closed tabs");
        }
    }

    /// Shows a short "Sent!" confirmation toast after Send Tab succeeds (`confirmation-hint-send-to-device`).
    pub fn feed_tab_sent_confirmation(&self, target_label: &str) {
        self.toast(&format!("Sent to {target_label}!"));
    }

    fn deliver_sync_notification(&self, title: &str, body: &str) {
        let backend = self
            .notification_backend
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(backend) = backend
            && backend.is_available()
        {
            let id = crate::passwords::now_millis().unsigned_abs();
            let notif = crate::notifications::WebNotification {
                id,
                page_id: 0,
                tab_id: None,
                replaces: None,
                attribution: "Zendia Sync".to_string(),
                title: title.to_string(),
                body: body.to_string(),
                tag: String::new(),
                language: String::new(),
                direction: crate::notifications::NotificationDirection::Auto,
                silent: Some(false),
                require_interaction: false,
                renotify: false,
                icon: None,
                buttons: Vec::new(),
                delivery: crate::notifications::NotificationDelivery::System,
            };
            if backend.show(&notif).is_ok() {
                return;
            }
        }
        if body.is_empty() {
            self.toast(title);
        } else {
            self.toast(&format!("{title}: {body}"));
        }
    }

    /// Captures a complete non-private snapshot of every local store for `SyncServer`.
    pub fn build_sync_local_snapshot(&self, webext_storage: Vec<SyncedWebExtStorage>) -> SyncLocalSnapshot {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());

        // 1. Bookmarks & folders (Places roots mapped to fixed GUIDs).
        let mut children_by_parent: HashMap<u64, Vec<String>> = HashMap::new();
        let folders_snapshot = state.model.bookmark_folders.clone();
        let bookmarks_snapshot = state.model.bookmarks.clone();

        for folder in &folders_snapshot {
            let guid = state.sync_ids.bookmark_folder_guid_for(folder.id);
            if let Some(parent_id) = folder.parent {
                children_by_parent.entry(parent_id).or_default().push(guid);
            }
        }
        for bmk in &bookmarks_snapshot {
            let guid = state.sync_ids.bookmark_guid_for(bmk.id);
            children_by_parent.entry(bmk.folder_id).or_default().push(guid);
        }

        let bookmark_folders: Vec<SyncedBookmarkFolder> = folders_snapshot
            .iter()
            .map(|f| {
                let guid = state.sync_ids.bookmark_folder_guid_for(f.id);
                let parent_guid = f.parent.map(|pid| state.sync_ids.bookmark_folder_guid_for(pid));
                let change_counter = state.sync_ids.bookmark_changes.get(&guid).copied().unwrap_or(0);
                SyncedBookmarkFolder {
                    guid,
                    title: f.title.clone(),
                    parent_guid,
                    child_guids: children_by_parent.remove(&f.id).unwrap_or_default(),
                    change_counter,
                }
            })
            .collect();

        let bookmarks: Vec<SyncedBookmarkItem> = bookmarks_snapshot
            .iter()
            .enumerate()
            .map(|(pos, b)| {
                let guid = state.sync_ids.bookmark_guid_for(b.id);
                let parent_guid = state.sync_ids.bookmark_folder_guid_for(b.folder_id);
                let change_counter = state.sync_ids.bookmark_changes.get(&guid).copied().unwrap_or(0);
                SyncedBookmarkItem {
                    guid,
                    url: b.url.clone(),
                    title: b.title.clone(),
                    parent_guid,
                    date_added_ms: b.created_at_unix.saturating_mul(1000),
                    position: pos,
                    change_counter,
                }
            })
            .collect();
        let deleted_bookmark_guids: Vec<String> = state.sync_ids.deleted_bookmark_guids.iter().cloned().collect();

        // 2. History (preferring persistent HistoryStore places when attached).
        let raw_places: Vec<(String, String, Vec<u64>)> = if let Some(hs) = &state.history_store {
            hs.places()
                .map(|p| (p.url.clone(), p.title.clone(), p.visits.clone()))
                .collect()
        } else {
            state
                .model
                .history
                .iter()
                .map(|h| (h.url.clone(), h.title.clone(), vec![h.visited_at_unix]))
                .collect()
        };
        let history: Vec<SyncedHistoryPlace> = raw_places
            .into_iter()
            .map(|(url, title, visits)| {
                let guid = state.sync_ids.history_guid_for(&url);
                let change_counter = state.sync_ids.history_changes.get(&guid).copied().unwrap_or(0);
                SyncedHistoryPlace {
                    guid,
                    url,
                    title,
                    visits: visits
                        .into_iter()
                        .map(|secs| SyncedVisit {
                            date_us: secs.saturating_mul(1_000_000),
                            visit_type: 1,
                        })
                        .collect(),
                    change_counter,
                }
            })
            .collect();
        let deleted_history_guids: Vec<String> = state.sync_ids.deleted_history_guids.iter().cloned().collect();

        // 3. Passwords (only when unlocked).
        let logins_unlocked = !state.model.logins_locked;
        let logins: Vec<SyncedLogin> = if logins_unlocked {
            state
                .model
                .logins
                .iter()
                .map(|l| SyncedLogin {
                    guid: l.guid.clone(),
                    origin: l.origin.clone(),
                    form_action_origin: l.form_action_origin.clone(),
                    http_realm: l.http_realm.clone(),
                    username: l.username.clone(),
                    password: l.password.clone(),
                    username_field: l.username_field.clone(),
                    password_field: l.password_field.clone(),
                    time_created_ms: l.time_created.max(0) as u64,
                    time_last_used_ms: l.time_last_used.max(0) as u64,
                    time_password_changed_ms: l.time_password_changed.max(0) as u64,
                    times_used: u64::from(l.times_used),
                    change_counter: state.sync_ids.login_changes.get(&l.guid).copied().unwrap_or(0),
                })
                .collect()
        } else {
            Vec::new()
        };
        let deleted_login_guids: Vec<String> = state.sync_ids.deleted_login_guids.iter().cloned().collect();

        // 4. Autofill (addresses, cards when unlocked, form history).
        let addresses: Vec<SyncedAddress> = state
            .model
            .autofill_addresses
            .iter()
            .map(|a| SyncedAddress {
                guid: a.guid.clone(),
                name: a.name.clone(),
                organization: a.organization.clone(),
                street_address: a.street_address.clone(),
                city: a.address_level2.clone(),
                region: a.address_level1.clone(),
                postal_code: a.postal_code.clone(),
                country: a.country.clone(),
                tel: a.tel.clone(),
                email: a.email.clone(),
                time_created_ms: a.time_created.max(0) as u64,
                time_last_used_ms: a.time_last_used.max(0) as u64,
                times_used: u64::from(a.times_used),
                change_counter: state.sync_ids.address_changes.get(&a.guid).copied().unwrap_or(0),
            })
            .collect();
        let deleted_address_guids: Vec<String> = state.sync_ids.deleted_address_guids.iter().cloned().collect();

        let credit_cards: Vec<SyncedCreditCard> = if logins_unlocked {
            state
                .model
                .autofill_cards
                .iter()
                .map(|c| SyncedCreditCard {
                    guid: c.guid.clone(),
                    name: c.name.clone(),
                    number: c.number.clone(),
                    exp_month: c.exp_month,
                    exp_year: c.exp_year.max(0) as u32,
                    network: c.network().to_string(),
                    time_created_ms: c.time_created.max(0) as u64,
                    time_last_used_ms: c.time_last_used.max(0) as u64,
                    times_used: u64::from(c.times_used),
                    change_counter: state.sync_ids.card_changes.get(&c.guid).copied().unwrap_or(0),
                })
                .collect()
        } else {
            Vec::new()
        };
        let deleted_card_guids: Vec<String> = state.sync_ids.deleted_card_guids.iter().cloned().collect();

        let form_entries = state.autofill_runtime.history.entries.clone();
        let form_history: Vec<SyncedFormHistory> = form_entries
            .into_iter()
            .map(|f| {
                let guid = state.sync_ids.form_guid_for(&f.field, &f.value);
                let change_counter = state.sync_ids.form_changes.get(&guid).copied().unwrap_or(0);
                SyncedFormHistory {
                    guid,
                    field: f.field,
                    value: f.value,
                    times_used: u64::from(f.times_used),
                    first_used_ms: f.first_used.max(0) as u64,
                    last_used_ms: f.last_used.max(0) as u64,
                    change_counter,
                }
            })
            .collect();
        let deleted_form_guids: Vec<String> = state.sync_ids.deleted_form_guids.iter().cloned().collect();

        // 5. Settings (Firefox/Zen prefs vs Zendia-only prefs).
        let (firefox_prefs, zendia_prefs) = export_synced_prefs(&state.model);

        // 6. Extensions (only Firefox Add-ons from addons.mozilla.org sync; Chrome Web Store extensions are excluded).
        let extensions: Vec<SyncedExtension> = state
            .model
            .extensions
            .iter()
            .filter(|ext| crate::sync::is_amo_syncable_extension(ext))
            .map(|ext| {
                let id = ext.id.0.clone();
                SyncedExtension {
                    id: id.clone(),
                    source: SyncExtensionSource::Amo,
                    enabled: ext.enabled,
                    name: ext.name.clone(),
                    store_url: Some(format!("https://addons.mozilla.org/firefox/addon/{id}/")),
                }
            })
            .collect();
        let deleted_extension_ids: Vec<String> = state.sync_ids.deleted_extension_ids.iter().cloned().collect();

        // 7. Open non-private tabs (strictly excluding private windows/tabs!).
        let open_tabs: Vec<SyncedOpenTab> = state
            .model
            .tabs
            .iter()
            .filter(|t| !state.model.private_tabs.contains(&t.id) && !state.model.is_glance_tab(t.id))
            .map(|t| SyncedOpenTab {
                title: t.display_title(),
                url: t.url.clone(),
                icon: t.favicon.clone(),
                last_used_secs: (crate::passwords::now_millis().max(0) as u64) / 1000,
                inactive: state.model.unloaded_tabs.contains(&t.id),
                pinned: matches!(t.kind, TabKind::Pinned | TabKind::Essential),
                window_id: state
                    .model
                    .tab_windows
                    .get(&t.id)
                    .map(|w| w.0.to_string())
                    .unwrap_or_else(|| "1".to_string()),
            })
            .collect();

        // 8. Zen Spaces Sync v3 snapshot (non-private spaces, pinned tabs, essentials, normal tabs, folders, splits).
        let spaces = build_spaces_snapshot_locked(&mut state);
        Self::save_sync_ids_locked(&state);

        SyncLocalSnapshot {
            bookmark_folders,
            bookmarks,
            deleted_bookmark_guids,
            history,
            deleted_history_guids,
            logins_unlocked,
            logins,
            deleted_login_guids,
            addresses,
            deleted_address_guids,
            credit_cards,
            deleted_card_guids,
            form_history,
            deleted_form_guids,
            firefox_prefs,
            zendia_prefs,
            extensions,
            deleted_extension_ids,
            webext_storage,
            open_tabs,
            spaces,
        }
    }

    /// Merges remote changes returned by `SyncServer` into `BrowserCore`'s local stores and publishes change events.
    pub fn apply_sync_remote_delta(&self, delta: SyncRemoteDelta) {
        let mut bookmarks_changed = false;
        let mut history_changed = false;
        let mut logins_changed = false;
        let mut autofill_changed = false;
        let mut settings_changed = false;
        let mut spaces_changed = false;

        let mut ext_to_toggle: Vec<(String, bool)> = Vec::new();
        let mut ext_to_remove: Vec<String> = Vec::new();

        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());

            // Clear uploaded change counters & tombstones first.
            state.sync_ids.clear_uploaded(&delta);

            // 1. Bookmarks & bookmark folders.
            if !delta.upsert_bookmark_folders.is_empty()
                || !delta.upsert_bookmarks.is_empty()
                || !delta.delete_bookmark_guids.is_empty()
            {
                apply_bookmarks_delta_locked(&mut state, &delta);
                bookmarks_changed = true;
            }

            // 2. History.
            if !delta.upsert_history.is_empty() || !delta.delete_history_guids.is_empty() {
                apply_history_delta_locked(&mut state, &delta);
                history_changed = true;
            }

            // 3. Passwords (only if unlocked).
            if (!delta.upsert_logins.is_empty() || !delta.delete_login_guids.is_empty())
                && state.logins_runtime.key.is_some()
                && !state.logins_runtime.damaged
            {
                for guid in &delta.delete_login_guids {
                    state.logins_runtime.logins.logins.retain(|l| &l.guid != guid);
                }
                for l in &delta.upsert_logins {
                    let mapped = Login {
                        guid: l.guid.clone(),
                        origin: l.origin.clone(),
                        form_action_origin: l.form_action_origin.clone(),
                        http_realm: l.http_realm.clone(),
                        username: l.username.clone(),
                        password: l.password.clone(),
                        username_field: l.username_field.clone(),
                        password_field: l.password_field.clone(),
                        time_created: l.time_created_ms as i64,
                        time_last_used: l.time_last_used_ms as i64,
                        time_password_changed: l.time_password_changed_ms as i64,
                        times_used: l.times_used as u32,
                    };
                    if let Some(existing) = state
                        .logins_runtime
                        .logins
                        .logins
                        .iter_mut()
                        .find(|e| e.guid == mapped.guid)
                    {
                        *existing = mapped;
                    } else {
                        state.logins_runtime.logins.logins.push(mapped);
                    }
                }
                logins_changed = true;
            }

            // 4. Autofill (addresses, cards, form history).
            if !delta.upsert_addresses.is_empty()
                || !delta.delete_address_guids.is_empty()
                || !delta.upsert_credit_cards.is_empty()
                || !delta.delete_card_guids.is_empty()
            {
                for guid in &delta.delete_address_guids {
                    state.autofill_runtime.store.addresses.retain(|a| &a.guid != guid);
                }
                for a in &delta.upsert_addresses {
                    let mapped = Address {
                        guid: a.guid.clone(),
                        name: a.name.clone(),
                        organization: a.organization.clone(),
                        street_address: a.street_address.clone(),
                        address_level2: a.city.clone(),
                        address_level1: a.region.clone(),
                        postal_code: a.postal_code.clone(),
                        country: a.country.clone(),
                        tel: a.tel.clone(),
                        email: a.email.clone(),
                        time_created: a.time_created_ms as i64,
                        time_last_used: a.time_last_used_ms as i64,
                        times_used: a.times_used as u32,
                    };
                    if let Some(existing) = state
                        .autofill_runtime
                        .store
                        .addresses
                        .iter_mut()
                        .find(|e| e.guid == mapped.guid)
                    {
                        *existing = mapped;
                    } else {
                        state.autofill_runtime.store.addresses.push(mapped);
                    }
                }
                for guid in &delta.delete_card_guids {
                    state.autofill_runtime.store.remove_card(guid);
                }
                for c in &delta.upsert_credit_cards {
                    state.autofill_runtime.store.put_card(CreditCard {
                        guid: c.guid.clone(),
                        name: c.name.clone(),
                        number: c.number.clone(),
                        exp_month: c.exp_month,
                        exp_year: c.exp_year as i32,
                        time_created: c.time_created_ms as i64,
                        time_last_used: c.time_last_used_ms as i64,
                        times_used: c.times_used as u32,
                    });
                }
                autofill_changed = true;
            }
            if !delta.upsert_form_history.is_empty() || !delta.delete_form_guids.is_empty() {
                let del_set: HashSet<&str> = delta.delete_form_guids.iter().map(String::as_str).collect();
                let state_ref = &mut *state;
                let form_guids = &state_ref.sync_ids.form_guids;
                state_ref.autofill_runtime.history.entries.retain(|e| {
                    let key = format!("{}\0{}", e.field, e.value);
                    form_guids.get(&key).is_none_or(|g| !del_set.contains(g.as_str()))
                });
                state_ref
                    .sync_ids
                    .form_guids
                    .retain(|_, guid| !del_set.contains(guid.as_str()));
                for f in &delta.upsert_form_history {
                    state
                        .sync_ids
                        .form_guids
                        .insert(format!("{}\0{}", f.field, f.value), f.guid.clone());
                    if let Some(existing) = state
                        .autofill_runtime
                        .history
                        .entries
                        .iter_mut()
                        .find(|e| e.field == f.field && e.value == f.value)
                    {
                        existing.times_used = existing.times_used.max(f.times_used as u32);
                        existing.last_used = existing.last_used.max(f.last_used_ms as i64);
                    } else {
                        state.autofill_runtime.history.entries.push(FormHistoryEntry {
                            field: f.field.clone(),
                            value: f.value.clone(),
                            times_used: f.times_used.max(1) as u32,
                            first_used: f.first_used_ms as i64,
                            last_used: f.last_used_ms as i64,
                        });
                    }
                }
                if let Some(path) = &state.autofill_runtime.history_path {
                    let _ = state.autofill_runtime.history.save(path);
                }
            }

            // 5. Settings (Firefox/Zen + Zendia prefs).
            if (!delta.firefox_prefs.is_empty() || !delta.zendia_prefs.is_empty())
                && apply_synced_prefs(&mut state.model, &delta.firefox_prefs, &delta.zendia_prefs)
            {
                settings_changed = true;
            }

            // 6. Extensions enable/disable & removal (applied after lock release; missing AMO add-ons are downloaded
            //    and installed asynchronously by SyncAdapter).
            for ext in &delta.upsert_extensions {
                state.sync_ids.unmark_extension_deleted(&ext.id);
                if state.model.extensions.iter().any(|e| e.id.0 == ext.id) {
                    ext_to_toggle.push((ext.id.clone(), ext.enabled));
                }
            }
            for id in &delta.remove_extension_ids {
                state.sync_ids.unmark_extension_deleted(id);
                if state.model.extensions.iter().any(|e| e.id.0 == *id) {
                    ext_to_remove.push(id.clone());
                }
            }

            // 7. Zen Spaces Sync v3 delta.
            if let Some(spaces_delta) = &delta.spaces_apply {
                apply_spaces_delta_locked(&mut state, spaces_delta);
                spaces_changed = true;
            }

            Self::save_sync_ids_locked(&state);
        }

        if bookmarks_changed {
            let (folders, bookmarks, path) = {
                let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                (
                    state.model.bookmark_folders.clone(),
                    state.model.bookmarks.clone(),
                    state.bookmark_store_path.clone(),
                )
            };
            if let Some(path) = path {
                let rec = bookmark_store::record_from(&folders, &bookmarks);
                let _ = bookmark_store::save_bookmark_store_to(&path, &rec);
            }
            self.bus.publish(Event::BookmarkFoldersChanged { folders });
            self.bus.publish(Event::BookmarksChanged { bookmarks });
        }
        if history_changed {
            let history = {
                let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.model.history.clone()
            };
            self.bus.publish(Event::HistoryChanged { history });
        }
        if logins_changed {
            let _ = self.save_logins();
            self.publish_logins();
        }
        if autofill_changed {
            let _ = self.save_autofill();
            self.publish_autofill();
        }
        if settings_changed {
            let settings = {
                let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.model.settings.clone()
            };
            self.bus.publish(Event::BrowserSettingsChanged { settings });
        }
        if spaces_changed {
            // Full snapshot replacement cleanly synchronizes spaces, tabs, folders, essentials, and splits across views.
            self.bus.publish(Event::ModelReplaced);
        }
        if let Some(ext_src) = self.current_extension_source() {
            for (id, enabled) in ext_to_toggle {
                let _ = ext_src.set_enabled(&crate::modules::ExtensionId::new(id), enabled);
            }
            for id in ext_to_remove {
                let _ = ext_src.remove_confirmed(&crate::modules::ExtensionId::new(id));
            }
        }
    }

    /// Wipes synced local data (passwords, history, bookmarks, autofill, form history) when signing out with "Delete
    /// data from this device" checked. Preserves Spaces per Zen's `ZenSpacesSyncStore.wipe()` rule!
    pub fn wipe_local_synced_data(&self) {
        let (bookmark_path, folders, history_entries) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.bookmark_folders = root_bookmark_folders();
            state.model.bookmarks.clear();
            if let Some(hs) = &mut state.history_store {
                hs.clear(None);
            }
            state.model.history.clear();
            state.logins_runtime.logins.logins.clear();
            state.autofill_runtime.store = AutofillStore::default();
            state.autofill_runtime.history.entries.clear();
            if let Some(path) = &state.autofill_runtime.history_path {
                let _ = state.autofill_runtime.history.save(path);
            }
            state.sync_ids.bookmark_guids.clear();
            state.sync_ids.bookmark_folder_guids.clear();
            state.sync_ids.bookmark_changes.clear();
            state.sync_ids.deleted_bookmark_guids.clear();
            state.sync_ids.history_guids.clear();
            state.sync_ids.history_changes.clear();
            state.sync_ids.deleted_history_guids.clear();
            state.sync_ids.login_changes.clear();
            state.sync_ids.deleted_login_guids.clear();
            state.sync_ids.address_changes.clear();
            state.sync_ids.deleted_address_guids.clear();
            state.sync_ids.card_changes.clear();
            state.sync_ids.deleted_card_guids.clear();
            state.sync_ids.form_guids.clear();
            state.sync_ids.form_changes.clear();
            state.sync_ids.deleted_form_guids.clear();
            state.sync_ids.deleted_extension_ids.clear();
            Self::save_sync_ids_locked(&state);
            (
                state.bookmark_store_path.clone(),
                state.model.bookmark_folders.clone(),
                state.model.history.clone(),
            )
        };
        if let Some(path) = bookmark_path {
            let rec = bookmark_store::record_from(&folders, &[]);
            let _ = bookmark_store::save_bookmark_store_to(&path, &rec);
        }
        self.bus.publish(Event::BookmarkFoldersChanged { folders });
        self.bus.publish(Event::BookmarksChanged { bookmarks: Vec::new() });
        self.bus.publish(Event::HistoryChanged {
            history: history_entries,
        });
        let _ = self.save_logins();
        self.publish_logins();
        let _ = self.save_autofill();
        self.publish_autofill();
    }

    /// Handles all typed Account, Sync, Send Tab, Close Tab, and Synced Tabs commands.
    pub(super) fn handle_sync_command(&self, command: Command) -> CommandResult {
        let sync_source = self.current_sync_source();
        match command {
            Command::AccountSignIn { entrypoint } => {
                let ep = entrypoint.as_deref().unwrap_or("toolbar");
                if let Some(src) = sync_source {
                    src.begin_sign_in(ep, None)
                } else {
                    self.toast("Sign in with your Firefox account");
                    Ok(())
                }
            }
            Command::AccountReconnect => {
                let email = {
                    let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.model.sync.email.clone()
                };
                if let Some(src) = sync_source {
                    src.begin_sign_in("reauth", email.as_deref())
                } else {
                    self.toast("Reconnect your Firefox account");
                    Ok(())
                }
            }
            Command::AccountSignOut { delete_local_data } => {
                if let Some(src) = sync_source {
                    src.sign_out(delete_local_data)
                } else {
                    if delete_local_data {
                        self.wipe_local_synced_data();
                    }
                    let mut next = self.model().sync;
                    next.status = SyncAccountStatus::SignedOut;
                    next.uid = None;
                    next.email = None;
                    next.display_name = None;
                    next.avatar_url = None;
                    next.avatar_data_url = None;
                    next.sync_enabled = false;
                    next.devices.clear();
                    next.synced_tabs.clear();
                    next.has_ever_signed_in = true;
                    self.feed_sync_state(next);
                    Ok(())
                }
            }
            Command::AccountManage => {
                if let Some(src) = sync_source {
                    src.manage_account()
                } else {
                    Ok(())
                }
            }
            Command::AccountOpenMenu => {
                self.request_view(ViewRequest::AccountMenuToggle);
                Ok(())
            }
            Command::AccountConfirmLink { request_id, allow } => {
                if let Some(src) = sync_source {
                    src.confirm_can_link_account(request_id, allow)
                } else {
                    let mut next = self.model().sync;
                    next.pending_merge_warning = None;
                    self.feed_sync_state(next);
                    Ok(())
                }
            }
            Command::SyncNow => {
                if let Some(src) = sync_source {
                    src.sync_now("user")
                } else {
                    let mut next = self.model().sync;
                    next.last_sync_unix = Some((crate::passwords::now_millis().max(0) as u64) / 1000);
                    next.syncing = false;
                    self.feed_sync_state(next);
                    Ok(())
                }
            }
            Command::SyncDisconnect => {
                if let Some(src) = sync_source {
                    src.disconnect_sync()
                } else {
                    let mut next = self.model().sync;
                    next.sync_enabled = false;
                    next.synced_tabs.clear();
                    self.feed_sync_state(next);
                    Ok(())
                }
            }
            Command::SyncTurnOn => {
                if let Some(src) = sync_source {
                    src.turn_on_sync()
                } else {
                    let mut next = self.model().sync;
                    next.sync_enabled = true;
                    self.feed_sync_state(next);
                    Ok(())
                }
            }
            Command::SyncPromptSignOut => {
                self.request_view(ViewRequest::SyncSignOutPrompt);
                Ok(())
            }
            Command::SyncPromptDisconnect => {
                self.request_view(ViewRequest::SyncDisconnectPrompt);
                Ok(())
            }
            Command::SyncSetEngines {
                bookmarks,
                history,
                passwords,
                addons,
                prefs,
                tabs,
                spaces,
                spaces_normal_tabs,
                addresses,
                creditcards,
            } => {
                let next_engines = {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    let e = &mut state.model.sync.engines;
                    if let Some(v) = bookmarks {
                        e.bookmarks = v;
                    }
                    if let Some(v) = history {
                        e.history = v;
                    }
                    if let Some(v) = passwords {
                        e.passwords = v;
                    }
                    if let Some(v) = addons {
                        e.addons = v;
                    }
                    if let Some(v) = prefs {
                        e.prefs = v;
                    }
                    if let Some(v) = tabs {
                        e.tabs = v;
                    }
                    if let Some(v) = spaces {
                        e.spaces = v;
                    }
                    if let Some(v) = spaces_normal_tabs {
                        e.spaces_normal_tabs = v;
                    }
                    if let Some(v) = addresses {
                        e.addresses = v;
                    }
                    if let Some(v) = creditcards {
                        e.creditcards = v;
                    }
                    *e
                };
                if let Some(src) = sync_source {
                    src.set_engines(next_engines)
                } else {
                    let next = self.model().sync;
                    self.bus.publish(Event::SyncStateChanged { sync: Box::new(next) });
                    Ok(())
                }
            }
            Command::SyncSetDeviceName { name } => {
                let clean = sanitize_device_name(&name);
                if clean.is_empty() {
                    return Err(CommandError::InvalidArgument {
                        command: "sync.set_device_name".to_string(),
                        message: "device name cannot be empty".to_string(),
                    });
                }
                if let Some(src) = sync_source {
                    src.set_device_name(&clean)
                } else {
                    let mut next = self.model().sync;
                    next.device_name = clean;
                    self.feed_sync_state(next);
                    Ok(())
                }
            }
            Command::SyncManageDevices => {
                if let Some(src) = sync_source {
                    src.manage_devices()
                } else {
                    Ok(())
                }
            }
            Command::SyncRefreshDevices => {
                if let Some(src) = sync_source {
                    src.refresh_devices()
                } else {
                    Ok(())
                }
            }
            Command::SyncConfirmRemoteSpaceDelete { space_uuid, delete } => {
                if let Some(src) = sync_source {
                    src.confirm_remote_space_delete(&space_uuid, delete)
                } else {
                    let mut next = self.model().sync;
                    next.pending_remote_space_delete = None;
                    self.feed_sync_state(next);
                    Ok(())
                }
            }
            Command::SyncRestartService => {
                if let Some(src) = sync_source {
                    src.restart_service()
                } else {
                    Ok(())
                }
            }
            Command::TabSendToDevice {
                tab_id,
                url,
                title,
                device_id,
            } => {
                let (resolved_url, resolved_title, is_private) = {
                    let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(explicit_url) = url {
                        let t = title.unwrap_or_else(|| explicit_url.clone());
                        let priv_tab = tab_id.is_some_and(|id| state.model.private_tabs.contains(&id));
                        (explicit_url, t, priv_tab)
                    } else {
                        let target = tab_id.or(state.model.active_tab).and_then(|id| state.model.tab(id));
                        match target {
                            Some(tab) => (
                                tab.url.clone(),
                                tab.display_title(),
                                state.model.private_tabs.contains(&tab.id),
                            ),
                            None => {
                                return Err(CommandError::TargetNotFound {
                                    command: "tab.send_to_device".to_string(),
                                    target: "active tab".to_string(),
                                });
                            }
                        }
                    }
                };
                if let Some(src) = sync_source {
                    src.send_tab(device_id.as_deref(), &resolved_url, &resolved_title, is_private)
                } else {
                    self.toast("Sent!");
                    Ok(())
                }
            }
            Command::TabCloseOnDevice { device_id, url } => {
                if let Some(src) = sync_source {
                    src.close_remote_tab(&device_id, &url)
                } else {
                    let mut next = self.model().sync;
                    for dev in &mut next.synced_tabs {
                        if dev.device_id == device_id {
                            dev.tabs.retain(|t| t.url != url);
                        }
                    }
                    self.feed_sync_state(next);
                    self.toast("Closed tab on device");
                    Ok(())
                }
            }
            Command::SyncedTabsOpen => {
                self.request_view(ViewRequest::LibraryOpen {
                    section: Some(LibrarySection::SyncedTabs),
                });
                Ok(())
            }
            other => Err(CommandError::UnknownCommand(other.name().to_string())),
        }
    }
}

// =====================================================================================================================
// Internal snapshot / merge helpers

fn format_received_tabs_notification(tabs: &[ReceivedTab], sender_device: Option<&str>) -> (String, String) {
    if tabs.len() == 1 {
        let title = match sender_device.filter(|s| !s.is_empty()) {
            Some(name) => format!("Tab from {name}"),
            None => "Tab Received".to_string(),
        };
        let url = &tabs[0].url;
        let body = if let Some(pos) = url.find(['?', '#']) {
            format!("{}\u{2026}", &url[..pos])
        } else {
            url.clone()
        };
        (title, body)
    } else {
        let count = tabs.len();
        let body = match sender_device.filter(|s| !s.is_empty()) {
            Some(name) => format!("{count} tabs have arrived from {name}"),
            None => format!("{count} tabs have arrived"),
        };
        ("Tabs Received".to_string(), body)
    }
}

fn apply_bookmarks_delta_locked(state: &mut super::StubState, delta: &SyncRemoteDelta) {
    // 1. Delete tombstones.
    let del_set: HashSet<&str> = delta.delete_bookmark_guids.iter().map(String::as_str).collect();
    if !del_set.is_empty() {
        let del_bmk_ids: HashSet<u64> = state
            .sync_ids
            .bookmark_guids
            .iter()
            .filter(|(_, g)| del_set.contains(g.as_str()))
            .map(|(id, _)| *id)
            .collect();
        state.model.bookmarks.retain(|b| !del_bmk_ids.contains(&b.id.0));
        state.sync_ids.bookmark_guids.retain(|id, _| !del_bmk_ids.contains(id));

        let del_folder_ids: HashSet<u64> = state
            .sync_ids
            .bookmark_folder_guids
            .iter()
            .filter(|(id, g)| bookmark_root_guid(**id).is_none() && del_set.contains(g.as_str()))
            .map(|(id, _)| *id)
            .collect();
        state.model.bookmark_folders.retain(|f| !del_folder_ids.contains(&f.id));
        state
            .sync_ids
            .bookmark_folder_guids
            .retain(|id, _| !del_folder_ids.contains(id));
    }

    // 2. Upsert folders.
    let mut guid_to_folder_id: HashMap<String, u64> = state
        .sync_ids
        .bookmark_folder_guids
        .iter()
        .map(|(id, g)| (g.clone(), *id))
        .collect();
    for root in [1, 2, 3, MOBILE_BOOKMARKS] {
        if let Some(g) = bookmark_root_guid(root) {
            guid_to_folder_id.insert(g.to_string(), root);
        }
    }

    let mut next_folder_id = state
        .model
        .bookmark_folders
        .iter()
        .map(|f| f.id)
        .max()
        .unwrap_or(MOBILE_BOOKMARKS)
        .max(MOBILE_BOOKMARKS)
        + 1;

    for folder in &delta.upsert_bookmark_folders {
        if let Some(root_id) = bookmark_root_id_from_guid(&folder.guid) {
            if !state.model.bookmark_folders.iter().any(|f| f.id == root_id) {
                state.model.bookmark_folders.push(BookmarkFolder {
                    id: root_id,
                    title: if folder.title.is_empty() {
                        "Mobile Bookmarks".to_string()
                    } else {
                        folder.title.clone()
                    },
                    parent: None,
                });
            }
            continue;
        }
        let parent_id = folder
            .parent_guid
            .as_deref()
            .and_then(|pg| guid_to_folder_id.get(pg).copied())
            .or(Some(BOOKMARKS_TOOLBAR));
        if let Some(&local_id) = guid_to_folder_id.get(&folder.guid) {
            if let Some(existing) = state.model.bookmark_folders.iter_mut().find(|f| f.id == local_id) {
                existing.title = folder.title.clone();
                existing.parent = parent_id;
            }
        } else {
            let id = next_folder_id;
            next_folder_id += 1;
            state.model.bookmark_folders.push(BookmarkFolder {
                id,
                title: folder.title.clone(),
                parent: parent_id,
            });
            state.sync_ids.bookmark_folder_guids.insert(id, folder.guid.clone());
            guid_to_folder_id.insert(folder.guid.clone(), id);
        }
    }

    // 3. Upsert bookmarks.
    let mut guid_to_bmk_id: HashMap<String, u64> = state
        .sync_ids
        .bookmark_guids
        .iter()
        .map(|(id, g)| (g.clone(), *id))
        .collect();
    let mut next_bmk_id = state.model.bookmarks.iter().map(|b| b.id.0).max().unwrap_or(0) + 1;

    for bmk in &delta.upsert_bookmarks {
        let folder_id = guid_to_folder_id
            .get(&bmk.parent_guid)
            .copied()
            .unwrap_or(BOOKMARKS_TOOLBAR);
        let folder_title = state
            .model
            .bookmark_folders
            .iter()
            .find(|f| f.id == folder_id)
            .map(|f| f.title.clone());
        if let Some(&local_id) = guid_to_bmk_id.get(&bmk.guid) {
            if let Some(existing) = state.model.bookmarks.iter_mut().find(|b| b.id.0 == local_id) {
                existing.url = bmk.url.clone();
                existing.title = bmk.title.clone();
                existing.folder_id = folder_id;
                existing.folder = folder_title;
            }
        } else {
            let id = next_bmk_id;
            next_bmk_id += 1;
            state.model.bookmarks.push(Bookmark {
                id: BookmarkId(id),
                url: bmk.url.clone(),
                title: bmk.title.clone(),
                favicon: None,
                folder: folder_title,
                created_at_unix: bmk.date_added_ms / 1000,
                folder_id,
                spaces: Vec::new(),
            });
            state.sync_ids.bookmark_guids.insert(id, bmk.guid.clone());
            guid_to_bmk_id.insert(bmk.guid.clone(), id);
        }
    }
}

fn apply_history_delta_locked(state: &mut super::StubState, delta: &SyncRemoteDelta) {
    let del_set: HashSet<&str> = delta.delete_history_guids.iter().map(String::as_str).collect();
    if !del_set.is_empty() {
        let del_urls: Vec<String> = state
            .sync_ids
            .history_guids
            .iter()
            .filter(|(_, g)| del_set.contains(g.as_str()))
            .map(|(url, _)| url.clone())
            .collect();
        for url in &del_urls {
            if state.history_store.is_none() {
                state.model.history.retain(|h| h.url != *url);
            }
            state.sync_ids.history_guids.remove(url);
        }
        if let Some(hs) = &mut state.history_store {
            hs.remove_all(del_urls);
        }
    }

    for place in &delta.upsert_history {
        state
            .sync_ids
            .history_guids
            .insert(place.url.clone(), place.guid.clone());
        let latest_secs = place
            .visits
            .first()
            .map(|v| v.date_us / 1_000_000)
            .unwrap_or_else(|| (crate::passwords::now_millis().max(0) as u64) / 1000);
        if let Some(hs) = &mut state.history_store {
            let title_opt = (!place.title.is_empty()).then_some(place.title.as_str());
            let _ = hs.visit(&place.url, title_opt, latest_secs, false);
            if !place.title.is_empty() {
                let _ = hs.retitle(&place.url, &place.title);
            }
        } else if let Some(existing) = state.model.history.iter_mut().find(|h| h.url == place.url) {
            if !place.title.is_empty() {
                existing.title = place.title.clone();
            }
            existing.visited_at_unix = existing.visited_at_unix.max(latest_secs);
            existing.visit_count = existing.visit_count.max(place.visits.len().max(1) as u32);
        } else {
            let next_id = state.model.history.iter().map(|h| h.id.0).max().unwrap_or(0) + 1;
            state.model.history.push(crate::model::HistoryEntry {
                id: crate::model::HistoryEntryId(next_id),
                url: place.url.clone(),
                title: place.title.clone(),
                visited_at_unix: latest_secs,
                visit_count: place.visits.len().max(1) as u32,
            });
        }
    }
    if let Some(hs) = &state.history_store {
        state.model.history = hs.entries();
    }
}

fn build_spaces_snapshot_locked(state: &mut super::StubState) -> SyncedSpacesSnapshot {
    let spaces_list = state.model.spaces.clone();
    let folders_list = state.model.folders.clone();
    let splits_list = state.model.split_groups.clone();
    let tabs_list = state.model.tabs.clone();
    let essentials_list = state.model.essentials.clone();
    let private_tabs = state.model.private_tabs.clone();
    let folder_parents = state.model.folder_parents.clone();

    let mut space_uuid_by_id: HashMap<SpaceId, String> = HashMap::new();
    for s in &spaces_list {
        let uuid = state.sync_ids.space_uuid_for(s.id);
        space_uuid_by_id.insert(s.id, uuid);
    }
    let mut folder_sync_by_id: HashMap<FolderId, String> = HashMap::new();
    for f in &folders_list {
        let fid = state.sync_ids.folder_sync_id_for(f.id);
        folder_sync_by_id.insert(f.id, fid);
    }
    let mut split_sync_by_id: HashMap<SplitGroupId, String> = HashMap::new();
    for g in &splits_list {
        let sid = state.sync_ids.split_sync_id_for(g.id);
        split_sync_by_id.insert(g.id, sid);
    }
    let mut tab_sync_by_id: HashMap<TabId, String> = HashMap::new();
    for t in &tabs_list {
        if !private_tabs.contains(&t.id) {
            let tid = state.sync_ids.tab_sync_id_for(t.id);
            tab_sync_by_id.insert(t.id, tid);
        }
    }

    let mut synced_tabs = Vec::new();
    for t in &tabs_list {
        if private_tabs.contains(&t.id) || state.model.is_glance_tab(t.id) {
            continue;
        }
        let Some(tid) = tab_sync_by_id.get(&t.id).cloned() else {
            continue;
        };
        if t.kind == TabKind::Background {
            continue;
        }
        let is_essential = t.kind == TabKind::Essential;
        let is_pinned = matches!(t.kind, TabKind::Pinned | TabKind::Essential);
        let url = if is_pinned {
            state
                .model
                .pinned_urls
                .get(&t.id)
                .cloned()
                .filter(|u| !u.is_empty() && u != "about:blank")
                .unwrap_or_else(|| t.url.clone())
        } else {
            t.url.clone()
        };
        if url.is_empty() || url == "about:blank" {
            continue;
        }
        synced_tabs.push(SyncedSpaceTab {
            tab_id: tid,
            url,
            title: t.display_title(),
            icon: t.favicon.clone().unwrap_or_default(),
            container_guid: None,
            essential: is_essential,
            pinned: is_pinned,
            workspace_uuid: if is_essential {
                None
            } else {
                t.space_id.and_then(|sid| space_uuid_by_id.get(&sid).cloned())
            },
            folder_id: t.folder_id.and_then(|fid| folder_sync_by_id.get(&fid).cloned()),
            static_label: t.custom_title.clone(),
            has_static_icon: false,
            default_container: false,
        });
    }

    let synced_splits: Vec<SyncedSpaceSplit> = splits_list
        .iter()
        .filter_map(|g| {
            let sid = split_sync_by_id.get(&g.id)?.clone();
            let member_ids: Vec<String> = g
                .tab_ids
                .iter()
                .filter_map(|tid| tab_sync_by_id.get(tid).cloned())
                .collect();
            if member_ids.len() < 2 {
                return None;
            }
            let first_pinned = g
                .tab_ids
                .first()
                .and_then(|tid| tabs_list.iter().find(|t| t.id == *tid))
                .is_some_and(|t| matches!(t.kind, TabKind::Pinned | TabKind::Essential));
            let grid_type = match g.direction {
                SplitDirection::Horizontal => "vsep",
                SplitDirection::Vertical => "hsep",
                SplitDirection::Grid => "grid",
            };
            Some(SyncedSpaceSplit {
                split_id: sid,
                grid_type: grid_type.to_string(),
                pinned: first_pinned,
                tabs: member_ids,
                workspace_uuid: space_uuid_by_id.get(&g.space_id).cloned(),
                folder_id: None,
            })
        })
        .collect();

    let synced_folders: Vec<SyncedSpaceFolder> = folders_list
        .iter()
        .filter_map(|f| {
            let fid = folder_sync_by_id.get(&f.id)?.clone();
            let mut children: Vec<String> = f
                .tab_ids
                .iter()
                .filter_map(|tid| tab_sync_by_id.get(tid).cloned())
                .collect();
            for sub in &folders_list {
                if folder_parents.get(&sub.id) == Some(&f.id)
                    && let Some(sub_fid) = folder_sync_by_id.get(&sub.id)
                {
                    children.push(sub_fid.clone());
                }
            }
            Some(SyncedSpaceFolder {
                folder_id: fid,
                name: f.name.clone(),
                icon: (!f.icon.is_empty()).then(|| f.icon.clone()),
                workspace_uuid: space_uuid_by_id.get(&f.space_id).cloned(),
                parent_folder_id: folder_parents
                    .get(&f.id)
                    .and_then(|pid| folder_sync_by_id.get(pid).cloned()),
                live: None,
                children,
            })
        })
        .collect();

    // A space's container goes out as Zen's container record of that name, made once and kept by guid.
    let mut container_guid_of_space: HashMap<SpaceId, String> = HashMap::new();
    for space in &spaces_list {
        let profile = state.model.space_appearance(space.id).profile;
        let profile = profile.trim().to_string();
        if profile.is_empty() || profile.eq_ignore_ascii_case("default") {
            continue;
        }
        let guid = match state
            .sync_ids
            .containers
            .iter()
            .find(|container| container.name.eq_ignore_ascii_case(&profile))
        {
            Some(container) => container.guid.clone(),
            None => {
                let guid = format!(
                    "zendia-{}",
                    profile
                        .to_ascii_lowercase()
                        .chars()
                        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                        .collect::<String>()
                );
                state.sync_ids.containers.push(zendia_sync_protocol::SyncedContainer {
                    guid: guid.clone(),
                    name: profile.clone(),
                    icon: "fingerprint".to_string(),
                    color: "blue".to_string(),
                });
                guid
            }
        };
        container_guid_of_space.insert(space.id, guid);
    }

    let synced_spaces: Vec<SyncedSpace> = spaces_list
        .iter()
        .map(|s| {
            let uuid = space_uuid_by_id[&s.id].clone();
            let mut children = Vec::new();
            for f in &folders_list {
                if f.space_id == s.id && !folder_parents.contains_key(&f.id) {
                    children.push(folder_sync_by_id[&f.id].clone());
                }
            }
            for t in &tabs_list {
                if t.space_id == Some(s.id)
                    && t.kind != TabKind::Essential
                    && t.folder_id.is_none()
                    && let Some(tid) = tab_sync_by_id.get(&t.id)
                {
                    children.push(tid.clone());
                }
            }
            let stops: Vec<serde_json::Value> = s
                .gradient
                .stops
                .iter()
                .map(|(r, g, b)| serde_json::json!({"c": [r, g, b]}))
                .collect();
            let theme = serde_json::json!({
                "type": "gradient",
                "gradientColors": stops,
                "opacity": s.gradient.opacity,
                "rotation": s.gradient.angle_deg,
                "texture": 0,
            });
            SyncedSpace {
                uuid,
                name: s.name.clone(),
                icon: (!s.icon.is_empty()).then(|| s.icon.clone()),
                theme: Some(theme),
                container_guid: container_guid_of_space.get(&s.id).cloned(),
                children,
            }
        })
        .collect();

    let mut essentials_map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut ordered_ess = essentials_list;
    ordered_ess.sort_by_key(|e| e.order);
    let ess_ids: Vec<String> = ordered_ess
        .iter()
        .filter_map(|e| tab_sync_by_id.get(&e.tab_id).cloned())
        .collect();
    if !ess_ids.is_empty() {
        essentials_map.insert("default".to_string(), ess_ids);
    }

    let layout = SyncedSpacesLayout {
        spaces: synced_spaces.iter().map(|s| s.uuid.clone()).collect(),
        essentials: essentials_map,
    };

    SyncedSpacesSnapshot {
        containers: state.sync_ids.containers.clone(),
        spaces: synced_spaces,
        tabs: synced_tabs,
        folders: synced_folders,
        splits: synced_splits,
        layout: Some(layout),
        collection_stamp: state.sync_ids.spaces_collection_stamp,
    }
}

fn apply_spaces_delta_locked(state: &mut super::StubState, delta: &SyncedSpacesDelta) {
    // 1. Containers passthrough.
    for guid in &delta.delete_container_guids {
        state.sync_ids.containers.retain(|c| &c.guid != guid);
    }
    for c in &delta.upsert_containers {
        if let Some(existing) = state.sync_ids.containers.iter_mut().find(|x| x.guid == c.guid) {
            *existing = c.clone();
        } else {
            state.sync_ids.containers.push(c.clone());
        }
    }

    // 2. Delete tabs, splits, folders, approved spaces.
    if !delta.delete_tab_ids.is_empty() {
        let del: HashSet<&str> = delta.delete_tab_ids.iter().map(String::as_str).collect();
        let tab_ids: HashSet<u64> = state
            .sync_ids
            .tab_sync_ids
            .iter()
            .filter(|(_, sid)| del.contains(sid.as_str()))
            .map(|(id, _)| *id)
            .collect();
        state.model.tabs.retain(|t| !tab_ids.contains(&t.id.0));
        state.model.pinned_tabs.retain(|p| !tab_ids.contains(&p.tab_id.0));
        state.model.essentials.retain(|e| !tab_ids.contains(&e.tab_id.0));
        state.sync_ids.tab_sync_ids.retain(|id, _| !tab_ids.contains(id));
    }
    if !delta.delete_split_ids.is_empty() {
        let del: HashSet<&str> = delta.delete_split_ids.iter().map(String::as_str).collect();
        let split_ids: HashSet<u64> = state
            .sync_ids
            .split_sync_ids
            .iter()
            .filter(|(_, sid)| del.contains(sid.as_str()))
            .map(|(id, _)| *id)
            .collect();
        state.model.split_groups.retain(|g| !split_ids.contains(&g.id.0));
        state.sync_ids.split_sync_ids.retain(|id, _| !split_ids.contains(id));
    }

    // 3. Upsert spaces.
    let mut uuid_to_space: HashMap<String, SpaceId> = state
        .sync_ids
        .space_uuids
        .iter()
        .map(|(id, u)| (u.clone(), SpaceId(*id)))
        .collect();
    let mut next_space_id = state.model.spaces.iter().map(|s| s.id.0).max().unwrap_or(0) + 1;

    for sp in &delta.upsert_spaces {
        let gradient = parse_zen_theme_gradient(sp.theme.as_ref());
        // The space's container, by the name of its container record (Zendia knows containers by name).
        let container_name = sp.container_guid.as_ref().and_then(|guid| {
            state
                .sync_ids
                .containers
                .iter()
                .find(|container| &container.guid == guid)
                .map(|container| container.name.clone())
        });
        if let Some(&sid) = uuid_to_space.get(&sp.uuid) {
            if let Some(existing) = state.model.spaces.iter_mut().find(|s| s.id == sid) {
                existing.name = sp.name.clone();
                if let Some(icon) = &sp.icon {
                    existing.icon = icon.clone();
                }
                if let Some(grad) = gradient {
                    existing.gradient = grad;
                }
            }
            let mut appearance = state.model.space_appearance(sid);
            appearance.profile = container_name.clone().unwrap_or_else(|| "Default".to_string());
            state.model.space_appearances.insert(sid, appearance);
        } else {
            let sid = SpaceId(next_space_id);
            next_space_id += 1;
            state.model.spaces.push(Space {
                id: sid,
                name: if sp.name.is_empty() {
                    "Synced Space".to_string()
                } else {
                    sp.name.clone()
                },
                icon: sp.icon.clone().unwrap_or_else(|| "spaces".to_string()),
                gradient: gradient.unwrap_or(SpaceGradient {
                    stops: vec![(86, 128, 214), (48, 72, 132)],
                    angle_deg: 135.0,
                    opacity: 0.45,
                }),
                last_active_tab: None,
            });
            state.sync_ids.space_uuids.insert(sid.0, sp.uuid.clone());
            uuid_to_space.insert(sp.uuid.clone(), sid);
            if let Some(name) = &container_name {
                let mut appearance = state.model.space_appearance(sid);
                appearance.profile = name.clone();
                state.model.space_appearances.insert(sid, appearance);
            }
        }
    }

    // 4. Upsert folders.
    let mut fid_to_folder: HashMap<String, FolderId> = state
        .sync_ids
        .folder_sync_ids
        .iter()
        .map(|(id, fid)| (fid.clone(), FolderId(*id)))
        .collect();
    let default_space = state
        .model
        .active_space
        .or_else(|| state.model.spaces.first().map(|s| s.id));

    for f in &delta.upsert_folders {
        let space_id = f
            .workspace_uuid
            .as_deref()
            .and_then(|u| uuid_to_space.get(u).copied())
            .or(default_space)
            .unwrap_or(SpaceId(1));
        if let Some(&local_fid) = fid_to_folder.get(&f.folder_id) {
            if let Some(existing) = state.model.folders.iter_mut().find(|x| x.id == local_fid) {
                existing.name = f.name.clone();
                existing.space_id = space_id;
                if let Some(icon) = &f.icon {
                    existing.icon = icon.clone();
                }
            }
        } else {
            let local_fid = FolderId(state.next_folder_id);
            state.next_folder_id += 1;
            state.model.folders.push(Folder {
                id: local_fid,
                space_id,
                name: if f.name.is_empty() {
                    "Folder".to_string()
                } else {
                    f.name.clone()
                },
                icon: f.icon.clone().unwrap_or_else(|| "folder".to_string()),
                collapsed: true,
                tab_ids: Vec::new(),
            });
            state.sync_ids.folder_sync_ids.insert(local_fid.0, f.folder_id.clone());
            fid_to_folder.insert(f.folder_id.clone(), local_fid);
        }
    }
    for f in &delta.upsert_folders {
        if let (Some(&child_id), Some(parent_sync_id)) = (fid_to_folder.get(&f.folder_id), &f.parent_folder_id)
            && let Some(&parent_id) = fid_to_folder.get(parent_sync_id)
        {
            state.model.folder_parents.insert(child_id, parent_id);
        }
    }

    // 5. Upsert tabs (materialized unloaded/lazy so syncing doesn't eagerly load every page).
    let mut tid_to_tab: HashMap<String, TabId> = state
        .sync_ids
        .tab_sync_ids
        .iter()
        .map(|(id, sid)| (sid.clone(), TabId(*id)))
        .collect();
    for t in &delta.upsert_tabs {
        let space_id = if t.essential {
            None
        } else {
            t.workspace_uuid
                .as_deref()
                .and_then(|u| uuid_to_space.get(u).copied())
                .or(default_space)
        };
        let folder_id = t.folder_id.as_deref().and_then(|fid| fid_to_folder.get(fid).copied());
        let kind = if t.essential {
            TabKind::Essential
        } else if t.pinned {
            TabKind::Pinned
        } else {
            TabKind::Normal
        };

        let local_tid = if let Some(&existing_id) = tid_to_tab.get(&t.tab_id) {
            if let Some(existing) = state.model.tabs.iter_mut().find(|x| x.id == existing_id) {
                existing.url = t.url.clone();
                existing.title = t.title.clone();
                existing.custom_title = t.static_label.clone();
                existing.space_id = space_id;
                existing.folder_id = folder_id;
                existing.kind = kind;
            }
            existing_id
        } else {
            let local_tid = state.alloc_unloaded_tab_id();
            state.model.tabs.push(Tab {
                id: local_tid,
                view_id: None,
                space_id,
                folder_id,
                split_group_id: None,
                kind,
                title: if t.title.is_empty() {
                    t.url.clone()
                } else {
                    t.title.clone()
                },
                custom_title: t.static_label.clone(),
                url: t.url.clone(),
                favicon: (!t.icon.is_empty()).then(|| t.icon.clone()),
                favicon_image: None,
                is_loading: false,
                can_navigate_back: false,
                can_navigate_forward: false,
                can_undo: false,
                can_redo: false,
                is_node_picker_active: false,
                is_audible: false,
                is_muted: false,
                closing: false,
            });
            state.model.unloaded_tabs.insert(local_tid);
            state.sync_ids.tab_sync_ids.insert(local_tid.0, t.tab_id.clone());
            tid_to_tab.insert(t.tab_id.clone(), local_tid);
            local_tid
        };

        if kind == TabKind::Essential {
            state.model.pinned_tabs.retain(|p| p.tab_id != local_tid);
            if !state.model.essentials.iter().any(|e| e.tab_id == local_tid) {
                let order = state.model.essentials.len();
                state.model.essentials.push(Essential {
                    tab_id: local_tid,
                    order,
                });
            }
            state.model.pinned_urls.insert(local_tid, t.url.clone());
        } else if kind == TabKind::Pinned {
            state.model.essentials.retain(|e| e.tab_id != local_tid);
            if let Some(sid) = space_id
                && !state.model.pinned_tabs.iter().any(|p| p.tab_id == local_tid)
            {
                let order = state.model.pinned_tabs.len();
                state.model.pinned_tabs.push(PinnedTab {
                    tab_id: local_tid,
                    space_id: sid,
                    order,
                });
            }
            state.model.pinned_urls.insert(local_tid, t.url.clone());
        } else {
            state.model.essentials.retain(|e| e.tab_id != local_tid);
            state.model.pinned_tabs.retain(|p| p.tab_id != local_tid);
            state.model.pinned_urls.remove(&local_tid);
        }
        if let Some(fid) = folder_id
            && let Some(folder) = state.model.folders.iter_mut().find(|f| f.id == fid)
            && !folder.tab_ids.contains(&local_tid)
        {
            folder.tab_ids.push(local_tid);
        }
    }

    // 6. Upsert splits.
    let mut sid_to_split: HashMap<String, SplitGroupId> = state
        .sync_ids
        .split_sync_ids
        .iter()
        .map(|(id, sid)| (sid.clone(), SplitGroupId(*id)))
        .collect();
    for sp in &delta.upsert_splits {
        let members: Vec<TabId> = sp.tabs.iter().filter_map(|t| tid_to_tab.get(t).copied()).collect();
        if members.len() < 2 {
            continue;
        }
        let direction = match sp.grid_type.as_str() {
            "vsep" => SplitDirection::Horizontal,
            "hsep" => SplitDirection::Vertical,
            _ => SplitDirection::Grid,
        };
        let space_id = sp
            .workspace_uuid
            .as_deref()
            .and_then(|u| uuid_to_space.get(u).copied())
            .or(default_space)
            .unwrap_or(SpaceId(1));
        let ratios = vec![1.0 / (members.len() as f32); members.len()];
        let local_gid = if let Some(&gid) = sid_to_split.get(&sp.split_id) {
            if let Some(existing) = state.model.split_groups.iter_mut().find(|g| g.id == gid) {
                existing.direction = direction;
                existing.tab_ids = members.clone();
                existing.ratios = ratios;
                existing.space_id = space_id;
            }
            gid
        } else {
            let gid = SplitGroupId(state.next_split_id);
            state.next_split_id += 1;
            state.model.split_groups.push(SplitGroup {
                id: gid,
                space_id,
                direction,
                tab_ids: members.clone(),
                ratios,
                tree: None,
                zoomed_tab: None,
            });
            state.sync_ids.split_sync_ids.insert(gid.0, sp.split_id.clone());
            sid_to_split.insert(sp.split_id.clone(), gid);
            gid
        };
        for tid in members {
            if let Some(tab) = state.model.tabs.iter_mut().find(|t| t.id == tid) {
                tab.split_group_id = Some(local_gid);
            }
        }
    }

    // 7. Delete folders & approved spaces (never deleting the last space).
    if !delta.delete_folder_ids.is_empty() {
        let del: HashSet<&str> = delta.delete_folder_ids.iter().map(String::as_str).collect();
        let fids: HashSet<u64> = state
            .sync_ids
            .folder_sync_ids
            .iter()
            .filter(|(_, fid)| del.contains(fid.as_str()))
            .map(|(id, _)| *id)
            .collect();
        state.model.folders.retain(|f| !fids.contains(&f.id.0));
        state.sync_ids.folder_sync_ids.retain(|id, _| !fids.contains(id));
    }
    for del_uuid in &delta.delete_space_uuids {
        if state.model.spaces.len() <= 1 {
            break;
        }
        if let Some(&sid) = uuid_to_space.get(del_uuid) {
            state.model.spaces.retain(|s| s.id != sid);
            state.sync_ids.space_uuids.remove(&sid.0);
            if state.model.active_space == Some(sid) {
                state.model.active_space = state.model.spaces.first().map(|s| s.id);
            }
        }
    }

    // 8. Layout ordering (`spaces` order).
    if let Some(layout) = &delta.layout
        && !layout.spaces.is_empty()
    {
        let mut order_rank: HashMap<SpaceId, usize> = HashMap::new();
        for (idx, u) in layout.spaces.iter().enumerate() {
            if let Some(&sid) = uuid_to_space.get(u) {
                order_rank.insert(sid, idx);
            }
        }
        let fallback = layout.spaces.len();
        state
            .model
            .spaces
            .sort_by_key(|s| order_rank.get(&s.id).copied().unwrap_or(fallback));
    }

    state.sync_ids.spaces_collection_stamp = state.sync_ids.spaces_collection_stamp.saturating_add(1);
}

fn parse_zen_theme_gradient(theme: Option<&serde_json::Value>) -> Option<SpaceGradient> {
    let obj = theme?.as_object()?;
    let stops: Vec<(u8, u8, u8)> = obj
        .get("gradientColors")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let c = item.get("c")?.as_array()?;
                    if c.len() >= 3 {
                        Some((
                            c[0].as_u64()?.min(255) as u8,
                            c[1].as_u64()?.min(255) as u8,
                            c[2].as_u64()?.min(255) as u8,
                        ))
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    if stops.is_empty() {
        return None;
    }
    let angle_deg = obj.get("rotation").and_then(|v| v.as_f64()).unwrap_or(135.0) as f32;
    let opacity = obj.get("opacity").and_then(|v| v.as_f64()).unwrap_or(0.45) as f32;
    Some(SpaceGradient {
        stops,
        angle_deg,
        opacity,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::address_bar::AddressBarResultKind;
    use crate::commands::Command;
    use zendia_sync_protocol::{
        BOOKMARK_ROOT_TOOLBAR_GUID, SyncDeviceType, SyncedBookmarkItem, SyncedDeviceTabs, SyncedFormHistory,
        SyncedHistoryPlace, SyncedLogin, SyncedRemoteTab, SyncedSpace, SyncedSpacesDelta, SyncedVisit,
    };

    /// What clearing leaves readable in the profile, for every way to clear.
    #[test]
    fn cleared_history_and_forms_leave_the_files_of_the_profile() {
        use crate::history::{HistoryClearRange, current_unix_secs, day_index};
        type Clear = fn(&StubBackend);
        let ways: [(&str, Clear); 10] = [
            ("delete", |core| {
                let entry_id = core.model().history[0].id;
                core.invoke(Command::HistoryDelete { entry_id }).unwrap();
            }),
            ("forget site", |core| {
                let host = "secret.test".to_string();
                core.invoke(Command::HistoryForgetSite { host }).unwrap();
            }),
            ("last hour", |core| {
                let range = HistoryClearRange::LastHour;
                core.invoke(Command::HistoryClear { range }).unwrap();
            }),
            ("everything", |core| {
                let range = HistoryClearRange::All;
                core.invoke(Command::HistoryClear { range }).unwrap();
            }),
            ("range", |core| {
                let now = current_unix_secs();
                core.invoke(Command::HistoryClearBetween {
                    since_unix: now - 60,
                    until_unix: now + 60,
                })
                .unwrap();
            }),
            ("day", |core| {
                let day_index = day_index(core.model().history[0].visited_at_unix);
                core.invoke(Command::HistoryClearDay { day_index }).unwrap();
            }),
            ("engine", |core| core.feed_engine_history_cleared_since(None)),
            ("dialog", |core| {
                use crate::privacy::{ClearDataDialogMode, ClearDataItem};
                core.invoke(Command::ClearDataDialogOpen {
                    mode: ClearDataDialogMode::ClearHistory,
                    from_settings: false,
                })
                .unwrap();
                core.invoke(Command::ClearDataToggleItem {
                    item: ClearDataItem::FormData,
                    checked: true,
                })
                .unwrap();
                core.invoke(Command::ClearDataConfirm).unwrap();
            }),
            ("forms", |core| core.invoke(Command::FormHistoryClear).unwrap()),
            ("another device", |core| {
                let (pages, forms) = {
                    let state = core.state.lock().unwrap();
                    let guids = |map: &std::collections::BTreeMap<String, String>| map.values().cloned().collect();
                    (guids(&state.sync_ids.history_guids), guids(&state.sync_ids.form_guids))
                };
                core.apply_sync_remote_delta(SyncRemoteDelta {
                    delete_history_guids: pages,
                    delete_form_guids: forms,
                    ..Default::default()
                });
            }),
        ];
        for (way, clear) in ways {
            let dir = std::env::temp_dir().join(format!("zendia-cleared-{}", crate::passwords::new_guid()));
            let (history, forms, ids) = (
                dir.join("history.jsonl"),
                dir.join("forms.json"),
                dir.join("sync-ids.json"),
            );
            let core = StubBackend::new();
            core.attach_history(Some(history.clone()));
            core.attach_autofill(None, Some(forms.clone()));
            core.attach_sync_ids(Some(ids.clone()));
            core.feed_visit(TabId(987_654), "https://secret.test/page", Some("Title"), false);
            {
                let mut state = core.state.lock().unwrap();
                let now = crate::passwords::now_millis();
                state.autofill_runtime.history.add("q", "typed words", now);
                state.sync_ids.mark_form_changed("q", "typed words");
                StubBackend::save_sync_ids_locked(&state);
            }
            core.save_form_history();
            let read = |path: &std::path::Path| std::fs::read_to_string(path).unwrap();
            assert!(read(&ids).contains("secret.test") && read(&ids).contains("typed words"));

            clear(&core);

            let pages = way == "forms";
            let typed = !matches!(way, "forms" | "dialog" | "another device");
            assert_eq!(read(&history).contains("secret.test"), pages, "{way}: history");
            assert_eq!(read(&ids).contains("secret.test"), pages, "{way}: sync ids");
            assert_eq!(read(&forms).contains("typed words"), typed, "{way}: forms");
            assert_eq!(read(&ids).contains("typed words"), typed, "{way}: sync ids of forms");
            // Only deleting pages is passed on to other devices, not clearing this one.
            let passed_on = !core.state.lock().unwrap().sync_ids.deleted_history_guids.is_empty();
            assert_eq!(passed_on, matches!(way, "delete" | "range"), "{way}: tombstones");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn unreadable_histories_do_not_cost_their_sync_ids() {
        let dir = std::env::temp_dir().join(format!("zendia-cleared-{}", crate::passwords::new_guid()));
        let (history, forms, ids) = (
            dir.join("history.jsonl"),
            dir.join("forms.json"),
            dir.join("sync-ids.json"),
        );
        let mut before = crate::sync::SyncIdIndex::default();
        before.mark_history_changed("https://kept.test/");
        before.mark_form_changed("q", "typed words");
        before.save(&ids).unwrap();
        // Reading a folder fails, as reading a locked file does.
        std::fs::create_dir_all(&history).unwrap();
        std::fs::create_dir_all(&forms).unwrap();

        let core = StubBackend::new();
        core.attach_history(Some(history));
        core.attach_autofill(None, Some(forms));
        core.attach_sync_ids(Some(ids.clone()));
        assert_eq!(crate::sync::SyncIdIndex::load(&ids), before);

        // Clearing everything is no guess about what was in them.
        core.invoke(Command::FormHistoryClear).unwrap();
        assert!(!std::fs::read_to_string(&ids).unwrap().contains("typed words"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clearing_again_repeats_a_failed_save_of_the_sync_ids() {
        use crate::history::HistoryClearRange;
        let dir = std::env::temp_dir().join(format!("zendia-cleared-{}", crate::passwords::new_guid()));
        let ids = dir.join("sync-ids.json");
        let core = StubBackend::new();
        core.attach_history(Some(dir.join("history.jsonl")));
        core.attach_sync_ids(Some(ids.clone()));
        core.feed_visit(TabId(987_654), "https://secret.test/", None, false);
        // A folder where the save puts its temporary file makes it fail.
        let blocker = ids.with_extension("json.tmp");
        std::fs::create_dir(&blocker).unwrap();
        let range = HistoryClearRange::LastHour;
        core.invoke(Command::HistoryClear { range }).unwrap();
        assert!(std::fs::read_to_string(&ids).unwrap().contains("secret.test"));
        std::fs::remove_dir(&blocker).unwrap();
        core.invoke(Command::HistoryClear { range }).unwrap();
        assert!(!std::fs::read_to_string(&ids).unwrap().contains("secret.test"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loading_sync_ids_drops_addresses_cleared_by_older_versions() {
        let dir = std::env::temp_dir().join(format!("zendia-cleared-{}", crate::passwords::new_guid()));
        let (history, ids) = (dir.join("history.jsonl"), dir.join("sync-ids.json"));
        let mut old = crate::sync::SyncIdIndex::default();
        old.mark_history_changed("https://secret.test/");
        old.mark_history_changed("https://kept.test/");
        let kept_guid = old.history_guids["https://kept.test/"].clone();
        old.save(&ids).unwrap();
        let mut store = crate::history_store::HistoryStore::open(Some(history.clone()));
        store.visit("https://kept.test/", None, 100, false);

        let core = StubBackend::new();
        core.attach_history(Some(history));
        core.attach_sync_ids(Some(ids.clone()));
        let text = std::fs::read_to_string(&ids).unwrap();
        assert!(!text.contains("secret.test"), "{text}");
        let index = crate::sync::SyncIdIndex::load(&ids);
        assert_eq!(index.history_guids.get("https://kept.test/"), Some(&kept_guid));
        assert_eq!(index.history_changes.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn private_window_tabs_are_excluded_from_sync_snapshot() {
        let backend = StubBackend::new();
        // The normal tab first: a new tab opens in the focused window, which the private one becomes.
        backend
            .invoke(Command::TabNew {
                url: Some("https://public.example/page".to_string()),
                after: None,
                activate: true,
            })
            .unwrap();
        backend
            .invoke(Command::PageOpenLinkInPrivateWindow {
                url: "https://private-only.example/secret".to_string(),
            })
            .unwrap();

        let snap = backend.build_sync_local_snapshot(Vec::new());
        assert!(
            snap.open_tabs.iter().any(|t| t.url == "https://public.example/page"),
            "normal tab should be exported"
        );
        assert!(
            !snap
                .open_tabs
                .iter()
                .any(|t| t.url == "https://private-only.example/secret"),
            "private window tab must NEVER be exported to Sync"
        );
    }

    #[test]
    fn a_space_container_syncs_as_a_container_record_by_name() {
        let backend = StubBackend::new();
        let space_id = backend.model().spaces[0].id;
        {
            let mut state = backend.state.lock().unwrap();
            let mut appearance = state.model.space_appearance(space_id);
            appearance.profile = "Work".to_string();
            state.model.space_appearances.insert(space_id, appearance);
        }
        let snapshot = {
            let mut state = backend.state.lock().unwrap();
            build_spaces_snapshot_locked(&mut state)
        };
        let container = snapshot
            .containers
            .iter()
            .find(|c| c.name == "Work")
            .expect("a Work container record");
        assert_eq!(
            snapshot.spaces[0].container_guid.as_deref(),
            Some(container.guid.as_str())
        );

        // A remote space in that container gets it; one without any is the ordinary session.
        let delta = SyncedSpacesDelta {
            upsert_spaces: vec![
                SyncedSpace {
                    uuid: "remote-work".to_string(),
                    name: "Remote Work".to_string(),
                    icon: None,
                    theme: None,
                    container_guid: Some(container.guid.clone()),
                    children: Vec::new(),
                },
                SyncedSpace {
                    uuid: "remote-plain".to_string(),
                    name: "Remote Plain".to_string(),
                    icon: None,
                    theme: None,
                    container_guid: None,
                    children: Vec::new(),
                },
            ],
            ..Default::default()
        };
        {
            let mut state = backend.state.lock().unwrap();
            apply_spaces_delta_locked(&mut state, &delta);
        }
        let model = backend.model();
        let profile_of = |name: &str| {
            let space = model.spaces.iter().find(|s| s.name == name).expect("the synced space");
            model.space_appearance(space.id).profile
        };
        assert_eq!(profile_of("Remote Work"), "Work");
        assert_eq!(profile_of("Remote Plain"), "Default");
    }

    #[test]
    fn remote_delta_merges_stores_and_wipe_preserves_spaces() {
        let backend = StubBackend::new();
        // Synced passwords only land in an unlocked store: give it one with an in-memory keyring.
        #[derive(Default)]
        struct MemorySecrets(std::sync::Mutex<std::collections::BTreeMap<String, String>>);
        impl crate::download_prefs::SecretStore for MemorySecrets {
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
                String::new()
            }
        }
        let dir = std::env::temp_dir().join(format!("zendia-stub-sync-{}", crate::passwords::new_guid()));
        backend.attach_logins(
            Some(dir.join("logins.json")),
            std::sync::Arc::new(MemorySecrets::default()),
        );
        let initial_space_count = backend.model().spaces.len();

        let delta = SyncRemoteDelta {
            upsert_bookmarks: vec![SyncedBookmarkItem {
                guid: "bm-sync-guid".to_string(),
                parent_guid: BOOKMARK_ROOT_TOOLBAR_GUID.to_string(),
                title: "Synced Bookmark".to_string(),
                url: "https://synced.example/bm".to_string(),
                position: 0,
                date_added_ms: 1_765_000_000_000,
                change_counter: 0,
            }],
            upsert_history: vec![SyncedHistoryPlace {
                guid: "his-sync-gid".to_string(),
                url: "https://synced.example/hist".to_string(),
                title: "Synced History".to_string(),
                visits: vec![SyncedVisit {
                    date_us: 1_765_000_000_000_000,
                    visit_type: 1,
                }],
                change_counter: 0,
            }],
            upsert_logins: vec![SyncedLogin {
                guid: "log-sync-gid".to_string(),
                origin: "https://synced.example".to_string(),
                form_action_origin: None,
                http_realm: None,
                username_field: "user".to_string(),
                password_field: "pass".to_string(),
                username: "ada".to_string(),
                password: "pw".to_string(),
                time_created_ms: 1000,
                time_last_used_ms: 1000,
                time_password_changed_ms: 1000,
                times_used: 1,
                change_counter: 0,
            }],
            upsert_form_history: vec![SyncedFormHistory {
                guid: "frm-sync-gid".to_string(),
                field: "search".to_string(),
                value: "zendia".to_string(),
                times_used: 1,
                first_used_ms: 1000,
                last_used_ms: 1000,
                change_counter: 0,
            }],
            spaces_apply: Some(SyncedSpacesDelta {
                upsert_spaces: vec![SyncedSpace {
                    uuid: "zen-space-uuid-remote".to_string(),
                    name: "Synced Research".to_string(),
                    icon: Some("code".to_string()),
                    theme: None,
                    container_guid: None,
                    children: Vec::new(),
                }],
                ..SyncedSpacesDelta::default()
            }),
            ..SyncRemoteDelta::default()
        };

        backend.apply_sync_remote_delta(delta);
        let m = backend.model();
        assert!(m.bookmarks.iter().any(|b| b.url == "https://synced.example/bm"));
        assert!(m.history.iter().any(|h| h.url == "https://synced.example/hist"));
        assert!(m.logins.iter().any(|l| l.guid == "log-sync-gid"));
        assert!(m.spaces.iter().any(|s| s.name == "Synced Research"));
        assert_eq!(m.spaces.len(), initial_space_count + 1);

        backend.wipe_local_synced_data();
        let after = backend.model();
        assert!(after.bookmarks.is_empty());
        assert!(after.history.is_empty());
        assert!(after.logins.is_empty());
        assert!(
            after.spaces.iter().any(|s| s.name == "Synced Research"),
            "Zen Spaces must be preserved across wipe_local_synced_data"
        );
    }

    #[test]
    fn address_bar_returns_synced_tab_results() {
        let backend = StubBackend::new();
        let mut sync = backend.model().sync;
        sync.status = SyncAccountStatus::SignedIn;
        sync.sync_enabled = true;
        sync.synced_tabs = vec![SyncedDeviceTabs {
            device_id: "dev-phone".to_string(),
            device_name: "Pixel Phone".to_string(),
            device_type: SyncDeviceType::Mobile,
            last_modified_secs: 1_765_000_000,
            close_tab_capable: true,
            tabs: vec![SyncedRemoteTab {
                title: "Quantum Sync Documentation".to_string(),
                url: "https://quantum.example/sync-guide".to_string(),
                icon: None,
                last_used_secs: 1_765_000_000,
                inactive: false,
            }],
        }];
        backend.feed_sync_state(sync);

        let model = backend.model();
        let results = crate::address_bar::query_address_bar(&model, "quantum", None, 12);
        assert!(
            results.iter().any(|r| matches!(
                r.kind,
                AddressBarResultKind::SyncedTab {
                    ref device_name,
                    ..
                } if device_name == "Pixel Phone"
            )),
            "address bar should include SyncedTab results from remote devices"
        );
    }

    #[test]
    fn sync_snapshot_includes_amo_addons_and_excludes_chrome_extensions() {
        let backend = StubBackend::new();
        let mut exts = crate::modules::sample_extensions();
        let mut amo = exts.remove(0);
        amo.id = crate::modules::ExtensionId("uBlock0@raymondhill.net".to_string());
        amo.name = "uBlock Origin".to_string();
        amo.store = Some("firefox".to_string());
        amo.is_system = false;

        let mut cws = amo.clone();
        cws.id = crate::modules::ExtensionId("cjpalhdlnbpafiamejdnhcphjbkeiagm".to_string());
        cws.name = "Chrome Extension".to_string();
        cws.store = Some("chrome".to_string());

        backend.feed_extensions_snapshot(vec![amo.clone(), cws.clone()], Vec::new());

        assert!(crate::sync::is_amo_syncable_extension(&amo));
        assert!(!crate::sync::is_chrome_web_store_extension(&amo));
        assert!(crate::sync::is_chrome_web_store_extension(&cws));
        assert!(!crate::sync::is_amo_syncable_extension(&cws));

        let snap = backend.build_sync_local_snapshot(Vec::new());
        assert_eq!(snap.extensions.len(), 1);
        assert_eq!(snap.extensions[0].id, "uBlock0@raymondhill.net");
        assert_eq!(snap.extensions[0].source, SyncExtensionSource::Amo);
    }
}
