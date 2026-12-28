/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Shared library for Zendia's Freya UI, used by both the `zendia` browser binary and the standalone
//! `zendia-gallery` component viewer.

#[macro_use]
extern crate zendia_print;

pub mod agents;
pub mod aria2;
pub mod browser;
pub mod captcha_shot;
pub mod clipboard_read;
pub mod clipboard_write;
pub mod devtools_client;
pub mod devtools_network;
pub mod dictation;
pub mod downloads;
pub mod extension_bookmarks;
pub mod extension_notifications;
pub mod extensions;
pub mod frames;
pub mod gallery;
pub mod hub;
pub mod hub_adapter;
pub mod idle_memory;
pub mod input;
pub mod page_a11y;
pub mod page_style;
pub mod passwords;
pub mod perf;
pub mod print;
pub mod profile_windows;
#[cfg(target_os = "linux")]
pub mod read_ahead;
pub mod runtime;
pub mod save_page;
pub mod settings;
pub mod setup_handoff;
pub mod single_instance;
pub mod sync_adapter;
pub mod torrents;
pub mod ublock;
pub mod ui;
pub mod updater;
pub mod webchat_ask;
pub mod widevine;
