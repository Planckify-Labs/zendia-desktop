/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The password manager's work outside the window: fetching the list of known breaches, as the old Zendia read it
//! from Mozilla's Remote Settings, once at start and then daily.

use std::sync::Arc;
use std::time::Duration;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::passwords::{BREACHES_URL, parse_breaches};
use zendia_browser_core::stub::StubBackend;

/// Fetches the breach list in the background, while breach alerts are on.
pub fn fetch_breaches(core: Arc<StubBackend>) {
    let _ = std::thread::Builder::new()
        .name("zendia-breaches".into())
        .spawn(move || {
            // NB: Give the window and the first pages the network first.
            std::thread::sleep(Duration::from_secs(20));
            loop {
                if core.model().settings.passwords_breach_alerts {
                    match zendia_site_security::fetch::fetch(BREACHES_URL, 16 * 1024 * 1024)
                        .map_err(|error| error.to_string())
                        .and_then(|fetched| parse_breaches(&String::from_utf8_lossy(&fetched.bytes)))
                    {
                        Ok(breaches) => core.feed_breaches(breaches),
                        Err(error) => eprintln!("zendia: could not fetch the breach list: {error}"),
                    }
                }
                std::thread::sleep(Duration::from_secs(24 * 60 * 60));
            }
        });
}
