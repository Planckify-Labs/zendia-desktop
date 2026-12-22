/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! "Save Page As…" (`page.save`), as Firefox does it: a save dialog named after the page, then "Web Page, complete"
//! (the HTML plus a `<name>_files` folder with its images, stylesheets, scripts and icons, links rewritten to them) or,
//! when the file is named `.txt`, "Text Files" (the page's text). Named `.pdf` or `.svg`, the whole page is saved as
//! it looks, with its text and shapes: as Print makes a PDF of it, or as one drawing. The page itself serializes the document through the
//! Automation World. Its images, stylesheets, scripts and icons are downloads, so the download manager fetches them
//! into the folder (`download.add`) and lists them like every other download.

use crate::hub_adapter::HubTabAdapter;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use zendia_automation::{AutomationRequest, AutomationResponse};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::TabId;
use zendia_browser_core::stub::StubBackend;

/// A file name from a page title, as Firefox's `validateFileName` keeps it usable.
pub fn file_name_for_title(title: &str, url: &str) -> String {
    let base = if title.trim().is_empty() {
        url.split(['?', '#'])
            .next()
            .unwrap_or_default()
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("page")
            .to_string()
    } else {
        title.trim().to_string()
    };
    let cleaned: String = base
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches(['.', ' ']).chars().take(120).collect::<String>();
    if cleaned.is_empty() {
        "page".to_string()
    } else if is_windows_device(&cleaned) {
        format!("_{cleaned}")
    } else {
        cleaned
    }
}

/// Whether Windows takes the name for one of its devices, which it does whatever extension follows.
fn is_windows_device(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|port| {
            stem.strip_prefix(port)
                .is_some_and(|number| matches!(number.as_bytes(), [b'1'..=b'9']))
        })
}

/// Asks where to save `tab_id` and saves it, on a worker thread (the dialog and the fetches block).
pub fn save_page(adapter: Arc<HubTabAdapter>, core: Arc<StubBackend>, tab_id: TabId) {
    let _ = std::thread::Builder::new()
        .name("zendia-save-page".into())
        .spawn(move || {
            let message = match run(&adapter, &core, tab_id) {
                Ok(Some(name)) => format!("Saved “{name}”"),
                Ok(None) => return,
                Err(error) => {
                    eprintln!("zendia: Save Page As failed: {error}");
                    format!("Could not save the page: {error}")
                }
            };
            let _ = core.invoke(Command::ToastShow {
                message,
                action_label: None,
                action_command: None,
                timeout_ms: Some(3000),
            });
        });
}

/// Asks where to save a simplified print-ready HTML document (`Print → Simplify page` / `reader.simplify_page`).
pub fn save_simplified_page(core: Arc<StubBackend>, html: String, suggested_name: String) {
    let _ = std::thread::Builder::new()
        .name("zendia-save-simplified".into())
        .spawn(move || {
            let Some(path) = rfd::FileDialog::new()
                .set_directory(zendia_browser_core::downloads_store::default_user_downloads_dir())
                .set_file_name(&suggested_name)
                .add_filter("Simplified Web Page (HTML)", &["html", "htm"])
                .save_file()
            else {
                return;
            };
            let message = match std::fs::write(&path, html.as_bytes()) {
                Ok(()) => {
                    let name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&suggested_name)
                        .to_string();
                    let _ = core.invoke(Command::DownloadRecordFile {
                        path: path.to_string_lossy().into_owned(),
                        url: format!("file://{}", path.to_string_lossy()),
                    });
                    format!("Saved simplified page “{name}”")
                }
                Err(error) => {
                    eprintln!("zendia: Save Simplified Page failed: {error}");
                    format!("Could not save simplified page: {error}")
                }
            };
            let _ = core.invoke(Command::ToastShow {
                message,
                action_label: None,
                action_command: None,
                timeout_ms: Some(3000),
            });
        });
}

/// Lists a file that was saved here with the downloads.
pub fn record_file(core: &dyn BrowserCore, path: &Path, url: &str) {
    let _ = core.invoke(Command::DownloadRecordFile {
        path: path.to_string_lossy().into_owned(),
        url: url.to_string(),
    });
}

fn run(adapter: &HubTabAdapter, core: &StubBackend, tab_id: TabId) -> Result<Option<String>, String> {
    let (view_id, title, url) = {
        let model = core.model();
        let tab = model.tab(tab_id).ok_or("the tab is gone")?;
        (
            tab.view_id.ok_or("the page is not loaded")?,
            tab.title.clone(),
            tab.url.clone(),
        )
    };
    let suggested = format!("{}.html", file_name_for_title(&title, &url));
    let Some(path) = rfd::FileDialog::new()
        .set_directory(zendia_browser_core::downloads_store::default_user_downloads_dir())
        .set_file_name(&suggested)
        .add_filter("Web Page, complete", &["html", "htm"])
        .add_filter("Text Files", &["txt"])
        .add_filter("PDF Document", &["pdf"])
        .add_filter("SVG Drawing", &["svg"])
        .save_file()
    else {
        return Ok(None);
    };
    let is_named = |kind: &str| path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case(kind));
    if is_named("pdf") || is_named("svg") {
        let document = if is_named("pdf") {
            crate::print::page_as_pdf(adapter, core, tab_id)?
        } else {
            adapter.capture_svg(view_id, None, false)?
        };
        std::fs::write(&path, document).map_err(|error| error.to_string())?;
        record_file(core, &path, &url);
        return Ok(path.file_name().and_then(|s| s.to_str()).map(str::to_string));
    }
    let as_text = path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("txt"));
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("page").to_string();
    let files_dir = format!("{stem}_files");
    let response = adapter.eval_automation_view_sync(
        view_id,
        AutomationRequest::SerializePage {
            files_dir: files_dir.clone(),
        },
        Duration::from_secs(15),
    )?;
    let AutomationResponse::PageSerialized {
        html, text, resources, ..
    } = response
    else {
        return Err("the page did not answer".to_string());
    };
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    if as_text {
        std::fs::write(&path, text).map_err(|error| error.to_string())?;
        return Ok(Some(name));
    }
    std::fs::write(&path, html).map_err(|error| error.to_string())?;
    let parent = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let folder = parent.join(&files_dir);
    if !resources.is_empty() {
        std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    }
    for resource in resources {
        // The page wrote `files_dir/<n>-<name>`; never anything outside the folder.
        let Some(file_name) = resource.path.strip_prefix(&format!("{files_dir}/")) else {
            continue;
        };
        if file_name.contains('/') || file_name.contains("..") {
            continue;
        }
        // A stylesheet the page rewrote to point at the saved files is written as it is: it is no download.
        if let Some(content) = resource.content {
            std::fs::write(folder.join(file_name), content).map_err(|error| error.to_string())?;
            continue;
        }
        // Every download goes through the download manager.
        let _ = core.invoke(Command::DownloadAdd {
            url: resource.url,
            folder: Some(folder.to_string_lossy().into_owned()),
            filename: Some(file_name.to_string()),
            start: true,
        });
    }
    Ok(Some(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_come_from_the_title_or_the_url() {
        assert_eq!(
            file_name_for_title("Rust: a <guide>", "https://x.test/"),
            "Rust_ a _guide_"
        );
        assert_eq!(
            file_name_for_title("  ", "https://x.test/docs/intro.html?x=1"),
            "intro.html"
        );
        assert_eq!(file_name_for_title("", "https://x.test/"), "x.test");
        assert_eq!(file_name_for_title("...", "https://x.test/"), "page");
        assert_eq!(file_name_for_title("Con", "https://x.test/"), "_Con");
        assert_eq!(file_name_for_title("aux.html", "https://x.test/"), "_aux.html");
        assert_eq!(file_name_for_title("Contact", "https://x.test/"), "Contact");
        assert_eq!(file_name_for_title("COM port", "https://x.test/"), "COM port");
    }
}
