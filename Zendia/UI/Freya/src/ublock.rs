/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Installs uBlock Origin from addons.mozilla.org while the Shield is on and it is missing (the rules are in
//! [`zendia_browser_core::ublock`]). One install at a time; a failed one (offline, say) waits for the next start or
//! for the Shield to be turned on again, so AMO is not asked over and over.

use crate::extensions::ExtensionAdapter;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::extension_source::ExtensionSource;
use zendia_browser_core::modules::ExtensionId;
use zendia_browser_core::stub::StubBackend;
use zendia_browser_core::ublock;

/// The biggest package accepted (uBlock Origin is a few MB).
const MAX_PACKAGE_BYTES: usize = 64 * 1024 * 1024;

struct InstallState {
    installing: bool,
    failed_this_start: bool,
}

static STATE: Mutex<InstallState> = Mutex::new(InstallState {
    installing: false,
    failed_this_start: false,
});

/// Installs uBlock Origin in the background if the Shield wants it and the ExtensionServer is up.
pub fn ensure(core: &Arc<StubBackend>, extensions: &Arc<ExtensionAdapter>) {
    if !ublock::needs_install(&core.model()) || !extensions.is_connected() {
        return;
    }
    {
        let mut state = STATE.lock().unwrap_or_else(|error| error.into_inner());
        if state.installing || state.failed_this_start {
            return;
        }
        state.installing = true;
    }
    let core = Arc::clone(core);
    let extensions = Arc::clone(extensions);
    let spawned = std::thread::Builder::new().name("zendia-ublock".into()).spawn(move || {
        let result = install(&core, &extensions);
        let mut state = STATE.lock().unwrap_or_else(|error| error.into_inner());
        state.installing = false;
        if let Err(error) = result {
            eprintln!("zendia: could not install uBlock Origin: {error}");
            state.failed_this_start = true;
        }
    });
    if spawned.is_err() {
        STATE.lock().unwrap_or_else(|error| error.into_inner()).installing = false;
    }
}

/// The Shield was turned on: a failed install may be tried again now.
pub fn allow_retry() {
    STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .failed_this_start = false;
}

fn install(core: &StubBackend, extensions: &ExtensionAdapter) -> Result<(), String> {
    let fetched = zendia_site_security::fetch::fetch(&ublock::install_url(), MAX_PACKAGE_BYTES)?;
    let path = std::env::temp_dir().join(format!("zendia-ublock-{}.xpi", std::process::id()));
    std::fs::write(&path, &fetched.bytes).map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    let installed = extensions.install_from_path(&path.to_string_lossy());
    let _ = std::fs::remove_file(&path);
    let info = installed.map_err(|error| error.to_string())?;
    let id = info.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
    if id != ublock::UBLOCK_ID {
        // Like the old Zendia's `onDownloadEnded` check: anything but uBlock Origin is not kept.
        let _ = extensions.remove_confirmed(&ExtensionId(id.clone()));
        return Err(format!("the package is `{id}`, not uBlock Origin"));
    }
    if !core.model().shield_enabled {
        // Turned down while it was downloading.
        let _ = extensions.remove_confirmed(&ExtensionId(id));
        return Ok(());
    }
    eprintln!("zendia: installed uBlock Origin from {}", ublock::install_url());
    Ok(())
}
