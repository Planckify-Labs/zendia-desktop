/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The UI's connection to the Hub, and what the Hub said when the UI started, for every part of the UI to reach.

use crate::settings::Settings;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::{Hub_DownloadState, Hub_UIInfo, HubConnection, Incoming, URL_URL};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

pub struct Startup {
    pub connection: Arc<HubConnection>,
    pub incoming: async_channel::Receiver<Incoming>,
    pub settings: Settings,
    pub initial_urls: Vec<URL_URL>,
    pub initial_downloads: Vec<Hub_DownloadState>,
    pub user_agent: String,
    pub data_directory: PathBuf,
    pub config_directory: PathBuf,
    pub crash_report_directory: PathBuf,
    pub devtools_enabled: bool,
    pub devtools_port: Option<u16>,
    pub navigator_compatibility_mode: zendia_browser_core::devtools::NavigatorCompatMode,
    pub scripting_enabled: bool,
    pub blocks_pop_ups: bool,
    pub locale: String,
    pub load_extensions: Vec<String>,
    pub auto_accept_extension_prompts: bool,
}

static STARTUP: OnceLock<Startup> = OnceLock::new();
static UI_INFO: OnceLock<Mutex<Hub_UIInfo>> = OnceLock::new();

pub fn set_startup(startup: Startup) {
    if STARTUP.set(startup).is_err() {
        panic!("The UI connected to the Hub twice");
    }
}

pub fn set_ui_info(info: Hub_UIInfo) {
    if let Some(lock) = UI_INFO.get() {
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = info;
    } else {
        let _ = UI_INFO.set(Mutex::new(info));
    }
}

/// Mutates the shared [`Hub_UIInfo`] snapshot and posts `UiInfoChanged` to the Hub when `update` reports a change.
pub fn update_ui_info(update: impl FnOnce(&mut Hub_UIInfo) -> bool) {
    let Some(lock) = UI_INFO.get() else {
        return;
    };
    let next = {
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !update(&mut guard) {
            return;
        }
        guard.clone()
    };
    if let Some(startup) = STARTUP.get() {
        startup.connection.post_or_log(server::UiInfoChanged { info: next });
    }
}

pub fn startup() -> &'static Startup {
    STARTUP.get().expect("the UI is connected to the Hub")
}

pub fn connection() -> &'static HubConnection {
    &startup().connection
}
