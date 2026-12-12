/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What pages ask of the browser besides navigation: dialogs (`alert`, `confirm`, `prompt`, "Leave page?"), the
//! file, colour and date pickers, and other applications for links of other schemes. The core decides
//! (`page_dialog.rs`); this turns the Hub's requests into its feeds and its answers into Hub messages.

use super::HubTabAdapter;
use crate::hub;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::*;
use libipc_rust::wire::{File as WireFile, Utf8String, Utf16String};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use zendia_automation::{AutomationRequest, AutomationResponse};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::external_apps::{self, ExternalApp};
use zendia_browser_core::model::TabId;
use zendia_browser_core::page_dialog::{DateInputKind, PageDialog, PageDialogAnswer, PageDialogKind};

/// Hosts' registrable domains by the engine's public suffix list, as they were asked.
fn base_domains() -> &'static Mutex<HashMap<String, String>> {
    static DOMAINS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    DOMAINS.get_or_init(Default::default)
}

/// The applications the engine resolved for external links, until it releases them.
fn external_handlers() -> &'static Mutex<HashMap<u64, ExternalApp>> {
    static HANDLERS: OnceLock<Mutex<HashMap<u64, ExternalApp>>> = OnceLock::new();
    HANDLERS.get_or_init(Default::default)
}

impl HubTabAdapter {
    /// A page asks for a dialog. The core shows it, or answers it at once.
    pub fn on_page_dialog(&self, view_id: u64, kind: PageDialogKind, answer_id: Option<u64>) {
        let tab_id = self.tab_id_for_view(view_id);
        if matches!(kind, PageDialogKind::BeforeUnload) {
            self.core.focus_tab_for_beforeunload(tab_id);
        }
        let probe = kind.clone();
        let panel_page = self.panel_page_url(view_id);
        if let Some(answer) = self
            .core
            .feed_page_dialog(tab_id, kind, answer_id, None, panel_page.as_deref())
        {
            send_page_dialog_answer(view_id, &probe, answer_id, &answer);
        }
    }

    /// A colour or date picker: shown at the field the page focused, which the Automation World measures.
    pub fn on_page_picker(self: &Arc<Self>, view_id: u64, kind: PageDialogKind) {
        let adapter = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("zendia-picker-anchor".into())
            .spawn(move || {
                let tab_id = adapter.tab_id_for_view(view_id);
                let anchor = match adapter.eval_automation_sync(
                    tab_id,
                    AutomationRequest::FocusedBox,
                    std::time::Duration::from_millis(300),
                ) {
                    Ok(AutomationResponse::ElementBox { x, y, width, height }) if width > 0.0 || height > 0.0 => {
                        Some((
                            x.round() as i32,
                            y.round() as i32,
                            width.round() as i32,
                            height.round() as i32,
                        ))
                    }
                    _ => None,
                };
                let probe = kind.clone();
                let panel_page = adapter.panel_page_url(view_id);
                if let Some(answer) = adapter
                    .core
                    .feed_page_dialog(tab_id, kind, None, anchor, panel_page.as_deref())
                {
                    send_page_dialog_answer(view_id, &probe, None, &answer);
                }
            });
    }

    /// The tab's prompt text changed from the page's side (WebDriver).
    pub fn on_page_dialog_prompt_text(&self, view_id: u64, text: String) {
        self.core
            .feed_page_dialog_prompt_text(self.tab_id_for_view(view_id), text);
    }

    /// The engine accepts or dismisses the tab's dialog itself (WebDriver).
    pub fn on_page_dialog_close(&self, view_id: u64, accept: bool) {
        self.core.feed_page_dialog_close(self.tab_id_for_view(view_id), accept);
    }

    /// The browser is about to take the tab to another page: its dialog goes, and new ones answer at once until the
    /// page loads.
    pub fn on_before_browser_initiated_navigation(&self, view_id: u64) {
        self.core
            .feed_page_dialogs_suppressed(self.tab_id_for_view(view_id), true);
    }

    /// A new document took the tab.
    pub fn on_document_committed(&self, view_id: u64) {
        let tab_id = self.tab_id_for_view(view_id);
        self.core.feed_page_dialogs_suppressed(tab_id, false);
        self.core.feed_page_document_changed(tab_id);
        self.on_document_committed_translation(view_id);
        self.page_requests_view_gone(view_id);
    }

    /// `<input type=file>`: the desktop's file chooser, then the files the user picked (none when cancelled).
    pub fn on_file_picker(&self, view_id: u64, filter: Web_HTML_FileFilter, multiple: bool) {
        let host = self
            .core
            .model()
            .tab(self.tab_id_for_view(view_id))
            .map(|tab| zendia_browser_core::page_dialog::dialog_site(&tab.url))
            .unwrap_or_default();
        let _ = std::thread::Builder::new()
            .name("zendia-file-upload".into())
            .spawn(move || {
                let mut dialog = rfd::FileDialog::new().set_title("File Upload");
                if let Some(dir) = last_upload_dir(&host) {
                    dialog = dialog.set_directory(dir);
                }
                for (name, extensions) in upload_filters(&filter) {
                    dialog = dialog.add_filter(name, &extensions);
                }
                let picked: Vec<PathBuf> = if multiple {
                    dialog.pick_files().unwrap_or_default()
                } else {
                    dialog.pick_file().into_iter().collect()
                };
                if let Some(dir) = picked.first().and_then(|path| path.parent()) {
                    remember_upload_dir(&host, dir);
                }
                let selected_files = picked
                    .iter()
                    .filter(|path| path.is_file())
                    .filter_map(|path| {
                        let file = std::fs::File::open(path).ok()?;
                        let name = path.file_name()?.to_string_lossy().into_owned();
                        let last_modified = hub_protocol::file_last_modified_millis(&file);
                        Some(Web_HTML_SelectedFile {
                            name: Utf16String::from(name.as_str()),
                            contents: Web_HTML_SelectedFileContents::File(WireFile(file.into())),
                            last_modified,
                        })
                    })
                    .collect();
                hub::connection().post_or_log(server::ViewFilePickerClosed {
                    view_id,
                    selected_files,
                });
            });
    }

    /// The address of the page in `view_id` when it is a panel's page (web chat, an extension popup), not a tab's.
    fn panel_page_url(&self, view_id: u64) -> Option<String> {
        (self.is_auxiliary_view(view_id) && !self.is_dictation_view(view_id)).then(|| {
            let url = self.view_media_state(view_id).url;
            if url.is_empty() { "about:blank".to_string() } else { url }
        })
    }

    /// The engine asks which application opens `url`.
    pub fn on_external_url_resolve(&self, request_id: u64, url: String) {
        // NB: Sites that handle the scheme are a choice the dialog offers even when the system has no application, so
        //     the engine is answered with a handler of no application, which asks rather than fails.
        let scheme_of_url = url.split(':').next().unwrap_or_default().to_string();
        let has_web_handlers = !self.core.web_handlers_for_scheme(&scheme_of_url).is_empty();
        let _ = std::thread::Builder::new()
            .name("zendia-external-url".into())
            .spawn(move || {
                static NEXT_HANDLER: AtomicU64 = AtomicU64::new(1);
                let scheme = url.split(':').next().unwrap_or_default().to_string();
                if has_web_handlers && external_apps::default_app_for_scheme(&scheme).is_none() {
                    hub::connection().post_or_log(server::ExternalUrlHandlerResolved {
                        request_id,
                        handler_id: Some(NEXT_HANDLER.fetch_add(1, Ordering::Relaxed)),
                        application_name: Utf8String::from(""),
                        is_ladybird: false,
                    });
                    return;
                }
                let resolved = external_apps::default_app_for_scheme(&scheme).map(|app| {
                    let handler_id = NEXT_HANDLER.fetch_add(1, Ordering::Relaxed);
                    let answer = (handler_id, app.name.clone(), app.is_zendia);
                    external_handlers()
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .insert(handler_id, app);
                    answer
                });
                let (handler_id, application_name, is_ladybird) = match resolved {
                    Some((id, name, is_zendia)) => (Some(id), name, is_zendia),
                    None => (None, String::new(), false),
                };
                hub::connection().post_or_log(server::ExternalUrlHandlerResolved {
                    request_id,
                    handler_id,
                    application_name: Utf8String::from(application_name.as_str()),
                    is_ladybird,
                });
            });
    }

    /// The engine opens `url` with a handler it resolved.
    pub fn on_external_url_launch(&self, handler_id: u64, request_id: u64, url: String) {
        let app = external_handlers()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&handler_id)
            .cloned();
        let launched = app.is_some_and(|app| external_apps::launch(&app, &url));
        hub::connection().post_or_log(server::ExternalUrlLaunched { request_id, launched });
    }

    pub fn on_external_url_release(&self, handler_id: u64) {
        external_handlers()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&handler_id);
    }

    /// The registrable domain of `host` by the engine's public suffix list, asked once per host.
    pub(super) fn engine_base_domain(&self, host: &str) -> Option<String> {
        if let Some(known) = base_domains()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(host)
        {
            return Some(known.clone());
        }
        let reply = hub::connection()
            .send_sync(server::ZendiaSiteDataInfo {
                url: URL_URL::from_serialization(format!("https://{host}/")),
            })
            .ok()?;
        let domain = reply.base_domain.as_str().ok()?.to_string();
        if domain.is_empty() {
            return None;
        }
        base_domains()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(host.to_string(), domain.clone());
        Some(domain)
    }

    /// Sends the page the answer to a dialog the core closed (`TabSource::answer_page_dialog`).
    pub(super) fn send_dialog_answer(&self, dialog: &PageDialog, answer: &PageDialogAnswer) {
        let Ok(view_id) = self.view_id_for_tab(dialog.tab_id, "page.dialog.answer") else {
            return;
        };
        // NB: Staying on the page takes back the close that asked, so the next close asks again.
        if matches!(dialog.kind, PageDialogKind::BeforeUnload) && !answer.accepted {
            self.core.feed_tab_updated(
                dialog.tab_id,
                zendia_browser_core::tab_source::TabUpdate {
                    closing: Some(false),
                    ..Default::default()
                },
            );
        }
        send_page_dialog_answer(view_id, &dialog.kind, dialog.answer_id, answer);
    }

    /// The open colour picker's colour changed: the page's `input` event fires at once.
    pub(super) fn send_color_update(&self, tab_id: TabId, rgba: [u8; 4]) {
        let Ok(view_id) = self.view_id_for_tab(tab_id, "page.dialog.color") else {
            return;
        };
        hub::connection().post_or_log(server::ViewColorPickerUpdate {
            view_id,
            picked_color: Some(gfx_color(rgba)),
            state: Web_HTML_ColorPickerUpdateState::Update,
        });
    }
}

/// The message that answers a dialog of `kind`.
fn send_page_dialog_answer(view_id: u64, kind: &PageDialogKind, answer_id: Option<u64>, answer: &PageDialogAnswer) {
    let hub = hub::connection();
    match kind {
        PageDialogKind::Alert { .. } => hub.post_or_log(server::ViewAlertClosed { view_id }),
        PageDialogKind::Confirm { .. } => hub.post_or_log(server::ViewConfirmClosed {
            view_id,
            accepted: answer.accepted,
        }),
        PageDialogKind::Prompt { text, .. } => {
            let response = answer
                .accepted
                .then(|| Utf16String::from(answer.text.as_deref().unwrap_or(text)));
            hub.post_or_log(server::ViewPromptClosed { view_id, response })
        }
        PageDialogKind::BeforeUnload | PageDialogKind::ExternalUrl { .. } => {
            if let Some(answer_id) = answer_id {
                hub.post_or_log(server::ViewAnswer {
                    view_id,
                    answer_id,
                    answer: answer.accepted,
                });
            }
        }
        PageDialogKind::Color { .. } => hub.post_or_log(server::ViewColorPickerUpdate {
            view_id,
            picked_color: answer.accepted.then(|| answer.rgba.map(gfx_color)).flatten(),
            state: Web_HTML_ColorPickerUpdateState::Closed,
        }),
        PageDialogKind::Date { .. } => hub.post_or_log(server::ViewDatePickerClosed {
            view_id,
            picked_value: answer
                .accepted
                .then(|| answer.text.as_deref().map(Utf16String::from))
                .flatten(),
        }),
    }
}

fn gfx_color(rgba: [u8; 4]) -> Gfx_Color {
    Gfx_Color((u32::from(rgba[3]) << 24) | (u32::from(rgba[0]) << 16) | (u32::from(rgba[1]) << 8) | u32::from(rgba[2]))
}

/// `Gfx::Color` as RGBA.
pub fn rgba_of(color: Gfx_Color) -> [u8; 4] {
    [color.red(), color.green(), color.blue(), color.alpha()]
}

/// A date picker's kind from the engine's input type (`date` when unknown).
pub fn date_kind(input_type: &str) -> DateInputKind {
    DateInputKind::parse(input_type).unwrap_or(DateInputKind::Date)
}

/// The chooser's filters for an `accept` list: each kind the page named, a filter of all of them when it named
/// several, and All Files last.
fn upload_filters(filter: &Web_HTML_FileFilter) -> Vec<(String, Vec<String>)> {
    let mut named: Vec<(String, Vec<String>)> = Vec::new();
    for entry in &filter.filters {
        let (name, patterns) = match entry {
            Web_HTML_FileFilter_FilterType::FileType(kind) => {
                let (name, mime) = match kind {
                    Web_HTML_FileFilter_FileType::Audio => ("Audio Files", "audio/*"),
                    Web_HTML_FileFilter_FileType::Image => ("Image Files", "image/*"),
                    Web_HTML_FileFilter_FileType::Video => ("Video Files", "video/*"),
                };
                (name.to_string(), external_apps::glob_patterns_for_mime(mime))
            }
            Web_HTML_FileFilter_FilterType::MimeType(mime) => {
                let mime = mime.to_string_lossy();
                (mime.clone(), external_apps::glob_patterns_for_mime(&mime))
            }
            Web_HTML_FileFilter_FilterType::Extension(extension) => {
                let extension = extension.to_string_lossy();
                let extension = extension.trim_start_matches('.').to_string();
                (format!("*.{extension}"), vec![format!("*.{extension}")])
            }
        };
        let extensions: Vec<String> = patterns
            .iter()
            .filter_map(|pattern| pattern.strip_prefix("*."))
            .filter(|ext| !ext.contains(['*', '?', '[']))
            .map(str::to_string)
            .collect();
        if !extensions.is_empty() {
            named.push((name, extensions));
        }
    }
    let mut filters = Vec::new();
    if named.len() > 1 {
        let mut all: Vec<String> = Vec::new();
        for (_, extensions) in &named {
            for ext in extensions {
                if !all.contains(ext) {
                    all.push(ext.clone());
                }
            }
        }
        filters.push(("All Supported Types".to_string(), all));
    }
    filters.extend(named);
    if !filters.is_empty() {
        filters.push(("All Files".to_string(), vec!["*".to_string()]));
    }
    filters
}

/// Where uploads to each site last came from (Firefox's `browser.upload.lastDir`, kept per site).
fn upload_dirs_path() -> Option<PathBuf> {
    zendia_browser_core::settings::zendia_profile_dir().map(|dir| dir.join("upload-dirs.json"))
}

fn last_upload_dir(host: &str) -> Option<PathBuf> {
    let path = upload_dirs_path()?;
    let dirs: HashMap<String, String> = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let dir = PathBuf::from(dirs.get(host).or_else(|| dirs.get(""))?);
    dir.is_dir().then_some(dir)
}

fn remember_upload_dir(host: &str, dir: &std::path::Path) {
    let Some(path) = upload_dirs_path() else {
        return;
    };
    let mut dirs: HashMap<String, String> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let dir = dir.to_string_lossy().into_owned();
    dirs.insert(host.to_string(), dir.clone());
    dirs.insert(String::new(), dir);
    if let Ok(text) = serde_json::to_string_pretty(&dirs) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_filters_come_with_all_files() {
        let filter = Web_HTML_FileFilter {
            filters: vec![Web_HTML_FileFilter_FilterType::Extension(Utf16String::from(".pdf"))],
        };
        let filters = upload_filters(&filter);
        assert_eq!(filters[0], ("*.pdf".to_string(), vec!["pdf".to_string()]));
        assert_eq!(filters.last().unwrap().0, "All Files");
        assert!(upload_filters(&Web_HTML_FileFilter::default()).is_empty());
    }

    #[test]
    fn several_kinds_get_a_combined_filter_first() {
        let filter = Web_HTML_FileFilter {
            filters: vec![
                Web_HTML_FileFilter_FilterType::Extension(Utf16String::from(".pdf")),
                Web_HTML_FileFilter_FilterType::Extension(Utf16String::from("txt")),
            ],
        };
        let filters = upload_filters(&filter);
        assert_eq!(
            filters[0],
            (
                "All Supported Types".to_string(),
                vec!["pdf".to_string(), "txt".to_string()]
            )
        );
        assert_eq!(filters.len(), 4);
    }

    #[test]
    fn colours_pack_as_argb() {
        assert_eq!(gfx_color([0x11, 0x22, 0x33, 0xff]).0, 0xff112233);
        assert_eq!(rgba_of(Gfx_Color(0xff112233)), [0x11, 0x22, 0x33, 0xff]);
    }
}
