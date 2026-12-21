// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Settings -> Downloads -> Archives: testing, repairing and extracting finished archives, and their passwords.

use super::settings::{buttons_row, note, text_row};
use crate::ui::core_view::{CoreView, use_core};
use crate::ui::settings::controls::{
    SettingsButton, SettingsChoiceRow, SettingsPalette, SettingsToggleRow, settings_card, subsection_heading,
};
use crate::ui::theme::use_theme;
use freya::prelude::*;
use std::path::PathBuf;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::archives::{ArchivePrefs, ExtractInto};

fn commit(core: &CoreView, prefs: ArchivePrefs) {
    core.invoke_or_log(Command::DownloadPrefsSetArchives { prefs: Box::new(prefs) });
}

/// Where 7-Zip is: the path from Settings when it exists, else the first of `7zz`, `7z` and `7za` on `PATH`.
fn find_7zip(configured: &str) -> Option<PathBuf> {
    let configured = configured.trim();
    if !configured.is_empty() {
        let p = PathBuf::from(configured);
        return p.is_file().then_some(p);
    }
    let path = std::env::var_os("PATH")?;
    ["7zz", "7z", "7za"]
        .iter()
        .flat_map(|name| std::env::split_paths(&path).map(move |dir| dir.join(name)))
        .find(|p| p.is_file())
}

#[derive(Clone, PartialEq)]
pub(super) struct ArchivesPage;

impl Component for ArchivesPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let (prefs, saved) = {
            let model = core.model().read();
            (
                model.download_prefs.archives.clone(),
                model.download_network.archive_passwords,
            )
        };
        let mut seven_zip = use_state(String::new);
        let mut max_gb = use_state(String::new);
        let mut new_password = use_state(String::new);
        let mut synced = use_state(|| None::<ArchivePrefs>);
        if synced.peek().as_ref() != Some(&prefs) {
            synced.set(Some(prefs.clone()));
            seven_zip.set(prefs.seven_zip.clone());
            max_gb.set(if prefs.max_gb == 0 {
                String::new()
            } else {
                prefs.max_gb.to_string()
            });
        }
        let found = find_7zip(&prefs.seven_zip);

        let toggle = |title: &'static str,
                      desc: &'static str,
                      value: bool,
                      key: &'static str,
                      set: fn(&mut ArchivePrefs, bool)| {
            let (core, base) = (core.clone(), prefs.clone());
            SettingsToggleRow::new(title, value, move |v: bool| {
                let mut p = base.clone();
                set(&mut p, v);
                commit(&core, p);
            })
            .description(desc)
            .key(key)
            .into_element()
        };
        let (c_into, p_into) = (core.clone(), prefs.clone());
        let (c_save, p_save) = (core.clone(), prefs.clone());
        let (c_add, c_forget) = (core.clone(), core.clone());

        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(settings_card(vec![
                subsection_heading(
                    "Finished archives",
                    Some("ZIP, tar, gz and xz are opened by Zendia itself; 7z and RAR need 7-Zip."),
                ),
                toggle(
                    "Test every finished archive",
                    "Reads it through and checks it, so a broken download shows at once.",
                    prefs.test_after,
                    "arc-test",
                    |p, v| p.test_after = v,
                ),
                toggle(
                    "Fetch damaged parts again",
                    "When a ZIP from a web address has broken files, only their bytes are downloaded again.",
                    prefs.repair,
                    "arc-repair",
                    |p, v| p.repair = v,
                ),
                SettingsChoiceRow::new(
                    "Extract into",
                    match prefs.extract_into {
                        ExtractInto::NamedFolder => "named",
                        ExtractInto::SameFolder => "same",
                    },
                    vec![
                        ("named".to_string(), "A folder named after the archive".to_string()),
                        ("same".to_string(), "The archive's folder".to_string()),
                    ],
                    move |v: String| {
                        let mut p = p_into.clone();
                        p.extract_into = if v == "same" {
                            ExtractInto::SameFolder
                        } else {
                            ExtractInto::NamedFolder
                        };
                        commit(&c_into, p);
                    },
                )
                .key("arc-into")
                .into_element(),
                toggle(
                    "Move the archive to the Trash afterwards",
                    "Only after everything was extracted; every part of a split archive goes.",
                    prefs.delete_after,
                    "arc-delete",
                    |p, v| p.delete_after = v,
                ),
                note("Extracting automatically is a choice in When finished, and in each download's properties."),
            ]))
            .child(settings_card(vec![
                subsection_heading("Limits and 7-Zip", None),
                text_row(
                    "Largest extraction (GB)",
                    Some("Stops an archive that unpacks into far more than it should. Empty: no limit."),
                    max_gb,
                    "no limit",
                    false,
                    palette,
                ),
                text_row(
                    "7-Zip program",
                    Some(match &found {
                        Some(_) => "Leave empty to use the one found on this system.",
                        None => "7-Zip was not found: install it (7zz, 7z or 7za) or give its path.",
                    }),
                    seven_zip,
                    &found
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| {
                            if cfg!(target_os = "windows") {
                                r"C:\Program Files\7-Zip\7z.exe".into()
                            } else {
                                "/usr/bin/7z".into()
                            }
                        }),
                    false,
                    palette,
                ),
                buttons_row(vec![
                    SettingsButton::new("Save", move |_| {
                        let mut p = p_save.clone();
                        p.seven_zip = seven_zip.peek().trim().to_string();
                        p.max_gb = max_gb.peek().trim().parse().unwrap_or(0);
                        commit(&c_save, p);
                    })
                    .into_element(),
                ]),
            ]))
            .child(settings_card(vec![
                subsection_heading(
                    "Passwords",
                    Some("Tried in order on locked archives; the one that works moves to the front."),
                ),
                note(match saved {
                    0 => "No passwords saved.".to_string(),
                    1 => "1 password saved in the secret store.".to_string(),
                    n => format!("{n} passwords saved in the secret store."),
                }),
                text_row("Add a password", None, new_password, "password", true, palette),
                buttons_row(vec![
                    SettingsButton::new("Forget all", move |_| {
                        c_forget.invoke_or_log(Command::DownloadArchiveForgetPasswords);
                    })
                    .into_element(),
                    SettingsButton::new("Add", move |_| {
                        let pw = new_password.peek().clone();
                        if !pw.is_empty() {
                            c_add.invoke_or_log(Command::DownloadArchiveAddPassword { password: pw });
                            new_password.set(String::new());
                        }
                    })
                    .primary(true)
                    .into_element(),
                ]),
            ]))
            .into_element()
    }
}
