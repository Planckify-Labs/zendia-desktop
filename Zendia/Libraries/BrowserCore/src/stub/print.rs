// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The print dialog (`print.rs`): it opens for a tab (`page.print`, a page's `window.print()`), the view renders the
//! page for its settings, and its Print button saves a PDF or sends it to a printer.

use super::StubBackend;
use crate::BrowserCore;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::model::TabId;
use crate::print::{
    Destination, Margins, Orientation, PAGES_PER_SHEET, PageSet, PaperSize, PrintDialog, PrintSettings, PrintStatus,
    RenderInfo, TwoSided,
};

/// Whether two settings give different sheets (so the page is rendered again).
fn lays_out_differently(a: &PrintSettings, b: &PrintSettings) -> bool {
    a.paper != b.paper
        || a.orientation != b.orientation
        || a.scale != b.scale
        || a.margins_mm() != b.margins_mm()
        || a.backgrounds != b.backgrounds
        || a.simplify != b.simplify
        || a.selection_only != b.selection_only
        || a.color != b.color
}

fn settings_for_locale() -> PrintSettings {
    PrintSettings {
        paper: PaperSize::for_locale(
            &std::env::var("LC_PAPER")
                .or_else(|_| std::env::var("LANG"))
                .unwrap_or_default(),
        ),
        ..PrintSettings::default()
    }
}

/// Where each destination's settings are kept (`<profile>/print.json`).
fn print_settings_path() -> Option<std::path::PathBuf> {
    crate::profiles::active_profile_file("print.json")
}

fn destination_key(destination: &Destination) -> String {
    match destination {
        Destination::SaveAsPdf => "pdf".to_string(),
        Destination::Printer(name) => name.clone(),
    }
}

fn read_saved() -> serde_json::Value {
    print_settings_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| serde_json::json!({}))
}

/// The settings `destination` was last printed with.
fn saved_settings(destination: &Destination) -> Option<PrintSettings> {
    let saved = read_saved();
    serde_json::from_value(saved.get("settings")?.get(destination_key(destination))?.clone()).ok()
}

/// The destination last printed to, with its settings.
fn last_saved_settings() -> Option<PrintSettings> {
    let saved = read_saved();
    let last = saved.get("last")?.as_str()?.to_string();
    let destination = if last == "pdf" {
        Destination::SaveAsPdf
    } else {
        Destination::Printer(last)
    };
    saved_settings(&destination)
}

/// Keeps `settings` as its destination's, and that destination as the last (not the page range or selection,
/// which belong to one printout).
fn save_settings(settings: &PrintSettings) {
    let Some(path) = print_settings_path() else {
        return;
    };
    let mut saved = read_saved();
    let key = destination_key(&settings.destination);
    let kept = PrintSettings {
        pages: String::new(),
        page_set: PageSet::All,
        selection_only: false,
        simplify: false,
        ..settings.clone()
    };
    if !saved.get("settings").is_some_and(serde_json::Value::is_object) {
        saved["settings"] = serde_json::json!({});
    }
    saved["settings"][&key] = serde_json::to_value(kept).unwrap_or_default();
    saved["last"] = serde_json::Value::String(key);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&path, serde_json::to_string_pretty(&saved).unwrap_or_default());
}

/// A setting the dialog changes, by its command key.
fn apply_setting(settings: &mut PrintSettings, key: &str, value: &str) -> Result<bool, String> {
    let truthy = |v: &str| matches!(v, "true" | "1" | "on" | "yes");
    // Returns whether the page must be rendered again.
    match key {
        "destination" => {
            let destination = if value.is_empty() || value == "pdf" {
                Destination::SaveAsPdf
            } else {
                Destination::Printer(value.to_string())
            };
            // NB: Each destination keeps its own settings, as Firefox keeps them per printer.
            let before = settings.clone();
            if let Some(saved) = saved_settings(&destination) {
                *settings = PrintSettings {
                    pages: before.pages.clone(),
                    page_set: before.page_set,
                    simplify: before.simplify,
                    selection_only: before.selection_only,
                    ..saved
                };
            }
            settings.destination = destination;
            Ok(lays_out_differently(&before, settings))
        }
        "copies" => {
            settings.copies = value
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=999).contains(n))
                .ok_or("copies must be 1 to 999")?;
            Ok(false)
        }
        "pages" => {
            settings.pages = value.to_string();
            Ok(false)
        }
        "page_set" => {
            settings.page_set = PageSet::ALL
                .into_iter()
                .find(|set| set.key() == value)
                .ok_or("pages are all, odd, even, current or custom")?;
            Ok(false)
        }
        "color" => {
            let before = std::mem::replace(&mut settings.color, truthy(value));
            // The engine writes the sheets in color or in gray.
            Ok(before != settings.color)
        }
        "pages_per_sheet" => {
            settings.pages_per_sheet = value
                .parse::<u32>()
                .ok()
                .filter(|n| PAGES_PER_SHEET.contains(n))
                .ok_or("pages per sheet are 1, 2, 4, 6, 9 or 16")?;
            Ok(false)
        }
        "two_sided" => {
            settings.two_sided = match value {
                "off" => TwoSided::Off,
                "long" => TwoSided::LongEdge,
                "short" => TwoSided::ShortEdge,
                _ => return Err("two-sided is off, long or short".to_string()),
            };
            Ok(false)
        }
        "margin_top" | "margin_right" | "margin_bottom" | "margin_left" => {
            let tenths = value
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|mm| (0.0..=80.0).contains(mm))
                .map(|mm| (mm * 10.0).round() as u32)
                .ok_or("a margin is 0 to 80 mm")?;
            let side = ["margin_top", "margin_right", "margin_bottom", "margin_left"]
                .iter()
                .position(|k| *k == key)
                .unwrap_or(0);
            if settings.custom_margins[side] == tenths {
                return Ok(false);
            }
            settings.custom_margins[side] = tenths;
            Ok(settings.margins == Margins::Custom)
        }
        "selection_only" => {
            settings.selection_only = truthy(value);
            Ok(true)
        }
        "headers_footers" => {
            settings.headers_footers = truthy(value);
            Ok(false)
        }
        "paper" => {
            settings.paper = PaperSize::parse(value).ok_or("unknown paper size")?;
            Ok(true)
        }
        "orientation" => {
            settings.orientation = match value {
                "landscape" => Orientation::Landscape,
                "portrait" => Orientation::Portrait,
                _ => return Err("orientation is portrait or landscape".to_string()),
            };
            Ok(true)
        }
        "margins" => {
            settings.margins = match value {
                "default" => Margins::Default,
                "minimum" => Margins::Minimum,
                "none" => Margins::None,
                "custom" => Margins::Custom,
                _ => return Err("margins are default, minimum, none or custom".to_string()),
            };
            Ok(true)
        }
        "scale" => {
            settings.scale = value
                .parse::<u32>()
                .ok()
                .filter(|n| (10..=200).contains(n))
                .ok_or("scale must be 10 to 200")?;
            Ok(true)
        }
        "backgrounds" => {
            settings.backgrounds = truthy(value);
            Ok(true)
        }
        "simplify" => {
            settings.simplify = truthy(value);
            Ok(true)
        }
        _ => Err(format!("unknown print setting {key:?}")),
    }
}

impl StubBackend {
    /// Opens the print dialog for `tab_id` (the focused tab when `None`), with the settings used last this session.
    /// The settings of a page that is saved as a PDF without the dialog: the paper that was printed on last, and
    /// nothing else that was chosen for one printout.
    pub fn settings_of_new_print(&self) -> PrintSettings {
        let last = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .print_settings
            .clone();
        PrintSettings {
            paper: last
                .or_else(last_saved_settings)
                .unwrap_or_else(settings_for_locale)
                .paper,
            ..PrintSettings::default()
        }
    }

    pub(super) fn open_print_dialog(&self, tab_id: Option<TabId>) -> CommandResult {
        let dialog = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let tab_id = tab_id
                .or(state.model.active_tab)
                .ok_or_else(|| CommandError::InvalidArgument {
                    command: "page.print".to_string(),
                    message: "no page to print".to_string(),
                })?;
            let tab = state.model.tab(tab_id).ok_or_else(|| CommandError::TargetNotFound {
                command: "page.print".to_string(),
                target: format!("tab {}", tab_id.0),
            })?;
            let (title, url) = (tab.title.clone(), tab.url.clone());
            state.print_job += 1;
            let settings = state
                .print_settings
                .clone()
                .or_else(last_saved_settings)
                .unwrap_or_else(settings_for_locale);
            let printers = state
                .model
                .print_dialog
                .as_ref()
                .map(|d| d.printers.clone())
                .unwrap_or_default();
            let dialog = PrintDialog {
                tab_id,
                job: state.print_job,
                settings,
                status: PrintStatus::Rendering,
                title,
                url,
                printers,
                pages_error: None,
                page_count: 0,
                current_page: 0,
                has_selection: false,
            };
            state.model.print_dialog = Some(dialog.clone());
            dialog
        };
        self.bus.publish(Event::PrintDialogChanged {
            dialog: Some(dialog.clone()),
        });
        self.request_view(ViewRequest::PrintRender {
            tab_id: dialog.tab_id,
            job: dialog.job,
            settings: dialog.settings.clone(),
        });
        Ok(())
    }

    /// The view rendered (or could not render) the dialog's page.
    pub fn feed_print_rendered(&self, job: u64, result: Result<RenderInfo, String>) {
        self.change_print_dialog(|dialog| {
            if dialog.job != job {
                return false;
            }
            dialog.status = match result {
                Ok(info) => {
                    dialog.page_count = info.pages;
                    dialog.current_page = info.current_page;
                    dialog.has_selection = info.has_selection;
                    if !info.has_selection {
                        dialog.settings.selection_only = false;
                    }
                    PrintStatus::Ready { sheets: info.pages }
                }
                Err(error) => PrintStatus::Failed(error),
            };
            validate_pages(dialog);
            true
        });
    }

    /// The printers the system has.
    pub fn feed_print_printers(&self, printers: Vec<String>) {
        self.change_print_dialog(|dialog| {
            if dialog.printers == printers {
                return false;
            }
            if let Destination::Printer(name) = &dialog.settings.destination
                && !printers.contains(name)
            {
                dialog.settings.destination = Destination::SaveAsPdf;
            }
            dialog.printers = printers;
            true
        });
    }

    /// The printout was saved or sent (`Ok` names where), or failed: the dialog closes, or says why.
    pub fn feed_print_finished(&self, job: u64, result: Result<Option<String>, String>) {
        let current = self
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .print_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.job == job);
        if !current {
            return;
        }
        match result {
            Ok(message) => {
                self.close_print_dialog();
                if let Some(message) = message {
                    let _ = self.invoke(Command::ToastShow {
                        message,
                        action_label: None,
                        action_command: None,
                        timeout_ms: Some(3000),
                    });
                }
            }
            // NB: The user closed the file chooser: the dialog stays as it was.
            Err(error) if error.is_empty() => {
                let sheets = self
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .print_last_sheets
                    .unwrap_or(0);
                self.change_print_dialog(|dialog| {
                    dialog.status = PrintStatus::Ready { sheets };
                    true
                });
            }
            Err(error) => {
                self.change_print_dialog(|dialog| {
                    dialog.status = PrintStatus::Failed(error);
                    true
                });
            }
        }
    }

    fn close_print_dialog(&self) {
        let closed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(dialog) = &state.model.print_dialog {
                state.print_settings = Some(dialog.settings.clone());
            }
            state.model.print_dialog.take().is_some()
        };
        if closed {
            self.bus.publish(Event::PrintDialogChanged { dialog: None });
        }
    }

    /// Changes the open dialog with `change` (which says whether it changed) and tells the views.
    fn change_print_dialog(&self, change: impl FnOnce(&mut PrintDialog) -> bool) -> Option<PrintDialog> {
        let dialog = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let dialog = state.model.print_dialog.as_mut()?;
            if !change(dialog) {
                return None;
            }
            if let PrintStatus::Ready { sheets } = dialog.status {
                state.print_last_sheets = Some(sheets);
            }
            state.model.print_dialog.clone()
        };
        self.bus.publish(Event::PrintDialogChanged { dialog: dialog.clone() });
        dialog
    }

    pub(super) fn handle_print_command(&self, command: Command) -> CommandResult {
        match command {
            Command::PrintSet { key, value } => {
                let mut error = None;
                let mut render = None;
                self.change_print_dialog(|dialog| match apply_setting(&mut dialog.settings, &key, &value) {
                    Ok(needs_render) => {
                        if needs_render {
                            dialog.job += 1;
                            dialog.status = PrintStatus::Rendering;
                            render = Some((dialog.tab_id, dialog.job, dialog.settings.clone()));
                        }
                        validate_pages(dialog);
                        true
                    }
                    Err(message) => {
                        error = Some(message);
                        false
                    }
                });
                if let Some(message) = error {
                    return Err(CommandError::InvalidArgument {
                        command: "print.set".to_string(),
                        message,
                    });
                }
                if let Some((tab_id, job, settings)) = render {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.print_job = state.print_job.max(job);
                    drop(state);
                    self.request_view(ViewRequest::PrintRender { tab_id, job, settings });
                }
                Ok(())
            }
            Command::PrintRun => {
                let mut run = None;
                self.change_print_dialog(|dialog| {
                    if !dialog.can_print() {
                        return false;
                    }
                    dialog.status = PrintStatus::Printing;
                    run = Some((
                        dialog.job,
                        dialog.settings.clone(),
                        dialog.title.clone(),
                        dialog.url.clone(),
                    ));
                    true
                });
                let Some((job, settings, title, url)) = run else {
                    return Err(CommandError::Failed("Nothing to print yet".to_string()));
                };
                save_settings(&settings);
                self.request_view(ViewRequest::PrintOutput {
                    job,
                    settings,
                    title,
                    url,
                });
                Ok(())
            }
            Command::PrintCancel => {
                self.close_print_dialog();
                Ok(())
            }
            other => Err(CommandError::BackendUnavailable(other.name().to_string())),
        }
    }
}

fn validate_pages(dialog: &mut PrintDialog) {
    dialog.pages_error = match dialog.status {
        PrintStatus::Ready { .. } => dialog
            .settings
            .chosen_pages(dialog.page_count, dialog.current_page)
            .err(),
        _ => None,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;

    fn core() -> StubBackend {
        StubBackend::new()
    }

    #[test]
    fn the_dialog_renders_again_only_for_what_changes_the_layout() {
        let core = core();
        core.open_print_dialog(None).unwrap();
        let job = core.model().print_dialog.clone().unwrap().job;
        core.feed_print_rendered(
            job,
            Ok(RenderInfo {
                pages: 4,
                ..Default::default()
            }),
        );
        assert_eq!(
            core.model().print_dialog.clone().unwrap().status,
            PrintStatus::Ready { sheets: 4 }
        );
        core.invoke(Command::PrintSet {
            key: "page_set".to_string(),
            value: "custom".to_string(),
        })
        .unwrap();
        core.invoke(Command::PrintSet {
            key: "pages".to_string(),
            value: "2-3".to_string(),
        })
        .unwrap();
        let dialog = core.model().print_dialog.clone().unwrap();
        assert_eq!(dialog.job, job, "a page range needs no new render");
        assert_eq!(dialog.chosen_sheets(), Some(2));
        core.invoke(Command::PrintSet {
            key: "pages".to_string(),
            value: "9".to_string(),
        })
        .unwrap();
        assert!(!core.model().print_dialog.clone().unwrap().can_print());
        core.invoke(Command::PrintSet {
            key: "orientation".to_string(),
            value: "landscape".to_string(),
        })
        .unwrap();
        let dialog = core.model().print_dialog.clone().unwrap();
        assert!(dialog.job > job);
        assert_eq!(dialog.status, PrintStatus::Rendering);
        // NB: The old render's answer is ignored.
        core.feed_print_rendered(
            job,
            Ok(RenderInfo {
                pages: 4,
                ..Default::default()
            }),
        );
        assert_eq!(
            core.model().print_dialog.clone().unwrap().status,
            PrintStatus::Rendering
        );
        for (value, renders_again) in [("true", false), ("false", true), ("false", false)] {
            let before = core.model().print_dialog.clone().unwrap().job;
            core.invoke(Command::PrintSet {
                key: "color".to_string(),
                value: value.to_string(),
            })
            .unwrap();
            assert_eq!(core.model().print_dialog.clone().unwrap().job > before, renders_again);
        }
        assert!(
            core.invoke(Command::PrintSet {
                key: "scale".to_string(),
                value: "5".to_string()
            })
            .is_err()
        );
    }

    #[test]
    fn printing_closes_the_dialog_and_keeps_its_settings_for_next_time() {
        let core = core();
        core.open_print_dialog(None).unwrap();
        let job = core.model().print_dialog.clone().unwrap().job;
        core.invoke(Command::PrintRun).unwrap_err();
        core.feed_print_rendered(
            job,
            Ok(RenderInfo {
                pages: 1,
                ..Default::default()
            }),
        );
        core.invoke(Command::PrintSet {
            key: "headers_footers".to_string(),
            value: "false".to_string(),
        })
        .unwrap();
        core.invoke(Command::PrintRun).unwrap();
        assert_eq!(core.model().print_dialog.clone().unwrap().status, PrintStatus::Printing);
        core.feed_print_finished(job, Ok(None));
        assert!(core.model().print_dialog.is_none());
        core.open_print_dialog(None).unwrap();
        assert!(!core.model().print_dialog.clone().unwrap().settings.headers_footers);
    }
}
