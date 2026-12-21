// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Settings -> Downloads -> General (duplicates, the clipboard, notifications, the taskbar, the speed limit, where a
//! file came from), Categories (file types and their folders) and When finished (what happens after a download).

use super::settings::{buttons_row, note, split_list, text_row};
use crate::ui::core_view::{CoreView, use_core};
use crate::ui::kit::StaggeredRow;
use crate::ui::settings::controls::{
    SettingsButton, SettingsChoiceRow, SettingsDropdownRow, SettingsPalette, SettingsToggleRow, settings_card,
    subsection_heading,
};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::add::GeneralPrefs;
use zendia_browser_core::downloads::categories::{Category, DuplicatePolicy};
use zendia_browser_core::downloads::finish::split_command;

fn commit(core: &CoreView, general: GeneralPrefs) {
    core.invoke_or_log(Command::DownloadPrefsSetGeneral {
        general: Box::new(general),
    });
}

#[derive(Clone, PartialEq)]
pub(super) struct GeneralPage;

impl Component for GeneralPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let (general, speed_limit) = {
            let model = core.model().read();
            (
                model.download_prefs.general.clone(),
                model.settings.global_download_speed_limit,
            )
        };
        let toggle = |title: &'static str,
                      desc: &'static str,
                      value: bool,
                      key: &'static str,
                      set: fn(&mut GeneralPrefs, bool)| {
            let (core, base) = (core.clone(), general.clone());
            SettingsToggleRow::new(title, value, move |v: bool| {
                let mut g = base.clone();
                set(&mut g, v);
                commit(&core, g);
            })
            .description(desc)
            .key(key)
            .into_element()
        };
        let (c_dup, g_dup) = (core.clone(), general.clone());
        let c_speed = core.clone();
        let speed_options: Vec<(String, String)> = [0u64, 256, 512, 1024, 2048, 5120, 10240, 51200]
            .iter()
            .map(|k| {
                (
                    k.to_string(),
                    match k {
                        0 => "Unlimited".to_string(),
                        k if *k >= 1024 => format!("{} MB/s", k / 1024),
                        k => format!("{k} KB/s"),
                    },
                )
            })
            .collect();
        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(settings_card(vec![
                subsection_heading("Adding", None),
                SettingsChoiceRow::new(
                    "When an address is already in the list",
                    match general.duplicate_policy {
                        DuplicatePolicy::Ask => "ask",
                        DuplicatePolicy::Number => "number",
                        DuplicatePolicy::ResumeExisting => "resume",
                        DuplicatePolicy::OpenExisting => "open",
                    },
                    vec![
                        ("ask".into(), "Ask".into()),
                        ("number".into(), "Add again".into()),
                        ("resume".into(), "Resume it".into()),
                        ("open".into(), "Open it".into()),
                    ],
                    move |v: String| {
                        let mut g = g_dup.clone();
                        g.duplicate_policy = match v.as_str() {
                            "number" => DuplicatePolicy::Number,
                            "resume" => DuplicatePolicy::ResumeExisting,
                            "open" => DuplicatePolicy::OpenExisting,
                            _ => DuplicatePolicy::Ask,
                        };
                        commit(&c_dup, g);
                    },
                )
                .key("gen-dup")
                .into_element(),
                toggle(
                    "Offer copied links",
                    "When you copy a link to a file of a watched type, Zendia offers to download it.",
                    general.clipboard.enabled,
                    "gen-clip",
                    |g, v| g.clipboard.enabled = v,
                ),
                {
                    let c = core.clone();
                    SettingsToggleRow::new("Click'n'Load", general.click_n_load, move |v: bool| {
                        c.invoke_or_log(Command::DownloadPrefsSetClickNLoad { enabled: v });
                    })
                    .description(
                        "Link sites can send packages to 127.0.0.1:9666; Zendia asks before adding each one to the grabber.",
                    )
                    .key("gen-cnl")
                    .into_element()
                },
                toggle(
                    "Record where files came from",
                    "Finished files remember their address and the page they came from, as other browsers do.",
                    general.mark_of_the_web,
                    "gen-motw",
                    |g, v| g.mark_of_the_web = v,
                ),
            ]))
            .child(settings_card(vec![
                subsection_heading("Notifications", None),
                toggle(
                    "Wait while full screen",
                    "Notifications that arrive while a video or the window is full screen are shown afterwards.",
                    general.hold_notifications_in_fullscreen,
                    "gen-hold",
                    |g, v| g.hold_notifications_in_fullscreen = v,
                ),
                toggle(
                    "Say when a download starts",
                    "A short message when the library is closed.",
                    general.toast_on_start,
                    "gen-toast",
                    |g, v| g.toast_on_start = v,
                ),
                toggle(
                    "Show progress on the taskbar",
                    "Docks and taskbars that support it show how far downloads are.",
                    general.taskbar_progress,
                    "gen-taskbar",
                    |g, v| g.taskbar_progress = v,
                ),
            ]))
            .child(settings_card(vec![
                subsection_heading(
                    "Speed limit",
                    Some("For every download together. Queues can also have data quotas."),
                ),
                SettingsDropdownRow::new(
                    "Download speed",
                    speed_limit
                        .map(|b| (b / 1024).to_string())
                        .unwrap_or_else(|| "0".to_string()),
                    speed_options,
                    move |v: String| {
                        let kib: u64 = v.parse().unwrap_or(0);
                        c_speed.invoke_or_log(Command::DownloadSetGlobalSpeedLimit {
                            bytes_per_sec: (kib > 0).then_some(kib * 1024),
                        });
                    },
                )
                .key("gen-speed")
                .into_element(),
            ]))
            .child(settings_card(vec![
                subsection_heading("Server locations", None),
                note("Countries of download servers come from IP Geolocation by DB-IP (db-ip.com), CC BY 4.0."),
            ]))
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct CategoriesPage;

impl Component for CategoriesPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let general = core.model().read().download_prefs.general.clone();
        let mut editing = use_state(|| None::<String>);
        let mut name = use_state(String::new);
        let mut exts = use_state(String::new);
        let mut folder = use_state(String::new);
        let mut open_editor = move |c: Category| {
            name.set(c.name.clone());
            exts.set(c.extensions.join(", "));
            folder.set(c.folder.clone().unwrap_or_default());
            editing.set(Some(c.id));
        };
        // Each row names the folder its downloads go to, sorted or set.
        let shown = general.folder_categories();
        let rows: Vec<Element> = general
            .categories
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let edit = c.clone();
                let goes_to = shown
                    .iter()
                    .find(|s| s.id == c.id)
                    .and_then(|s| s.folder.clone())
                    .map(|f| format!(" → {f}"))
                    .unwrap_or_default();
                let summary = if c.id == "other" {
                    "Everything else".to_string()
                } else {
                    let mut list = c.extensions.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
                    if c.extensions.len() > 8 {
                        list.push_str(", …");
                    }
                    list
                };
                StaggeredRow::new(i)
                    .animate_on_mount(true)
                    .key(format!("cat-{}", c.id))
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(7.0, 8.0, 7.0, 8.0))
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(10.0)
                            .child(
                                rect()
                                    .width(Size::flex(1.0))
                                    .spacing(2.0)
                                    .child(
                                        label()
                                            .text(c.name.clone())
                                            .font_size(13.0)
                                            .font_weight(FontWeight::MEDIUM)
                                            .color(theme.color(ThemeRole::Text)),
                                    )
                                    .child(
                                        label()
                                            .text(format!("{summary}{goes_to}"))
                                            .font_size(11.0)
                                            .max_lines(1)
                                            .text_overflow(TextOverflow::Ellipsis)
                                            .color(theme.color(ThemeRole::TextMuted)),
                                    ),
                            )
                            .child(SettingsButton::new("Edit", move |_| open_editor(edit.clone()))),
                    )
                    .into_element()
            })
            .collect();
        let editor_id = editing.read().clone();
        let (save_core, remove_core, base, base2) = (core.clone(), core.clone(), general.clone(), general.clone());
        let save = move |_| {
            let Some(id) = editing.peek().clone() else {
                return;
            };
            let mut g = base.clone();
            let category = Category {
                id: if id.is_empty() {
                    format!("user-{}", g.categories.len() + 1)
                } else {
                    id.clone()
                },
                name: name.peek().trim().to_string(),
                extensions: split_list(&exts.peek()),
                folder: Some(folder.peek().trim().to_string()).filter(|f| !f.is_empty()),
                built_in: g.categories.iter().any(|c| c.id == id && c.built_in),
            };
            match g.categories.iter_mut().find(|c| c.id == category.id) {
                Some(existing) => *existing = category,
                None => {
                    let at = g
                        .categories
                        .iter()
                        .position(|c| c.id == "other")
                        .unwrap_or(g.categories.len());
                    g.categories.insert(at, category);
                }
            }
            commit(&save_core, g);
            editing.set(None);
        };
        let removable = editor_id
            .as_ref()
            .is_some_and(|id| !id.is_empty() && base2.categories.iter().any(|c| &c.id == id && !c.built_in));
        let sort_core = core.clone();
        let sort_base = general.clone();
        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(settings_card(vec![
                SettingsToggleRow::new("Sort downloads into folders", general.sort_into_folders, move |v: bool| {
                    let mut g = sort_base.clone();
                    g.sort_into_folders = v;
                    commit(&sort_core, g);
                })
                .description(
                    "Each category gets a folder in the downloads folder (Video, Music, Documents, …); a playlist gets a \
                     folder of its own with its entries numbered, and galleries and torrents go to Galleries and \
                     Torrents. Off: everything goes to the downloads folder itself. Files already downloaded stay \
                     where they are.",
                )
                .key("cat-sort")
                .into_element(),
            ]))
            .child(settings_card({
                let mut v = vec![subsection_heading(
                    "Categories",
                    Some("A new download's category comes from its file type and decides its folder."),
                )];
                v.extend(rows);
                v.push(buttons_row(vec![
                    SettingsButton::new("Add category", move |_| {
                        open_editor(Category {
                            id: String::new(),
                            name: String::new(),
                            extensions: Vec::new(),
                            folder: None,
                            built_in: false,
                        })
                    })
                    .primary(true)
                    .into_element(),
                ]));
                v
            }))
            .maybe_child(editor_id.map(|id| {
                settings_card(vec![
                    subsection_heading(if id.is_empty() { "New category" } else { "Edit category" }, None),
                    text_row("Name", None, name, "Disk images", false, palette),
                    text_row(
                        "File types",
                        Some("Extensions, comma-separated."),
                        exts,
                        "iso, img",
                        false,
                        palette,
                    ),
                    text_row(
                        "Folder",
                        Some("Absolute, or inside the downloads folder (Music). Empty: a folder named after the category when downloads are sorted into folders, else the downloads folder."),
                        folder,
                        "",
                        false,
                        palette,
                    ),
                    buttons_row({
                        let mut b = Vec::new();
                        if removable {
                            let core = remove_core.clone();
                            let base = base2.clone();
                            b.push(
                                SettingsButton::new("Remove", move |_| {
                                    let mut g = base.clone();
                                    g.categories.retain(|c| c.id != id);
                                    commit(&core, g);
                                    editing.set(None);
                                })
                                .danger(true)
                                .into_element(),
                            );
                        }
                        b.push(SettingsButton::new("Cancel", move |_| editing.set(None)).into_element());
                        b.push(SettingsButton::new("Save", save).primary(true).into_element());
                        b
                    }),
                ])
            }))
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct FinishingPage;

impl Component for FinishingPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let general = core.model().read().download_prefs.general.clone();
        let f = general.finish_defaults.clone();
        let mut command = use_state(String::new);
        let mut synced = use_state(|| None::<Option<Vec<String>>>);
        if synced.peek().as_ref() != Some(&f.command) {
            synced.set(Some(f.command.clone()));
            command.set(f.command.clone().map(|c| c.join(" ")).unwrap_or_default());
        }
        let toggle = |title: &'static str,
                      desc: &'static str,
                      value: Option<bool>,
                      key: &'static str,
                      set: fn(&mut GeneralPrefs, bool)| {
            let (core, base) = (core.clone(), general.clone());
            rect()
                .width(Size::fill())
                .child(
                    SettingsToggleRow::new(title, value == Some(true), move |v: bool| {
                        let mut g = base.clone();
                        set(&mut g, v);
                        commit(&core, g);
                    })
                    .description(desc)
                    .key(key),
                )
                .into_element()
        };
        let (c_cmd, g_cmd) = (core.clone(), general.clone());
        rect().width(Size::fill()).spacing(18.0).child(settings_card(vec![
            subsection_heading("When a download finishes", Some("Each download can change these in its properties.")),
            toggle("Show a notification", "", f.notify, "fin-notify", |g, v| g.finish_defaults.notify = Some(v)),
            toggle("Play a sound", "", f.sound, "fin-sound", |g, v| g.finish_defaults.sound = Some(v)),
            toggle("Open the file", "", f.open, "fin-open", |g, v| g.finish_defaults.open = Some(v)),
            toggle("Show it in its folder", "", f.open_folder, "fin-folder", |g, v| g.finish_defaults.open_folder = Some(v)),
            toggle(
                "Add it to Media",
                "Pictures, video and music appear in the library's Media.",
                f.add_to_media,
                "fin-media",
                |g, v| g.finish_defaults.add_to_media = Some(v),
            ),
            toggle(
                "Test and extract archives",
                "Archives are checked and unpacked next to themselves.",
                f.extract,
                "fin-extract",
                |g, v| g.finish_defaults.extract = Some(v),
            ),
            text_row(
                "Run a program",
                Some("A program and its arguments, run without a shell; {file}, {folder}, {name} and {url} are filled in."),
                command,
                if cfg!(target_os = "windows") {
                    r"C:\Program Files\ClamAV\clamscan.exe {file}"
                } else {
                    "/usr/bin/clamscan {file}"
                },
                false,
                palette,
            ),
            buttons_row(vec![
                SettingsButton::new("Save program", move |_| {
                    let mut g = g_cmd.clone();
                    let cmd = split_command(&command.peek());
                    g.finish_defaults.command = (!cmd.is_empty()).then_some(cmd);
                    commit(&c_cmd, g);
                })
                .into_element(),
            ]),
            note("Programs run as you, with what you can reach; only add ones you trust."),
        ]))
    }
}
