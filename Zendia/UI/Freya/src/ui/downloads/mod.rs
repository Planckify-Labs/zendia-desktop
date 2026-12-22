/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Native Freya Download Manager surfaces (Download Details Popover in D1, Add/Batch dialogs and Scheduler UI in D2–D8).

pub mod accounts_settings;
pub mod add_dialog;
pub mod archive_password;
pub mod archive_settings;
pub mod automation_settings;
pub mod click_n_load;
pub mod details_card;
pub mod details_popover;
pub mod fields;
pub mod general_settings;
pub mod icons;
pub mod properties;
pub mod settings;
pub mod sheet;
pub mod thumbnail;
pub mod torrent_add;
pub mod torrent_details;
pub mod torrent_settings;
pub mod video_choices;
pub mod video_list;
pub mod video_panel;
pub mod video_settings;

pub use details_popover::{
    DownloadDetailsLayer, DownloadDetailsViewState, try_use_download_details_state, use_provide_download_details_state,
};
