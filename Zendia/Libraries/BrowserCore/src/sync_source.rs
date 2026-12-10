/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Adapter boundary between [`crate::stub::StubBackend`] and the sandboxed `zendia-sync-server` process.

use crate::commands::CommandResult;
use crate::sync::SyncEnginesConfig;

/// Receives account, sync, and device commands from the browser core and forwards them to `SyncServer`.
pub trait SyncSource: Send + Sync {
    /// Starts Phase 1 Firefox desktop OAuth + WebChannel sign-in.
    fn begin_sign_in(&self, entrypoint: &str, reauth_email: Option<&str>) -> CommandResult;

    /// Signs out of the Firefox account, optionally wiping local synced data.
    fn sign_out(&self, delete_local_data: bool) -> CommandResult;

    /// Disconnects Sync while keeping the Firefox account signed in.
    fn disconnect_sync(&self) -> CommandResult;

    /// Turns syncing on for the signed-in account (or initiates sign-in).
    fn turn_on_sync(&self) -> CommandResult;

    /// Runs an immediate sync cycle with a fresh snapshot of local non-private stores.
    fn sync_now(&self, reason: &str) -> CommandResult;

    /// Updates enabled Sync engines.
    fn set_engines(&self, engines: SyncEnginesConfig) -> CommandResult;

    /// Renames this computer on the user's Firefox account.
    fn set_device_name(&self, name: &str) -> CommandResult;

    /// Opens the Mozilla Account management page in a tab.
    fn manage_account(&self) -> CommandResult;

    /// Opens connected devices management on the Mozilla account in a tab.
    fn manage_devices(&self) -> CommandResult;

    /// Refreshes the connected devices list.
    fn refresh_devices(&self) -> CommandResult;

    /// Answers a pending `fxaccounts:can_link_account` merge warning prompt.
    fn confirm_can_link_account(&self, request_id: u64, allow: bool) -> CommandResult;

    /// Answers a pending Zen Spaces remote-delete prompt.
    fn confirm_remote_space_delete(&self, space_uuid: &str, delete: bool) -> CommandResult;

    /// Sends a tab/link to one device (`Some(id)`) or all Send-Tab-capable devices (`None`).
    fn send_tab(&self, target_device_id: Option<&str>, url: &str, title: &str, private: bool) -> CommandResult;

    /// Requests closing a tab on another device (`close-uri/v1`).
    fn close_remote_tab(&self, target_device_id: &str, url: &str) -> CommandResult;

    /// Notifies `SyncServer` that a local collection changed so the scheduler triggers after the immediate interval.
    fn notify_local_change(&self, _engine: &str) {}

    /// Restarts the sandboxed `SyncServer` process.
    fn restart_service(&self) -> CommandResult;
}
