/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! uBlock Origin comes with Zendia, as it did with the old Zendia (`ZendiaUblock.sys.mjs`): it is installed from
//! addons.mozilla.org the first time the browser runs, without marking the browser as managed. It updates from AMO,
//! and the user may disable or remove it. Removing it turns the Shield off, so it stays removed. Turning the Shield
//! off removes it; turning it on installs it again. A failed install (offline, say) is tried again on the next start.

use crate::model::BrowserModel;

/// uBlock Origin's add-on id on AMO (Firefox build). The Chrome Web Store build has its own id.
pub const UBLOCK_ID: &str = "uBlock0@raymondhill.net";

/// The latest signed uBlock Origin package on AMO (it redirects to the CDN).
pub const INSTALL_URL: &str = "https://addons.mozilla.org/firefox/downloads/latest/ublock-origin/latest.xpi";

/// Environment variable that points the install at another URL. Tests set it to a local server; unset, AMO is used.
pub const INSTALL_URL_ENV: &str = "ZENDIA_UBLOCK_INSTALL_URL";

/// Where the package is fetched from.
pub fn install_url() -> String {
    std::env::var(INSTALL_URL_ENV)
        .ok()
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| INSTALL_URL.to_string())
}

/// Whether `id`/`name` is uBlock Origin (the AMO build, the Chrome Web Store build, or a package named so).
pub fn is_ublock(id: &str, name: &str) -> bool {
    matches!(id, UBLOCK_ID | "cjpalhdlnbpafiamejdnhcphjbkeiagm") || name.eq_ignore_ascii_case("uBlock Origin")
}

/// The installed uBlock Origin, if any.
pub fn installed(model: &BrowserModel) -> Option<&crate::modules::ExtensionInfo> {
    model.extensions.iter().find(|ext| is_ublock(&ext.id.0, &ext.name))
}

/// Whether Zendia should install uBlock now: the Shield is on and it is missing.
pub fn needs_install(model: &BrowserModel) -> bool {
    model.shield_enabled && installed(model).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::{ExtensionId, ExtensionInfo};

    fn ext(id: &str, name: &str) -> ExtensionInfo {
        let mut info = crate::modules::sample_extensions().remove(0);
        info.id = ExtensionId(id.to_string());
        info.name = name.to_string();
        info
    }

    #[test]
    fn installs_only_while_the_shield_is_on_and_ublock_is_missing() {
        let mut model = BrowserModel {
            shield_enabled: true,
            ..BrowserModel::default()
        };
        assert!(needs_install(&model));
        model.extensions.push(ext("other@example.org", "Other"));
        assert!(needs_install(&model));
        model.extensions.push(ext(UBLOCK_ID, "uBlock Origin"));
        assert!(!needs_install(&model));
        model.extensions.clear();
        model.shield_enabled = false;
        assert!(!needs_install(&model));
    }

    #[test]
    fn recognises_every_ublock_build() {
        assert!(is_ublock(UBLOCK_ID, ""));
        assert!(is_ublock("cjpalhdlnbpafiamejdnhcphjbkeiagm", ""));
        assert!(is_ublock("x", "uBlock Origin"));
        assert!(!is_ublock("uBlock0@example.org", "uBlock Lite"));
    }
}
