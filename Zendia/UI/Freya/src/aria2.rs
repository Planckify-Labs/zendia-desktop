// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The aria2 RPC in the browser process: started, stopped and given its secret and allowed pages as Settings ->
//! Downloads -> Automation says. Its calls go through the core's commands, like the window's.

use std::sync::{Arc, Mutex, OnceLock, RwLock};
use zendia_aria2_rpc::server::{Access, Server};
use zendia_aria2_rpc::{Backend, Item};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::downloads::add::StartWhen;
use zendia_browser_core::stub::StubBackend;

struct CoreBackend(Arc<StubBackend>);

fn validate_rpc_folder(raw: &str, default_dir: &std::path::Path) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Empty download directory".into());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("Download directory contains control characters".into());
    }
    let path = std::path::Path::new(trimmed);
    if path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err("Download directory must not contain '..' traversal segments".into());
    }
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        default_dir.join(path)
    };
    if !resolved.starts_with(default_dir) {
        return Err("aria2 RPC download directory must stay within the configured Downloads folder".into());
    }
    Ok(resolved.to_string_lossy().into_owned())
}

impl Backend for CoreBackend {
    fn add_uri(
        &self,
        url: &str,
        folder: Option<String>,
        name: Option<String>,
        paused: bool,
    ) -> Result<Option<u64>, String> {
        let default_dir = zendia_browser_core::downloads_store::default_user_downloads_dir();
        let validated_folder = match folder.filter(|f| !f.trim().is_empty()) {
            Some(f) => Some(validate_rpc_folder(&f, &default_dir)?),
            None => None,
        };
        let start = if paused { StartWhen::Later } else { StartWhen::Now };
        self.0
            .add_from_outside(url, validated_folder, name, start)
            .map(|id| id.map(|i| i.0))
            .map_err(|e| e.to_string())
    }

    fn list(&self) -> Vec<Item> {
        self.0
            .downloads_for_outside()
            .into_iter()
            .map(|v| Item {
                id: v["id"].as_u64().unwrap_or(0),
                name: v["name"].as_str().unwrap_or_default().to_string(),
                url: v["url"].as_str().unwrap_or_default().to_string(),
                status: v["status"].as_str().unwrap_or_default().to_string(),
                total: v["total_bytes"].as_u64(),
                done: v["done_bytes"].as_u64().unwrap_or(0),
                speed: v["speed"].as_u64().unwrap_or(0),
                folder: v["folder"].as_str().map(str::to_string),
                path: v["path"].as_str().map(str::to_string),
                error: v["error"].as_str().map(str::to_string),
            })
            .collect()
    }

    fn control(&self, id: u64, action: &str) -> Result<(), String> {
        self.0.control_from_outside(id, action).map_err(|e| e.to_string())
    }

    fn default_folder(&self) -> String {
        zendia_browser_core::downloads_store::default_user_downloads_dir()
            .to_string_lossy()
            .into_owned()
    }
}

struct Running {
    server: Server,
    access: Arc<RwLock<Access>>,
    port: u16,
}

fn running() -> &'static Mutex<Option<Running>> {
    static R: OnceLock<Mutex<Option<Running>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// Brings the RPC in line with Settings: on or off, its port, its secret and the pages allowed to call it.
pub fn apply(core: &Arc<StubBackend>) {
    let prefs = core.model().download_prefs.outside;
    let mut r = running().lock().unwrap_or_else(|e| e.into_inner());
    if !prefs.aria2 {
        *r = None;
        core.set_aria2_state(None);
        return;
    }
    let Some(secret) = core.aria2_secret(false) else {
        eprintln!("zendia: the aria2 RPC needs a place to keep its secret");
        *r = None;
        return;
    };
    let access = Access {
        secret: secret.clone(),
        origins: prefs.aria2_origins.clone(),
    };
    if let Some(run) = r.as_ref().filter(|run| run.port == prefs.aria2_port) {
        *run.access.write().unwrap_or_else(|e| e.into_inner()) = access;
        core.set_aria2_state(Some((run.port, secret)));
        return;
    }
    *r = None;
    let shared = Arc::new(RwLock::new(access));
    match Server::start(
        prefs.aria2_port,
        Arc::clone(&shared),
        Arc::new(CoreBackend(Arc::clone(core))),
    ) {
        Ok(server) => {
            core.set_aria2_state(Some((server.port, secret)));
            *r = Some(Running {
                port: server.port,
                server,
                access: shared,
            })
        }
        Err(e) => {
            core.set_aria2_state(None);
            core.show_toast(format!("The aria2 RPC could not start: {e}"), None, None);
        }
    }
}

/// Whether the RPC runs, on which port.
pub fn port() -> Option<u16> {
    running()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|r| r.server.port)
}
