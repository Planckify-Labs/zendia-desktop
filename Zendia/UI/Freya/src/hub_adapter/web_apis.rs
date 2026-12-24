/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What a document asks the browser for through the engine's one embedder request (`zendia_page_request`): Web
//! Share's sheet, and the Web APIs that follow it. The Hub has completed and checked the details (the document's
//! origin, its top-level origin, whether it is a secure context); the core decides, and its answer goes back with
//! `zendia_answer_page_request`.

use super::HubTabAdapter;
use crate::hub;
use hub_protocol::ipc_types::hub_server::messages as server;
use libipc_rust::wire::Utf8String;
use std::path::{Path, PathBuf};
use zendia_browser_core::web_share::{self, SharedFile, WebShareRequest};

/// Answers a document's request (`TabSource::answer_page_request`).
pub(crate) fn send_page_request_answer(view_id: u64, answer_id: u64, answer: &str) {
    hub::connection().post_or_log(server::ZendiaAnswerPageRequest {
        view_id,
        answer_id,
        answer_json: Utf8String::from(answer),
    });
}

/// Tells the Hub what links of schemes sites handle open with (`TabSource::set_protocol_handlers`).
pub(super) fn send_protocol_handlers(json: &str) {
    hub::connection().post_or_log(server::ZendiaSetProtocolHandlers {
        handlers_json: Utf8String::from(json),
    });
}

/// Tells the Hub the storage access grants (`TabSource::set_storage_access_grants`).
pub(super) fn send_storage_access_grants(json: &str) {
    hub::connection().post_or_log(server::ZendiaSetStorageAccessGrants {
        grants_json: Utf8String::from(json),
    });
}

/// The screens or windows shared with tabs (`getDisplayMedia()`), by view: dropping one closes the portal's session.
#[cfg(target_os = "linux")]
fn display_sessions()
-> &'static std::sync::Mutex<std::collections::HashMap<u64, zendia_browser_core::screen_capture::ScreenCastSession>> {
    static SESSIONS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<u64, zendia_browser_core::screen_capture::ScreenCastSession>>,
    > = std::sync::OnceLock::new();
    SESSIONS.get_or_init(Default::default)
}

/// Active Windows screen-sharing views (`getDisplayMedia()`), tracked so Stop Sharing clears them cleanly.
#[cfg(target_os = "windows")]
fn windows_display_sessions() -> &'static std::sync::Mutex<std::collections::HashSet<u64>> {
    static SESSIONS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<u64>>> = std::sync::OnceLock::new();
    SESSIONS.get_or_init(Default::default)
}

impl HubTabAdapter {
    /// The user allowed a page to share: the desktop's picker asks what (off the UI thread on Linux) or uses the
    /// chosen monitor/window target on Windows, the engine gets the stream for the tab, and the page hears.
    pub(super) fn start_display_capture(
        &self,
        tab_id: zendia_browser_core::model::TabId,
        view_id: u64,
        answer_id: u64,
        target_id: Option<&str>,
    ) {
        #[cfg(target_os = "linux")]
        {
            let _ = target_id;
            let core = self.core.clone();
            let _ = std::thread::Builder::new()
                .name("zendia-screen-cast".into())
                .spawn(move || match zendia_browser_core::screen_capture::start_screen_cast() {
                    Ok(session) => {
                        let fd = match session.pipewire_fd.try_clone() {
                            Ok(fd) => fd,
                            Err(error) => {
                                eprintln!("zendia: screen sharing: {error}");
                                send_page_request_answer(view_id, answer_id, r#"{"granted":false}"#);
                                return;
                            }
                        };
                        hub::connection().post_or_log(server::ZendiaSetDisplaySource {
                            view_id,
                            pipewire_remote: libipc_rust::wire::File(fd),
                            node_id: session.node_id,
                        });
                        display_sessions()
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .insert(view_id, session);
                        core.feed_tab_device_usage(tab_id, None, None, Some(true), None);
                        send_page_request_answer(view_id, answer_id, r#"{"granted":true}"#);
                    }
                    Err(error) => {
                        if error != zendia_browser_core::screen_capture::ScreenCastError::Cancelled {
                            eprintln!("zendia: screen sharing: {error:?}");
                        }
                        send_page_request_answer(view_id, answer_id, r#"{"granted":false}"#);
                    }
                });
        }
        #[cfg(target_os = "windows")]
        {
            let chosen = target_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("monitor-index:0");
            hub::connection().post_or_log(server::ZendiaSetDisplaySourceTarget {
                view_id,
                target_id: libipc_rust::wire::ByteString(chosen.as_bytes().to_vec()),
            });
            windows_display_sessions()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(view_id);
            self.core.feed_tab_device_usage(tab_id, None, None, Some(true), None);
            send_page_request_answer(view_id, answer_id, r#"{"granted":true}"#);
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = (tab_id, target_id);
            send_page_request_answer(view_id, answer_id, r#"{"granted":false}"#);
        }
    }

    /// Ends the sharing of the view's screen, if any: the portal's session closes and the page's track ends.
    pub(super) fn stop_display_capture_of_view(&self, view_id: u64) {
        #[cfg(target_os = "linux")]
        {
            let session = display_sessions()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&view_id);
            if session.is_some() {
                hub::connection().post_or_log(server::ZendiaClearDisplaySource { view_id });
                self.core
                    .feed_tab_device_usage(self.tab_id_for_view(view_id), None, None, Some(false), None);
            }
        }
        #[cfg(target_os = "windows")]
        {
            let removed = windows_display_sessions()
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&view_id);
            if removed {
                hub::connection().post_or_log(server::ZendiaClearDisplaySource { view_id });
                self.core
                    .feed_tab_device_usage(self.tab_id_for_view(view_id), None, None, Some(false), None);
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let _ = view_id;
    }

    /// A document of `view_id` asks the browser for something (`zendia_page_request`), by `kind`.
    pub fn on_page_request(&self, view_id: u64, answer_id: u64, kind: &str, details_json: &str, blobs: Vec<Vec<u8>>) {
        let tab_id = self.tab_id_for_view(view_id);
        let answer = match kind {
            "share" => {
                let files = save_shared_files(view_id, answer_id, details_json, blobs);
                match WebShareRequest::from_engine_json(view_id, answer_id, details_json, files) {
                    Some(request) => self.core.feed_web_share(tab_id, request),
                    None => Some(web_share::answer_error("DataError")),
                }
            }
            "registerProtocolHandler"
            | "unregisterProtocolHandler"
            | "storageAccess.has"
            | "storageAccess.request"
            | "displayMedia"
            | "persistentStorage.query"
            | "persistentStorage.request" => {
                self.core
                    .feed_page_permission_request(tab_id, view_id, answer_id, kind, details_json)
            }
            "credentials.get" | "credentials.store" | "credentials.preventSilentAccess" => {
                Some(self.core.feed_credentials_request(tab_id, kind, details_json))
            }
            "keyboardLock" => {
                let keys = serde_json::from_str::<serde_json::Value>(details_json)
                    .ok()
                    .and_then(|value| {
                        value.get("keys").and_then(serde_json::Value::as_array).map(|keys| {
                            keys.iter()
                                .filter_map(serde_json::Value::as_str)
                                .map(str::to_string)
                                .collect::<Vec<_>>()
                        })
                    })
                    .unwrap_or_default();
                self.core.feed_keyboard_lock_request(view_id, Some(keys));
                Some("{}".to_string())
            }
            "keyboardUnlock" => {
                self.core.feed_keyboard_lock_request(view_id, None);
                Some("{}".to_string())
            }
            "widevine.access" => crate::widevine::on_widevine_access_request(
                std::sync::Arc::clone(&self.core),
                tab_id,
                view_id,
                answer_id,
                details_json,
            ),
            _ => Some(r#"{"error":"unavailable"}"#.to_string()),
        };
        if let Some(answer) = answer {
            send_page_request_answer(view_id, answer_id, &answer);
        }
    }

    /// The view's document went away: what it asked waits for nothing any more.
    pub(super) fn page_requests_view_gone(&self, view_id: u64) {
        let tab_id = self.tab_id_for_view(view_id);
        self.core.feed_web_share_view_gone(view_id, tab_id);
        self.core.feed_page_permissions_view_gone(view_id);
        self.stop_display_capture_of_view(view_id);
        // NB: A new document holds no lock of the one before.
        self.core.feed_keyboard_lock_request(view_id, None);
        crate::widevine::on_view_gone(view_id);
    }

    /// The sandboxed Widevine CDM process exited unexpectedly while serving `view_id`.
    pub fn on_widevine_crashed(&self, view_id: u64, version: String) {
        let tab_id = self.tab_id_for_view(view_id);
        crate::widevine::on_widevine_crashed(&self.core, tab_id, version);
    }
}

/// Where a share's files are kept for its targets (a web chat site uploads them from there): the cache, one folder
/// per share.
fn shared_files_dir(view_id: u64, answer_id: u64) -> Option<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    Some(
        cache
            .join("zendia")
            .join("shared")
            .join(format!("{view_id}-{answer_id}")),
    )
}

/// A file name the page gave, made safe to save under: no folders, no hidden or empty names.
fn safe_file_name(name: &str, index: usize) -> String {
    let base: String = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let base = base.trim().trim_start_matches('.').to_string();
    if base.is_empty() {
        format!("shared-{}", index + 1)
    } else {
        base
    }
}

/// Saves the files a page shares, under the names its details give, in a folder of the share's own.
fn save_shared_files(view_id: u64, answer_id: u64, details_json: &str, blobs: Vec<Vec<u8>>) -> Vec<SharedFile> {
    if blobs.is_empty() {
        return Vec::new();
    }
    let Some(dir) = shared_files_dir(view_id, answer_id) else {
        return Vec::new();
    };
    let _ = std::fs::remove_dir_all(&dir);
    if std::fs::create_dir_all(&dir).is_err() {
        return Vec::new();
    }
    let entries = WebShareRequest::file_entries(details_json);
    let mut used = std::collections::HashSet::new();
    let mut files = Vec::new();
    for (index, bytes) in blobs.into_iter().enumerate() {
        let (name, mime) = entries.get(index).cloned().unwrap_or_default();
        let mut file_name = safe_file_name(&name, index);
        // NB: Two files of the same name keep both.
        if !used.insert(file_name.clone()) {
            file_name = format!("{}-{file_name}", index + 1);
            used.insert(file_name.clone());
        }
        let path = dir.join(&file_name);
        if std::fs::write(&path, &bytes).is_err() {
            continue;
        }
        files.push(SharedFile {
            name: file_name,
            mime,
            size: bytes.len() as u64,
            path,
        });
    }
    files
}

#[cfg(test)]
mod tests {
    use super::safe_file_name;

    #[test]
    fn shared_file_names_stay_in_their_folder() {
        assert_eq!(safe_file_name("../../etc/passwd", 0), "passwd");
        assert_eq!(safe_file_name("photo.png", 0), "photo.png");
        assert_eq!(safe_file_name(".bashrc", 0), "bashrc");
        assert_eq!(safe_file_name("", 2), "shared-3");
        assert_eq!(safe_file_name("a\\b.txt", 0), "b.txt");
    }
}
