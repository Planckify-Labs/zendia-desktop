/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Adapter boundary between the browser core and the sandboxed `ExtensionServer` process.

use crate::commands::CommandResult;
use crate::modules::{ExtensionContextMenuItem, ExtensionId};

/// Receives WebExtension lifecycle, action, prompt, and menu commands from the core and forwards them to
/// `ExtensionServer`.
pub trait ExtensionSource: Send + Sync {
    /// Invokes an extension's browser/page action on the currently active tab.
    fn invoke_action(&self, extension_id: &ExtensionId) -> CommandResult;

    /// Enables or disables an installed extension.
    fn set_enabled(&self, extension_id: &ExtensionId, enabled: bool) -> CommandResult;

    /// Allows or forbids an extension in private windows.
    fn set_private_allowed(&self, _extension_id: &ExtensionId, _allowed: bool) -> CommandResult {
        Ok(())
    }

    /// Pins or unpins an extension's button on the browser toolbar.
    fn set_toolbar_pinned(&self, extension_id: &ExtensionId, pinned: bool) -> CommandResult;

    /// Uninstalls an extension.
    fn remove(&self, extension_id: &ExtensionId) -> CommandResult;
    /// The per-site access choices for `extension_id` on `url` in tab `tab` (`None` for MV2 extensions).
    fn origin_controls(
        &self,
        _extension_id: &ExtensionId,
        _tab: Option<i64>,
        _url: &str,
    ) -> Option<crate::modules::OriginControls> {
        None
    }
    /// Sets the site access for `url`'s host: `always` for "Always Allow on <host>", otherwise "Only When Clicked".
    fn set_site_access(&self, _extension_id: &ExtensionId, _url: &str, _always: bool) -> CommandResult {
        Ok(())
    }
    /// Removes `extension_id` without asking, for a removal the user already confirmed in the browser's own dialog.
    fn remove_confirmed(&self, extension_id: &ExtensionId) -> CommandResult {
        self.remove(extension_id)
    }

    /// Reloads an installed extension from disk or package store.
    fn reload(&self, extension_id: &ExtensionId) -> CommandResult;

    /// Installs an unpacked extension directory or packaged `.crx`/`.xpi`/`.zip` archive from `path`.
    fn install_path(&self, path: &str) -> CommandResult;

    /// Answers a pending user consent prompt (install, optional permissions, or uninstall).
    fn answer_prompt(&self, token: u64, accepted: bool) -> CommandResult;

    /// Stops a running install, or gives up a failed one, answering the store page that asked for it.
    fn cancel_install(&self, _install_id: u64) -> CommandResult {
        Ok(())
    }

    /// Tries a failed install again.
    fn retry_install(&self, _install_id: u64) -> CommandResult {
        Ok(())
    }

    /// Synchronously queries extension-registered context menu items matching a serialized click target JSON object.
    fn context_menu_items(&self, target_json: &str) -> Vec<ExtensionContextMenuItem>;

    /// Dispatches a click on an extension-registered context menu item.
    fn context_menu_clicked(&self, extension_id: &ExtensionId, item_id: &str, target_json: &str) -> CommandResult;

    /// Invokes a manifest-declared keyboard command on an extension.
    fn invoke_command(&self, extension_id: &ExtensionId, name: &str) -> CommandResult;

    /// What became of notification `id`, which an extension showed (see [`crate::notifications::is_from_extension`]).
    fn notification_event(&self, _id: u64, _event: crate::notifications::NotificationReport) {}

    /// Restarts the `ExtensionServer` process.
    fn restart_service(&self) -> CommandResult;
}
