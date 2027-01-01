/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Firefox account and Sync core domain: command parsing and descriptors, persistent local Sync GUID / change-counter
//! / tombstone tracking, Places root GUID mapping, and Firefox/Zen ↔ Zendia settings pref mapping.

use crate::commands::{ArgumentSchema, ArgumentType, Command, CommandDescriptor, CommandError};
use crate::model::{
    BOOKMARKS_MENU, BOOKMARKS_TOOLBAR, BookmarkId, BrowserModel, FolderId, OTHER_BOOKMARKS, SpaceId, SplitGroupId,
    TabId,
};
use crate::settings::GlanceTrigger;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub use zendia_sync_protocol::{
    BOOKMARK_ROOT_MENU_GUID, BOOKMARK_ROOT_MOBILE_GUID, BOOKMARK_ROOT_TOOLBAR_GUID, BOOKMARK_ROOT_UNFILED_GUID,
    CMD_CLOSE_URI, CMD_OPEN_URI, FX_DESKTOP_CLIENT_ID, FXA_WEBCHANNEL_ID, PendingRemoteSpaceDelete, ReceivedTab,
    SyncAccountStatus, SyncDevice, SyncDeviceType, SyncEndpoints, SyncEnginesConfig, SyncExtensionSource,
    SyncLocalSnapshot, SyncMergeWarning, SyncRemoteDelta, SyncState, SyncedAddress, SyncedBookmarkFolder,
    SyncedBookmarkItem, SyncedContainer, SyncedCreditCard, SyncedDeviceTabs, SyncedExtension, SyncedFormHistory,
    SyncedHistoryPlace, SyncedLogin, SyncedOpenTab, SyncedRemoteTab, SyncedSpace, SyncedSpaceFolder, SyncedSpaceSplit,
    SyncedSpaceTab, SyncedSpacesDelta, SyncedSpacesLayout, SyncedSpacesSnapshot, SyncedVisit, SyncedWebExtStorage,
    default_device_name, sanitize_device_name,
};

/// Local folder ID reserved for Firefox's Mobile Bookmarks Places root (`mobile______`).
pub const MOBILE_BOOKMARKS: u64 = 4;

/// File inside `<profile>/` holding persistent Sync GUIDs, change counters, and tombstones for local stores.
pub const SYNC_IDS_FILE: &str = "sync-ids.json";

/// Generates a 12-character URL-safe Sync 1.5 GUID.
pub fn new_sync_guid() -> String {
    let mut bytes = [0u8; 9];
    let _ = SystemRandom::new().fill(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Generates a UUIDv4 string without braces (matching Zen's `space.uuid` / `zenSyncId` format).
pub fn new_uuid_no_braces() -> String {
    let mut b = [0u8; 16];
    let _ = SystemRandom::new().fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

/// Maps Zendia's fixed root bookmark folder IDs to Firefox Places Sync root GUIDs.
pub fn bookmark_root_guid(folder_id: u64) -> Option<&'static str> {
    match folder_id {
        BOOKMARKS_TOOLBAR => Some(BOOKMARK_ROOT_TOOLBAR_GUID),
        BOOKMARKS_MENU => Some(BOOKMARK_ROOT_MENU_GUID),
        OTHER_BOOKMARKS => Some(BOOKMARK_ROOT_UNFILED_GUID),
        MOBILE_BOOKMARKS => Some(BOOKMARK_ROOT_MOBILE_GUID),
        _ => None,
    }
}

/// Inverse mapping from Places Sync root GUIDs to Zendia's root bookmark folder IDs.
pub fn bookmark_root_id_from_guid(guid: &str) -> Option<u64> {
    match guid {
        BOOKMARK_ROOT_TOOLBAR_GUID => Some(BOOKMARKS_TOOLBAR),
        BOOKMARK_ROOT_MENU_GUID => Some(BOOKMARKS_MENU),
        BOOKMARK_ROOT_UNFILED_GUID => Some(OTHER_BOOKMARKS),
        BOOKMARK_ROOT_MOBILE_GUID => Some(MOBILE_BOOKMARKS),
        _ => None,
    }
}

/// Persistent local Sync GUIDs, change counters, and tombstones for every Zendia local store (`sync-ids.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncIdIndex {
    #[serde(default)]
    pub bookmark_guids: BTreeMap<u64, String>,
    #[serde(default)]
    pub bookmark_folder_guids: BTreeMap<u64, String>,
    #[serde(default)]
    pub bookmark_changes: BTreeMap<String, u32>,
    #[serde(default)]
    pub deleted_bookmark_guids: BTreeSet<String>,

    /// History URL -> Sync GUID.
    #[serde(default)]
    pub history_guids: BTreeMap<String, String>,
    #[serde(default)]
    pub history_changes: BTreeMap<String, u32>,
    #[serde(default)]
    pub deleted_history_guids: BTreeSet<String>,

    #[serde(default)]
    pub login_changes: BTreeMap<String, u32>,
    #[serde(default)]
    pub deleted_login_guids: BTreeSet<String>,

    #[serde(default)]
    pub address_changes: BTreeMap<String, u32>,
    #[serde(default)]
    pub deleted_address_guids: BTreeSet<String>,

    #[serde(default)]
    pub card_changes: BTreeMap<String, u32>,
    #[serde(default)]
    pub deleted_card_guids: BTreeSet<String>,

    /// Form history `(field\0value)` -> Sync GUID.
    #[serde(default)]
    pub form_guids: BTreeMap<String, String>,
    #[serde(default)]
    pub form_changes: BTreeMap<String, u32>,
    #[serde(default)]
    pub deleted_form_guids: BTreeSet<String>,

    /// Removed Firefox AMO add-on IDs awaiting tombstone upload.
    #[serde(default)]
    pub deleted_extension_ids: BTreeSet<String>,

    /// Zen Spaces Sync stable IDs mapped from local numeric IDs.
    #[serde(default)]
    pub space_uuids: BTreeMap<u64, String>,
    #[serde(default)]
    pub folder_sync_ids: BTreeMap<u64, String>,
    #[serde(default)]
    pub split_sync_ids: BTreeMap<u64, String>,
    #[serde(default)]
    pub tab_sync_ids: BTreeMap<u64, String>,
    #[serde(default)]
    pub spaces_collection_stamp: u64,
    #[serde(default)]
    pub containers: Vec<SyncedContainer>,
}

fn retain_guids(
    guids: &mut BTreeMap<String, String>,
    changes: &mut BTreeMap<String, u32>,
    keep: impl Fn(&str) -> bool,
) -> bool {
    let before = guids.len();
    guids.retain(|key, guid| {
        let kept = keep(key);
        if !kept {
            changes.remove(guid);
        }
        kept
    });
    guids.len() != before
}

impl SyncIdIndex {
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        crate::passwords::write_private(path, &bytes)
    }

    pub fn bookmark_guid_for(&mut self, id: BookmarkId) -> String {
        self.bookmark_guids.entry(id.0).or_insert_with(new_sync_guid).clone()
    }

    pub fn bookmark_folder_guid_for(&mut self, id: u64) -> String {
        if let Some(root) = bookmark_root_guid(id) {
            return root.to_string();
        }
        self.bookmark_folder_guids
            .entry(id)
            .or_insert_with(new_sync_guid)
            .clone()
    }

    pub fn history_guid_for(&mut self, url: &str) -> String {
        self.history_guids
            .entry(url.to_string())
            .or_insert_with(new_sync_guid)
            .clone()
    }

    pub fn form_guid_for(&mut self, field: &str, value: &str) -> String {
        let key = format!("{field}\0{value}");
        self.form_guids.entry(key).or_insert_with(new_sync_guid).clone()
    }

    pub fn space_uuid_for(&mut self, id: SpaceId) -> String {
        self.space_uuids.entry(id.0).or_insert_with(new_uuid_no_braces).clone()
    }

    pub fn folder_sync_id_for(&mut self, id: FolderId) -> String {
        self.folder_sync_ids
            .entry(id.0)
            .or_insert_with(new_uuid_no_braces)
            .clone()
    }

    pub fn split_sync_id_for(&mut self, id: SplitGroupId) -> String {
        self.split_sync_ids
            .entry(id.0)
            .or_insert_with(new_uuid_no_braces)
            .clone()
    }

    pub fn tab_sync_id_for(&mut self, id: TabId) -> String {
        self.tab_sync_ids
            .entry(id.0)
            .or_insert_with(|| format!("{}-{}", crate::passwords::now_millis(), new_uuid_no_braces()))
            .clone()
    }

    pub fn mark_bookmark_changed(&mut self, id: BookmarkId) {
        let guid = self.bookmark_guid_for(id);
        self.deleted_bookmark_guids.remove(&guid);
        *self.bookmark_changes.entry(guid).or_insert(0) += 1;
    }

    pub fn mark_bookmark_deleted(&mut self, id: BookmarkId) {
        if let Some(guid) = self.bookmark_guids.remove(&id.0) {
            self.bookmark_changes.remove(&guid);
            self.deleted_bookmark_guids.insert(guid);
        }
    }

    pub fn mark_bookmark_folder_changed(&mut self, id: u64) {
        let guid = self.bookmark_folder_guid_for(id);
        self.deleted_bookmark_guids.remove(&guid);
        *self.bookmark_changes.entry(guid).or_insert(0) += 1;
    }

    pub fn mark_bookmark_folder_deleted(&mut self, id: u64) {
        if bookmark_root_guid(id).is_some() {
            return;
        }
        if let Some(guid) = self.bookmark_folder_guids.remove(&id) {
            self.bookmark_changes.remove(&guid);
            self.deleted_bookmark_guids.insert(guid);
        }
    }

    pub fn mark_history_changed(&mut self, url: &str) {
        let guid = self.history_guid_for(url);
        self.deleted_history_guids.remove(&guid);
        *self.history_changes.entry(guid).or_insert(0) += 1;
    }

    pub fn mark_history_deleted(&mut self, url: &str) {
        if let Some(guid) = self.history_guids.remove(url) {
            self.history_changes.remove(&guid);
            self.deleted_history_guids.insert(guid);
        }
    }

    /// Drops the addresses `keep` does not pick, without telling other devices. Returns whether any were dropped.
    pub fn retain_history(&mut self, keep: impl Fn(&str) -> bool) -> bool {
        retain_guids(&mut self.history_guids, &mut self.history_changes, keep)
    }

    /// The same for form history, whose keys are `field\0value`.
    pub fn retain_forms(&mut self, keep: impl Fn(&str) -> bool) -> bool {
        retain_guids(&mut self.form_guids, &mut self.form_changes, keep)
    }

    pub fn mark_login_changed(&mut self, guid: &str) {
        self.deleted_login_guids.remove(guid);
        *self.login_changes.entry(guid.to_string()).or_insert(0) += 1;
    }

    pub fn mark_login_deleted(&mut self, guid: &str) {
        self.login_changes.remove(guid);
        self.deleted_login_guids.insert(guid.to_string());
    }

    pub fn mark_address_changed(&mut self, guid: &str) {
        self.deleted_address_guids.remove(guid);
        *self.address_changes.entry(guid.to_string()).or_insert(0) += 1;
    }

    pub fn mark_address_deleted(&mut self, guid: &str) {
        self.address_changes.remove(guid);
        self.deleted_address_guids.insert(guid.to_string());
    }

    pub fn mark_card_changed(&mut self, guid: &str) {
        self.deleted_card_guids.remove(guid);
        *self.card_changes.entry(guid.to_string()).or_insert(0) += 1;
    }

    pub fn mark_card_deleted(&mut self, guid: &str) {
        self.card_changes.remove(guid);
        self.deleted_card_guids.insert(guid.to_string());
    }

    pub fn mark_form_changed(&mut self, field: &str, value: &str) {
        let guid = self.form_guid_for(field, value);
        self.deleted_form_guids.remove(&guid);
        *self.form_changes.entry(guid).or_insert(0) += 1;
    }

    pub fn mark_form_deleted(&mut self, field: &str, value: &str) {
        let key = format!("{field}\0{value}");
        if let Some(guid) = self.form_guids.remove(&key) {
            self.form_changes.remove(&guid);
            self.deleted_form_guids.insert(guid);
        }
    }

    pub fn mark_extension_deleted(&mut self, id: &str) {
        self.deleted_extension_ids.insert(id.to_string());
    }

    pub fn unmark_extension_deleted(&mut self, id: &str) {
        self.deleted_extension_ids.remove(id);
    }

    pub fn clear_uploaded(&mut self, delta: &SyncRemoteDelta) {
        for g in &delta.uploaded_bookmark_guids {
            self.bookmark_changes.remove(g);
            self.deleted_bookmark_guids.remove(g);
        }
        for g in &delta.uploaded_history_guids {
            self.history_changes.remove(g);
            self.deleted_history_guids.remove(g);
        }
        for g in &delta.uploaded_login_guids {
            self.login_changes.remove(g);
            self.deleted_login_guids.remove(g);
        }
        for g in &delta.uploaded_address_guids {
            self.address_changes.remove(g);
            self.deleted_address_guids.remove(g);
        }
        for g in &delta.uploaded_card_guids {
            self.card_changes.remove(g);
            self.deleted_card_guids.remove(g);
        }
        for g in &delta.uploaded_form_guids {
            self.form_changes.remove(g);
            self.deleted_form_guids.remove(g);
        }
    }
}

/// Returns whether an installed extension comes from the Chrome Web Store (which does not sync via Mozilla Sync).
pub fn is_chrome_web_store_extension(ext: &crate::modules::ExtensionInfo) -> bool {
    if ext.is_system {
        return false;
    }
    match ext.store.as_deref() {
        Some("chrome") => true,
        Some("firefox") => false,
        _ => ext.id.0.len() == 32 && ext.id.0.bytes().all(|b| (b'a'..=b'p').contains(&b)),
    }
}

/// Returns whether an installed extension comes from addons.mozilla.org (syncable via Firefox Sync `addons`).
pub fn is_amo_syncable_extension(ext: &crate::modules::ExtensionInfo) -> bool {
    if ext.is_system {
        return false;
    }
    match ext.store.as_deref() {
        Some("firefox") => true,
        Some("chrome") => false,
        _ => ext.id.0.contains('@') || (ext.id.0.starts_with('{') && ext.id.0.ends_with('}')),
    }
}

/// Profile path for `sync-ids.json`.
pub fn sync_ids_profile_path() -> Option<PathBuf> {
    crate::profiles::active_profile_file(SYNC_IDS_FILE)
}

/// Profile directory for `zendia-sync-server`'s own sandboxed state files (`<profile>/sync`).
pub fn sync_state_dir() -> Option<PathBuf> {
    crate::profiles::active_profile_file("sync")
}

// =====================================================================================================================
// Firefox/Zen ↔ Zendia Settings Sync Mapping (Item 7)

/// Exports Zendia's `BrowserModel` settings into `(firefox_prefs, zendia_prefs)`.
/// Firefox/Zen pref names match `prefs/zen/sync.yaml`, `prefs/zen/share.yaml`, and Firefox 160 `greprefs.js`.
/// Zendia-only settings are placed exclusively in `zendia_prefs` so other Firefox/Zen installs are never polluted.
pub fn export_synced_prefs(model: &BrowserModel) -> (BTreeMap<String, Value>, BTreeMap<String, Value>) {
    let s = &model.settings;
    let mut ff = BTreeMap::new();
    // Zen synced prefs (`prefs/zen/sync.yaml` & `share.yaml`)
    ff.insert(
        "zen.spaces-sync.normal-tabs".to_string(),
        Value::Bool(model.sync.engines.spaces_normal_tabs),
    );
    ff.insert(
        "zen.tabs.show-newtab-vertical".to_string(),
        Value::Bool(s.show_new_tab_on_tab_list),
    );
    ff.insert(
        "zen.tabs.close-on-back-with-no-history".to_string(),
        Value::Bool(s.close_on_back_with_no_history),
    );
    ff.insert(
        "zen.tabs.ctrl-tab.ignore-pending-tabs".to_string(),
        Value::Bool(s.ctrl_tab_ignore_pending_tabs),
    );
    ff.insert(
        "zen.workspaces.separate-essentials".to_string(),
        Value::Bool(s.separate_essentials_per_container),
    );
    ff.insert(
        "zen.view.show-newtab-button-top".to_string(),
        Value::Bool(s.new_tab_button_top),
    );
    ff.insert(
        "zen.view.drag-window-from-content".to_string(),
        Value::Bool(s.window_drag_from_content),
    );
    ff.insert(
        "zen.share.display-name".to_string(),
        Value::String(model.share.display_name.clone()),
    );
    // Standard Firefox synced prefs
    ff.insert(
        "browser.startup.page".to_string(),
        Value::from(if s.continue_where_left_off { 3 } else { 1 }),
    );
    ff.insert(
        "browser.fullscreen.autohide".to_string(),
        Value::Bool(s.fullscreen_autohide),
    );
    ff.insert(
        "layout.spellcheckDefault".to_string(),
        Value::from(s.spellcheck_default),
    );
    ff.insert("signon.rememberSignons".to_string(), Value::Bool(s.passwords_remember));
    ff.insert("signon.autofillForms".to_string(), Value::Bool(s.passwords_autofill));
    ff.insert(
        "signon.generation.enabled".to_string(),
        Value::Bool(s.passwords_generate),
    );
    ff.insert(
        "extensions.formautofill.addresses.enabled".to_string(),
        Value::Bool(s.autofill_addresses),
    );
    ff.insert(
        "extensions.formautofill.creditCards.enabled".to_string(),
        Value::Bool(s.autofill_cards),
    );
    ff.insert("browser.formfill.enable".to_string(), Value::Bool(s.form_history));
    ff.insert(
        "browser.search.suggest.enabled".to_string(),
        Value::Bool(s.search_suggestions_enabled),
    );
    ff.insert(
        "browser.search.suggest.enabled.private".to_string(),
        Value::Bool(s.search_suggestions_in_private),
    );

    // Zendia-only settings (`zendia-prefs` collection)
    let mut zd = BTreeMap::new();
    zd.insert("zendia.vim.enabled".to_string(), Value::Bool(model.vim_mode_enabled));
    zd.insert("zendia.vim.leader".to_string(), Value::String(s.vim_leader.clone()));
    zd.insert("zendia.vim.timeoutlen".to_string(), Value::from(s.vim_timeoutlen));
    zd.insert("zendia.glance.enabled".to_string(), Value::Bool(s.glance_enabled));
    zd.insert(
        "zendia.glance.trigger".to_string(),
        Value::String(s.glance_trigger.as_str().to_string()),
    );
    zd.insert(
        "zendia.touchpad.swipe_navigation".to_string(),
        Value::Bool(s.touchpad_swipe_navigation),
    );
    zd.insert(
        "zendia.touchpad.pinch_zoom".to_string(),
        Value::Bool(s.touchpad_pinch_zoom),
    );
    zd.insert(
        "zendia.webchat.new_chat_per_page".to_string(),
        Value::Bool(s.webchat_new_chat_per_page),
    );
    zd.insert("zendia.webchat.ask_menu".to_string(), Value::Bool(s.webchat_ask_menu));
    zd.insert(
        "zendia.agent.loop_enabled".to_string(),
        Value::Bool(s.agent_loop_enabled),
    );
    zd.insert("zendia.captcha.agent".to_string(), Value::Bool(s.agent_captcha_enabled));
    zd.insert(
        "zendia.captcha.agent.labels".to_string(),
        Value::Bool(s.agent_captcha_labels),
    );
    zd.insert(
        "zendia.captcha.agent.driver".to_string(),
        Value::String(s.agent_captcha_agent.clone()),
    );
    zd.insert(
        "zendia.captcha.agent.model".to_string(),
        Value::String(s.agent_captcha_model.clone()),
    );

    (ff, zd)
}

/// Applies incoming Firefox/Zen and Zendia synced prefs onto `model`. Returns `true` if `BrowserSettings` changed.
pub fn apply_synced_prefs(
    model: &mut BrowserModel,
    firefox_prefs: &BTreeMap<String, Value>,
    zendia_prefs: &BTreeMap<String, Value>,
) -> bool {
    let before = model.settings.clone();
    let s = &mut model.settings;
    for (k, v) in firefox_prefs {
        match k.as_str() {
            "zen.spaces-sync.normal-tabs" => {
                if let Some(b) = v.as_bool() {
                    model.sync.engines.spaces_normal_tabs = b;
                }
            }
            "zen.tabs.show-newtab-vertical" => {
                if let Some(b) = v.as_bool() {
                    s.show_new_tab_on_tab_list = b;
                }
            }
            "zen.tabs.close-on-back-with-no-history" => {
                if let Some(b) = v.as_bool() {
                    s.close_on_back_with_no_history = b;
                }
            }
            "zen.tabs.ctrl-tab.ignore-pending-tabs" => {
                if let Some(b) = v.as_bool() {
                    s.ctrl_tab_ignore_pending_tabs = b;
                }
            }
            "zen.workspaces.separate-essentials" => {
                if let Some(b) = v.as_bool() {
                    s.separate_essentials_per_container = b;
                }
            }
            "zen.view.show-newtab-button-top" => {
                if let Some(b) = v.as_bool() {
                    s.new_tab_button_top = b;
                }
            }
            "zen.view.drag-window-from-content" => {
                if let Some(b) = v.as_bool() {
                    s.window_drag_from_content = b;
                }
            }
            "zen.share.display-name" => {
                if let Some(name) = v.as_str() {
                    model.share.display_name = name.to_string();
                }
            }
            "browser.startup.page" => {
                if let Some(n) = v.as_i64() {
                    s.continue_where_left_off = n == 3;
                }
            }
            "browser.fullscreen.autohide" => {
                if let Some(b) = v.as_bool() {
                    s.fullscreen_autohide = b;
                }
            }
            "layout.spellcheckDefault" => {
                if let Some(n) = v.as_i64() {
                    s.spellcheck_default = n.clamp(0, 2) as i32;
                }
            }
            "signon.rememberSignons" => {
                if let Some(b) = v.as_bool() {
                    s.passwords_remember = b;
                }
            }
            "signon.autofillForms" => {
                if let Some(b) = v.as_bool() {
                    s.passwords_autofill = b;
                }
            }
            "signon.generation.enabled" => {
                if let Some(b) = v.as_bool() {
                    s.passwords_generate = b;
                }
            }
            "extensions.formautofill.addresses.enabled" => {
                if let Some(b) = v.as_bool() {
                    s.autofill_addresses = b;
                }
            }
            "extensions.formautofill.creditCards.enabled" => {
                if let Some(b) = v.as_bool() {
                    s.autofill_cards = b;
                }
            }
            "browser.formfill.enable" => {
                if let Some(b) = v.as_bool() {
                    s.form_history = b;
                }
            }
            "browser.search.suggest.enabled" => {
                if let Some(b) = v.as_bool() {
                    s.search_suggestions_enabled = b;
                }
            }
            "browser.search.suggest.enabled.private" => {
                if let Some(b) = v.as_bool() {
                    s.search_suggestions_in_private = b;
                }
            }
            _ => {}
        }
    }
    for (k, v) in zendia_prefs {
        match k.as_str() {
            "zendia.vim.leader" => {
                if let Some(str_val) = v.as_str()
                    && !str_val.is_empty()
                {
                    s.vim_leader = str_val.to_string();
                }
            }
            "zendia.vim.timeoutlen" => {
                if let Some(n) = v.as_u64() {
                    s.vim_timeoutlen = n.clamp(100, 5000);
                }
            }
            "zendia.glance.enabled" => {
                if let Some(b) = v.as_bool() {
                    s.glance_enabled = b;
                }
            }
            "zendia.glance.trigger" => {
                if let Some(str_val) = v.as_str()
                    && let Some(t) = GlanceTrigger::parse(str_val)
                {
                    s.glance_trigger = t;
                }
            }
            "zendia.touchpad.swipe_navigation" => {
                if let Some(b) = v.as_bool() {
                    s.touchpad_swipe_navigation = b;
                }
            }
            "zendia.touchpad.pinch_zoom" => {
                if let Some(b) = v.as_bool() {
                    s.touchpad_pinch_zoom = b;
                }
            }
            "zendia.webchat.new_chat_per_page" => {
                if let Some(b) = v.as_bool() {
                    s.webchat_new_chat_per_page = b;
                }
            }
            "zendia.webchat.ask_menu" => {
                if let Some(b) = v.as_bool() {
                    s.webchat_ask_menu = b;
                }
            }
            "zendia.agent.loop_enabled" => {
                if let Some(b) = v.as_bool() {
                    s.agent_loop_enabled = b;
                }
            }
            "zendia.captcha.agent" => {
                if let Some(b) = v.as_bool() {
                    s.agent_captcha_enabled = b;
                }
            }
            "zendia.captcha.agent.labels" => {
                if let Some(b) = v.as_bool() {
                    s.agent_captcha_labels = b;
                }
            }
            "zendia.captcha.agent.driver" => {
                if let Some(text) = v.as_str() {
                    s.agent_captcha_agent = text.trim().to_ascii_lowercase();
                }
            }
            "zendia.captcha.agent.model" => {
                if let Some(text) = v.as_str() {
                    s.agent_captcha_model = text.trim().to_string();
                }
            }
            _ => {}
        }
    }
    model.settings != before
}

// =====================================================================================================================
// Command parsing & descriptors (`Command::from_name_and_args` + `builtin_command_descriptors`)

pub fn parse_command(name: &str, args: &[(String, String)]) -> Result<Option<Command>, CommandError> {
    let find = |k: &str| args.iter().find(|(ak, _)| ak == k).map(|(_, v)| v.as_str());
    let opt_str = |k: &str| find(k).map(str::to_string);
    let opt_bool = |k: &str| -> Result<Option<bool>, CommandError> {
        match find(k) {
            None => Ok(None),
            Some("true" | "1" | "yes") => Ok(Some(true)),
            Some("false" | "0" | "no") => Ok(Some(false)),
            Some(other) => Err(CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("argument `{k}` expected bool, got `{other}`"),
            }),
        }
    };
    let opt_u64 = |k: &str| -> Result<Option<u64>, CommandError> {
        match find(k) {
            None => Ok(None),
            Some(raw) => raw.parse::<u64>().map(Some).map_err(|_| CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("argument `{k}` expected integer, got `{raw}`"),
            }),
        }
    };

    match name {
        "account.sign_in" => Ok(Some(Command::AccountSignIn {
            entrypoint: opt_str("entrypoint"),
        })),
        "account.sign_out" => Ok(Some(Command::AccountSignOut {
            delete_local_data: opt_bool("delete_local_data")?.unwrap_or(false),
        })),
        "account.reconnect" => Ok(Some(Command::AccountReconnect)),
        "account.manage" => Ok(Some(Command::AccountManage)),
        "account.open_menu" => Ok(Some(Command::AccountOpenMenu)),
        "account.confirm_link" => match (opt_u64("request_id")?, opt_bool("allow")?) {
            (Some(request_id), Some(allow)) => Ok(Some(Command::AccountConfirmLink { request_id, allow })),
            _ => Err(CommandError::InvalidArgument {
                command: name.to_string(),
                message: "expected `request_id` (integer) and `allow` (bool)".to_string(),
            }),
        },
        "sync.now" => Ok(Some(Command::SyncNow)),
        "sync.disconnect" => Ok(Some(Command::SyncDisconnect)),
        "sync.turn_on" => Ok(Some(Command::SyncTurnOn)),
        "sync.prompt_sign_out" => Ok(Some(Command::SyncPromptSignOut)),
        "sync.prompt_disconnect" => Ok(Some(Command::SyncPromptDisconnect)),
        "sync.set_engines" => Ok(Some(Command::SyncSetEngines {
            bookmarks: opt_bool("bookmarks")?,
            history: opt_bool("history")?,
            passwords: opt_bool("passwords")?,
            addons: opt_bool("addons")?,
            prefs: opt_bool("prefs")?,
            tabs: opt_bool("tabs")?,
            spaces: opt_bool("spaces")?,
            spaces_normal_tabs: opt_bool("spaces_normal_tabs")?,
            addresses: opt_bool("addresses")?,
            creditcards: opt_bool("creditcards")?,
        })),
        "sync.set_device_name" => match opt_str("name") {
            Some(n) if !n.trim().is_empty() => Ok(Some(Command::SyncSetDeviceName { name: n })),
            _ => Err(CommandError::InvalidArgument {
                command: name.to_string(),
                message: "expected non-empty `name` string".to_string(),
            }),
        },
        "sync.manage_devices" => Ok(Some(Command::SyncManageDevices)),
        "sync.refresh_devices" => Ok(Some(Command::SyncRefreshDevices)),
        "sync.confirm_remote_space_delete" => match (opt_str("space_uuid"), opt_bool("delete")?) {
            (Some(space_uuid), Some(delete)) => Ok(Some(Command::SyncConfirmRemoteSpaceDelete { space_uuid, delete })),
            _ => Err(CommandError::InvalidArgument {
                command: name.to_string(),
                message: "expected `space_uuid` (string) and `delete` (bool)".to_string(),
            }),
        },
        "sync.restart_service" => Ok(Some(Command::SyncRestartService)),
        "tab.send_to_device" => Ok(Some(Command::TabSendToDevice {
            tab_id: opt_u64("tab_id")?.map(TabId),
            url: opt_str("url"),
            title: opt_str("title"),
            device_id: opt_str("device_id")
                .or_else(|| opt_str("target_device_id"))
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all")),
        })),
        "tab.close_on_device" => match (opt_str("device_id"), opt_str("url")) {
            (Some(device_id), Some(url)) => Ok(Some(Command::TabCloseOnDevice { device_id, url })),
            _ => Err(CommandError::InvalidArgument {
                command: name.to_string(),
                message: "expected `device_id` and `url` strings".to_string(),
            }),
        },
        "synced_tabs.open" => Ok(Some(Command::SyncedTabsOpen)),
        _ => Ok(None),
    }
}

pub fn command_descriptors() -> Vec<CommandDescriptor> {
    vec![
        CommandDescriptor {
            name: "account.sign_in".to_string(),
            title: "Sign in to Firefox Account".to_string(),
            description: "Sign in with your Firefox (Mozilla) account to sync bookmarks, history, passwords, tabs, extensions, settings, and spaces".to_string(),
            arguments: vec![ArgumentSchema::new(
                "entrypoint",
                ArgumentType::String,
                false,
                "UI surface that initiated sign-in",
            )],
        },
        CommandDescriptor {
            name: "account.sign_out".to_string(),
            title: "Sign Out of Firefox Account".to_string(),
            description: "Sign out of the connected Firefox account and optionally delete synced data from this device".to_string(),
            arguments: vec![ArgumentSchema::new(
                "delete_local_data",
                ArgumentType::Bool,
                false,
                "Delete synced passwords, history, bookmarks, and autofill data from this device",
            )],
        },
        CommandDescriptor {
            name: "account.reconnect".to_string(),
            title: "Reconnect Firefox Account".to_string(),
            description: "Sign in again to resume syncing after session expiry".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "account.manage".to_string(),
            title: "Manage Firefox Account".to_string(),
            description: "Open Mozilla account settings in a tab".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "account.open_menu".to_string(),
            title: "Account".to_string(),
            description: "Open the Firefox account and sync popover".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "account.confirm_link".to_string(),
            title: "Confirm Account Link".to_string(),
            description: "Answer the merge warning when signing into a different Firefox account".to_string(),
            arguments: vec![
                ArgumentSchema::new("request_id", ArgumentType::Integer, true, "Pending merge warning request ID"),
                ArgumentSchema::new("allow", ArgumentType::Bool, true, "Whether to continue linking and merging"),
            ],
        },
        CommandDescriptor {
            name: "sync.now".to_string(),
            title: "Sync Now".to_string(),
            description: "Synchronize enabled collections and poll device commands immediately".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "sync.disconnect".to_string(),
            title: "Disconnect Sync".to_string(),
            description: "Stop syncing this device while keeping the Firefox account signed in".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "sync.turn_on".to_string(),
            title: "Turn on Syncing".to_string(),
            description: "Enable syncing for the signed-in Firefox account".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "sync.prompt_sign_out".to_string(),
            title: "Sign Out…".to_string(),
            description: "Open the sign-out confirmation dialog".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "sync.prompt_disconnect".to_string(),
            title: "Disconnect Sync…".to_string(),
            description: "Open the disconnect confirmation dialog".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "sync.set_engines".to_string(),
            title: "Choose What to Sync".to_string(),
            description: "Enable or disable individual Sync engines".to_string(),
            arguments: vec![
                ArgumentSchema::new("bookmarks", ArgumentType::Bool, false, "Sync bookmarks"),
                ArgumentSchema::new("history", ArgumentType::Bool, false, "Sync history and form history"),
                ArgumentSchema::new("passwords", ArgumentType::Bool, false, "Sync passwords"),
                ArgumentSchema::new("addons", ArgumentType::Bool, false, "Sync extensions and storage.sync"),
                ArgumentSchema::new("prefs", ArgumentType::Bool, false, "Sync settings"),
                ArgumentSchema::new("tabs", ArgumentType::Bool, false, "Sync open tabs"),
                ArgumentSchema::new("spaces", ArgumentType::Bool, false, "Sync workspaces, pinned tabs, and folders"),
                ArgumentSchema::new("spaces_normal_tabs", ArgumentType::Bool, false, "Include unpinned tabs in Spaces sync"),
                ArgumentSchema::new("addresses", ArgumentType::Bool, false, "Sync saved addresses"),
                ArgumentSchema::new("creditcards", ArgumentType::Bool, false, "Sync saved payment methods"),
            ],
        },
        CommandDescriptor {
            name: "sync.set_device_name".to_string(),
            title: "Change Device Name".to_string(),
            description: "Rename this computer on your Firefox account".to_string(),
            arguments: vec![ArgumentSchema::new("name", ArgumentType::String, true, "New device name")],
        },
        CommandDescriptor {
            name: "sync.manage_devices".to_string(),
            title: "Manage Devices…".to_string(),
            description: "Open connected devices management on your Mozilla account".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "sync.refresh_devices".to_string(),
            title: "Refresh Connected Devices".to_string(),
            description: "Refresh the list of devices signed in to your Firefox account".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "sync.confirm_remote_space_delete".to_string(),
            title: "Confirm Synced Space Deletion".to_string(),
            description: "Confirm or decline deleting a space that was deleted on another device".to_string(),
            arguments: vec![
                ArgumentSchema::new("space_uuid", ArgumentType::String, true, "Workspace UUID"),
                ArgumentSchema::new("delete", ArgumentType::Bool, true, "True to delete locally, false to keep and revive remotely"),
            ],
        },
        CommandDescriptor {
            name: "sync.restart_service".to_string(),
            title: "Restart Sync Service".to_string(),
            description: "Restart the sandboxed SyncServer process".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "tab.send_to_device".to_string(),
            title: "Send Tab to Device".to_string(),
            description: "Send a tab or link to one connected device or all devices".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Tab ID to send (defaults to active tab)"),
                ArgumentSchema::new("url", ArgumentType::String, false, "Explicit link URL to send"),
                ArgumentSchema::new("title", ArgumentType::String, false, "Title for explicit URL"),
                ArgumentSchema::new("device_id", ArgumentType::String, false, "Target device ID (omit for all devices)"),
            ],
        },
        CommandDescriptor {
            name: "tab.close_on_device".to_string(),
            title: "Close Tab on Device".to_string(),
            description: "Request closing an open tab on another connected device".to_string(),
            arguments: vec![
                ArgumentSchema::new("device_id", ArgumentType::String, true, "Target device ID"),
                ArgumentSchema::new("url", ArgumentType::String, true, "Tab URL to close"),
            ],
        },
        CommandDescriptor {
            name: "synced_tabs.open".to_string(),
            title: "Synced Tabs".to_string(),
            description: "Open the Library's Synced Tabs section showing tabs from other devices".to_string(),
            arguments: Vec::new(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmark_root_guids_roundtrip() {
        for (id, guid) in [
            (BOOKMARKS_TOOLBAR, BOOKMARK_ROOT_TOOLBAR_GUID),
            (BOOKMARKS_MENU, BOOKMARK_ROOT_MENU_GUID),
            (OTHER_BOOKMARKS, BOOKMARK_ROOT_UNFILED_GUID),
            (MOBILE_BOOKMARKS, BOOKMARK_ROOT_MOBILE_GUID),
        ] {
            assert_eq!(bookmark_root_guid(id), Some(guid));
            assert_eq!(bookmark_root_id_from_guid(guid), Some(id));
        }
        assert_eq!(bookmark_root_guid(99), None);
    }

    #[test]
    fn synced_prefs_split_firefox_zen_from_zendia_only() {
        let mut model = BrowserModel::default();
        model.settings.window_drag_from_content = false;
        model.settings.vim_leader = ",".to_string();
        model.share.display_name = "Alice".to_string();
        model.sync.engines.spaces_normal_tabs = true;

        let (ff, zd) = export_synced_prefs(&model);
        assert_eq!(ff.get("zen.view.drag-window-from-content"), Some(&Value::Bool(false)));
        assert_eq!(ff.get("zen.share.display-name"), Some(&Value::String("Alice".into())));
        assert_eq!(ff.get("zen.spaces-sync.normal-tabs"), Some(&Value::Bool(true)));
        assert!(!ff.contains_key("zendia.vim.leader"));
        assert_eq!(zd.get("zendia.vim.leader"), Some(&Value::String(",".into())));

        let mut target = BrowserModel::default();
        assert!(apply_synced_prefs(&mut target, &ff, &zd));
        assert!(!target.settings.window_drag_from_content);
        assert_eq!(target.settings.vim_leader, ",");
        assert_eq!(target.share.display_name, "Alice");
        assert!(target.sync.engines.spaces_normal_tabs);
    }

    #[test]
    fn sync_commands_parse_and_describe() {
        let args = vec![
            ("spaces".to_string(), "true".to_string()),
            ("spaces_normal_tabs".to_string(), "true".to_string()),
        ];
        let cmd = parse_command("sync.set_engines", &args).unwrap().unwrap();
        assert_eq!(cmd.name(), "sync.set_engines");
        let names: Vec<String> = command_descriptors().into_iter().map(|d| d.name).collect();
        assert!(names.contains(&"account.sign_in".to_string()));
        assert!(names.contains(&"tab.send_to_device".to_string()));
        assert!(names.contains(&"tab.close_on_device".to_string()));
    }
}
