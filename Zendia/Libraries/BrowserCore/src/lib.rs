/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The browser core, which runs in the UI process.
//!
//! It holds the command registry, through which every caller (the window, InputServer, ExtensionServer and
//! AgentServer) drives the browser; the browser model (windows and tabs); the event bus that tells subscribers what
//! changed; and the profile data (history, bookmarks, sessions). It runs with or without a window, so agents can work
//! headless.
//!
//! See `Zendia/Documentation/Architecture.md`, "The command layer".

#[macro_use]
extern crate zendia_print;

pub mod accessibility;
pub mod address_bar;
pub mod agent;
pub mod agent_source;
pub mod autofill;
pub mod autopush;
pub mod background_tabs;
pub mod bookmark_store;
pub mod bookmarks;
pub mod bounded;
pub mod captcha;
pub mod chrome_actions;
pub mod commands;
pub mod crash_reports;
pub mod date_picker;
pub mod default_browser;
pub mod desktop;
pub mod devtools;
pub mod dnd;
pub mod download_prefs;
pub mod download_source;
pub mod downloads;
pub mod downloads_store;
pub mod drm;
pub mod events;
pub mod extension_source;
pub mod external_apps;
pub mod focus;
pub mod fullscreen;
pub mod geolocation;
pub mod gestures;
pub mod history;
pub mod history_store;
pub mod http_auth;
pub mod idle;
pub mod ime;
pub mod import;
pub mod input_state;
pub mod library;
pub mod library_media;
pub mod markdown;
pub mod media;
pub mod mention;
pub mod menu_samples;
pub mod menus;
pub mod model;
pub mod modules;
pub mod mpris;
pub mod notifications;
pub mod onboarding;
pub mod page_actions;
pub mod page_dialog;
pub mod page_load;
pub mod passkeys;
pub mod passwords;
pub mod pdf_import;
pub mod pdf_tab;
pub mod permissions;
pub mod picker;
pub mod pip;
pub mod print;
pub mod privacy;
pub mod profiles;
pub mod protocol_handlers;
pub mod push;
pub mod push_service;
mod radicals;
pub mod reader;
pub mod region;
pub mod result_highlight;
pub mod results_learner;
pub mod screen_capture;
pub mod search_engines;
pub mod secrets;
pub mod session;
pub mod session_store;
pub mod settings;
pub mod share;
pub mod shell_layout;
pub mod shortcuts;
pub mod site_info;
pub mod site_rules;
pub mod site_store;
pub mod space_appearance;
pub mod space_routing;
pub mod spellcheck;
pub mod split;
pub mod split_actions;
pub mod stub;
pub mod sync;
pub mod sync_source;
pub mod tab_actions;
pub mod tab_source;
pub mod toasts;
pub mod translation;
pub mod tts;
pub mod ublock;
pub mod updater;
pub mod vim_keys;
pub mod wake_lock;
pub mod web_push;
pub mod web_share;
pub mod webchat;
pub mod windows;

/// Installs `rustls`'s `ring` crypto provider as the process default so workspace feature unification
/// (`reqwest` pulling `aws-lc-rs` alongside `ring`) never panics in `rustls::crypto::CryptoProvider::get_default`.
pub fn install_default_rustls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}
#[cfg(windows)]
pub mod windows_printing;
pub mod yank_webchat_actions;

pub use zendia_module_api::contributions;
pub use zendia_module_api::ui;

use crate::commands::{Command, CommandDescriptor, CommandResult};
use crate::events::Subscription;
use crate::model::{BrowserModel, WindowId};

/// Public facade over the browser core used by Freya, headless runners, and service adapters.
pub trait BrowserCore: Send + Sync {
    /// Returns a snapshot of the current browser model.
    fn model(&self) -> BrowserModel;

    /// Returns a snapshot of the current browser model projected for `window_id` without an intermediate full clone.
    fn model_for_window(&self, window_id: WindowId) -> BrowserModel {
        self.model().project_for_window(window_id)
    }

    /// Subscribes to subsequent events published by the core.
    fn subscribe(&self) -> Subscription;

    /// Invokes a named, typed browser command for a caller with no window, such as an agent. Requests it
    /// makes of a view go to the focused window.
    fn invoke(&self, command: Command) -> CommandResult;

    /// Invokes a command on behalf of `window`'s view, so requests it makes of a view (open a panel, show the palette)
    /// reach that window and no other.
    fn invoke_in(&self, window: WindowId, command: Command) -> CommandResult;

    /// Lists descriptors for all commands registered in the core.
    fn commands(&self) -> Vec<CommandDescriptor>;

    /// Asks the extension for its button menu's items and site access on the active page. The extension answers
    /// over IPC, so call it when the menu opens, not while drawing.
    fn extension_action_menu(
        &self,
        _extension_id: &crate::modules::ExtensionId,
    ) -> crate::modules::ExtensionActionMenu {
        crate::modules::ExtensionActionMenu::default()
    }

    /// What `url`'s site (its base domain) stores, from the engine. Asks over IPC, so call it off the UI thread.
    fn site_data_usage(&self, _url: &str) -> Option<crate::site_info::SiteDataUsage> {
        None
    }
}
