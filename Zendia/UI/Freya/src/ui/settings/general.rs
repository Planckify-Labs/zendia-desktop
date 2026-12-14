/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Settings → General: Default browser registration, Import browser data, and Language & Spell checking.

use crate::ui::core_view::use_core;
use crate::ui::kit::text_field::TextField;
use crate::ui::kit::use_interactive_feedback;
use crate::ui::kit::use_liquid_press;
use crate::ui::kit::{Icon, IconSize, Spinner};
use crate::ui::liquid_glass::Corners;
use crate::ui::settings::controls::{
    SettingsButton, SettingsCheckboxRow, SettingsDropdownRow, section_heading_with_action, settings_card,
    settings_group_section, subsection_heading,
};
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::default_browser::DefaultBrowserStatus;
use zendia_browser_core::menus::AboutUpdateStatus;
use zendia_browser_core::settings::SettingsGroupId;

#[derive(Clone, PartialEq)]
pub struct GeneralGroup;

fn set_bool(core: &crate::ui::core_view::CoreView, key: &str, value: bool) {
    core.invoke_or_log(Command::SettingsSet {
        key: key.to_string(),
        value: value.to_string(),
    });
}

/// Firefox's "Homepage and new windows" as an address: new windows and Alt+Home open it; empty is the address bar.
fn home_page_row(
    core: &crate::ui::core_view::CoreView,
    theme: &crate::ui::theme::ResolvedTheme,
    mut input: State<String>,
    saved: &str,
) -> Element {
    let well = theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color();
    let mut save = {
        let core = core.clone();
        move |raw: String| {
            core.invoke_or_log(Command::SettingsSet {
                key: "general.home_page".to_string(),
                value: raw.clone(),
            });
            input.set(zendia_browser_core::settings::normalize_home_page(&raw));
        }
    };
    let mut save_button = save.clone();
    let mut save_current = save.clone();
    let current_core = core.clone();
    let changed = input.read().trim() != saved;
    rect()
        .width(Size::fill())
        .padding(Gaps::new(0.0, 4.0, 0.0, 4.0))
        .spacing(6.0)
        .child(
            label()
                .text("Home page")
                .font_size(13.0)
                .font_weight(FontWeight::MEDIUM)
                .color(theme.color(ThemeRole::Text)),
        )
        .child(
            label()
                .text("New windows and Alt+Home open it. Leave it empty to open the address bar, as Zen does.")
                .font_size(12.0)
                .color(theme.color(ThemeRole::TextMuted)),
        )
        .child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .content(Content::Flex)
                .spacing(8.0)
                .child(
                    rect().width(Size::flex(1.0)).font_size(13.0).child(
                        TextField::new(input)
                            .placeholder("Address bar (no home page)")
                            .width(Size::fill())
                            .background(well)
                            .focus_background(well)
                            .border(theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(), 1.0)
                            .focus_border(theme.color(ThemeRole::Accent), 1.5)
                            .corner_radius(CornerRadius::new_all(8.0))
                            .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
                            .on_submit(move |raw: String| save(raw)),
                    ),
                )
                .child(
                    SettingsButton::new("Save", move |_| save_button(input.peek().clone()))
                        .primary(changed)
                        .disabled(!changed)
                        .key("home-page-save"),
                )
                .child(
                    SettingsButton::new("Use Current Page", move |_| {
                        let url = current_core
                            .model()
                            .read()
                            .active_tab()
                            .map(|tab| tab.url.clone())
                            .filter(|url| {
                                url.starts_with("http://") || url.starts_with("https://") || url.starts_with("file:")
                            });
                        if let Some(url) = url {
                            save_current(url);
                        }
                    })
                    .key("home-page-current"),
                ),
        )
        .into_element()
}

impl Component for GeneralGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut new_word = use_state(String::new);
        let mut home_input = use_state({
            let core = core.clone();
            move || core.model().read().settings.home_page.clone()
        });
        let mut home_seen = use_state({
            let core = core.clone();
            move || core.model().read().settings.home_page.clone()
        });

        let (settings, db_state, import_state, sc_state, updater_state, update_status, profile_state, drm_compiled_in) = {
            let model = core.model().read();
            (
                model.settings.clone(),
                model.default_browser.clone(),
                model.import_dialog.clone(),
                model.spellcheck.clone(),
                model.updater.clone(),
                model.about_update_status.clone(),
                model.profile_manager.clone(),
                model.drm.widevine.compiled_in,
            )
        };

        // The home page changed elsewhere (Reset section, sync): the field shows it.
        if *home_seen.peek() != settings.home_page {
            home_seen.set(settings.home_page.clone());
            home_input.set(settings.home_page.clone());
        }

        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let text_fg = theme.color(ThemeRole::Text);
        let muted_fg = theme.color(ThemeRole::TextMuted);

        let reset_core = core.clone();
        let header = section_heading_with_action(
            "General",
            Some("Default browser, profiles, application updates, importing data, and spell checking."),
            Some(
                SettingsButton::new("Reset section", move |_| {
                    reset_core.invoke_or_log(Command::SettingsResetGroup {
                        group: SettingsGroupId::General,
                    });
                })
                .into_element(),
            ),
        );

        // =============================================================================================================
        // 1. Startup & Default Browser
        // =============================================================================================================
        let (status_text, status_color, can_make_default) = match db_state.status {
            DefaultBrowserStatus::Default => (
                "Zendia is currently your default browser.",
                if is_dark {
                    Color::from_rgb(110, 231, 183)
                } else {
                    Color::from_rgb(5, 150, 105)
                },
                false,
            ),
            DefaultBrowserStatus::NotDefault => ("Zendia is not currently your default browser.", text_fg, true),
            DefaultBrowserStatus::Unavailable => (
                "Default browser registration is unavailable in this environment.",
                muted_fg,
                false,
            ),
            DefaultBrowserStatus::Unknown => ("Checking whether Zendia is your default browser…", muted_fg, false),
        };

        let make_default_core = core.clone();
        let check_default_core = core.clone();
        let always_check_core = core.clone();

        let mut db_row = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .content(Content::Flex)
            .spacing(12.0)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(Icon::new("default-browser").size(IconSize::Regular).color(status_color))
                    .child(label().text(status_text).font_size(13.0).color(status_color)),
            );
        if can_make_default {
            let busy = db_state.making_default;
            db_row = db_row.child(
                SettingsButton::new(if busy { "Setting…" } else { "Make Default…" }, move |_| {
                    make_default_core.invoke_in_background(Command::DefaultBrowserSet);
                })
                .primary(true)
                .disabled(busy)
                .icon("default-browser"),
            );
        } else if db_state.status == DefaultBrowserStatus::Unknown {
            db_row = db_row.child(SettingsButton::new("Check Now", move |_| {
                check_default_core.invoke_in_background(Command::DefaultBrowserCheck);
            }));
        }

        // Firefox's first General option (`browser.startup.page` 3 in the old Zendia): the same setting as
        // Spaces → "Continue where you left off".
        let restore_core = core.clone();
        let mut db_card_children: Vec<Element> = vec![
            SettingsCheckboxRow::new(
                "Open previous windows and tabs",
                settings.continue_where_left_off,
                move |next| set_bool(&restore_core, "spaces.continue_where_left_off", next),
            )
            .description("Start where you left off: your windows, spaces and tabs come back.")
            .into_element(),
            home_page_row(&core, &theme, home_input, &settings.home_page),
            {
                let new_tab_core = core.clone();
                SettingsDropdownRow::new(
                    "New tabs open",
                    if settings.new_tab_opens_home {
                        "home"
                    } else {
                        "address_bar"
                    },
                    vec![
                        ("address_bar".to_string(), "Address bar".to_string()),
                        ("home".to_string(), "Home page".to_string()),
                    ],
                    move |value| {
                        new_tab_core.invoke_or_log(Command::SettingsSet {
                            key: "general.new_tab_page".to_string(),
                            value,
                        });
                    },
                )
                .description(if settings.home_page.is_empty() {
                    "Set a home page first; until then new tabs open the address bar, as in Zen."
                } else {
                    "Ctrl+T and the new tab button open the address bar, or your home page."
                })
                .into_element()
            },
            db_row.into_element(),
        ];
        if let Some(err) = &db_state.last_error {
            let err_fg = if is_dark {
                Color::from_rgb(252, 165, 165)
            } else {
                Color::from_rgb(185, 28, 28)
            };
            db_card_children.push(label().text(err.clone()).font_size(12.0).color(err_fg).into_element());
        }
        db_card_children.push(
            SettingsCheckboxRow::new(
                "Always check if Zendia is your default browser",
                settings.check_default_browser,
                move |next| set_bool(&always_check_core, "default_browser.always_check", next),
            )
            .description("Ask at startup when another browser is set as the system default.")
            .into_element(),
        );

        let startup_section = settings_group_section(vec![
            subsection_heading(
                "Startup",
                Some("What Zendia opens when it starts, and whether it opens links from other applications."),
            ),
            settings_card(db_card_children),
        ]);

        // =============================================================================================================
        // 1b. Profiles
        // =============================================================================================================
        let open_profiles_core = core.clone();
        let active_profile_label = if profile_state.temporary {
            "Temporary Profile (not saved on exit)".to_string()
        } else if profile_state.active_profile_name.is_empty() {
            zendia_browser_core::profiles::DEFAULT_FIRST_PROFILE_NAME.to_string()
        } else {
            profile_state.active_profile_name.clone()
        };
        let profiles_row = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .content(Content::Flex)
            .spacing(12.0)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(2.0)
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .child(Icon::new("account").size(IconSize::Regular).role(ThemeRole::Accent))
                            .child(
                                label()
                                    .text(format!("Active profile: {active_profile_label}"))
                                    .font_size(13.0)
                                    .font_weight(FontWeight::MEDIUM)
                                    .color(text_fg),
                            ),
                    )
                    .maybe_child((!profile_state.active_profile_dir.is_empty()).then(|| {
                        label()
                            .text(profile_state.active_profile_dir.clone())
                            .font_size(11.5)
                            .color(muted_fg)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                    })),
            )
            .child(
                SettingsButton::new("Manage Profiles…", move |_| {
                    open_profiles_core.invoke_or_log(Command::ProfileManagerOpen);
                })
                .icon("account"),
            );

        let profiles_section = settings_group_section(vec![
            subsection_heading(
                "Profiles",
                Some("Keep separate tabs, spaces, bookmarks, history, passwords, and settings per profile."),
            ),
            settings_card(vec![profiles_row.into_element()]),
        ]);

        // =============================================================================================================
        // 1c. Zendia Updates (`preferences.ftl` + `zen-about.ftl`)
        // =============================================================================================================
        let whats_new_core = core.clone();
        let check_updates_core = core.clone();
        let download_update_core = core.clone();
        let restart_update_core = core.clone();
        let auto_install_core = core.clone();
        let update_notif_core = core.clone();

        let version_heading = if updater_state.current_version.is_empty() {
            format!("Version {}", env!("CARGO_PKG_VERSION"))
        } else {
            format!(
                "Version {} ({})",
                updater_state.current_version, updater_state.install_kind_label
            )
        };

        let (upd_icon, upd_text, upd_btn): (Element, String, Option<Element>) = match &update_status {
            AboutUpdateStatus::Checking => (
                Spinner::new(14.0, text_fg).into_element(),
                "Checking for updates…".to_string(),
                None,
            ),
            AboutUpdateStatus::UpToDate => (
                Icon::new("check")
                    .size(IconSize::Regular)
                    .role(ThemeRole::Success)
                    .into_element(),
                "Zendia is up to date".to_string(),
                Some(
                    SettingsButton::new("Check for updates", move |_| {
                        check_updates_core.invoke_or_log(Command::AppCheckUpdates);
                    })
                    .into_element(),
                ),
            ),
            AboutUpdateStatus::Available { version } => (
                Icon::new("update")
                    .size(IconSize::Regular)
                    .role(ThemeRole::Accent)
                    .into_element(),
                format!("Zendia {version} is available"),
                Some(
                    SettingsButton::new("Download and install", move |_| {
                        download_update_core.invoke_or_log(Command::AppDownloadUpdate);
                    })
                    .primary(true)
                    .icon("update")
                    .into_element(),
                ),
            ),
            AboutUpdateStatus::Downloading { transfer } => (
                Spinner::new(14.0, text_fg).into_element(),
                format!("Downloading update — {transfer}"),
                None,
            ),
            AboutUpdateStatus::Applying => (
                Spinner::new(14.0, text_fg).into_element(),
                "Applying update…".to_string(),
                None,
            ),
            AboutUpdateStatus::ReadyForRestart => (
                Icon::new("restart")
                    .size(IconSize::Regular)
                    .role(ThemeRole::Accent)
                    .into_element(),
                "The update is ready to install".to_string(),
                Some(
                    SettingsButton::new("Restart to update", move |_| {
                        restart_update_core.invoke_or_log(Command::AppRestartToUpdate);
                    })
                    .primary(true)
                    .icon("restart")
                    .into_element(),
                ),
            ),
            AboutUpdateStatus::Restarting => (
                Spinner::new(14.0, text_fg).into_element(),
                "Restarting…".to_string(),
                None,
            ),
            AboutUpdateStatus::Failed { message, retryable } => (
                Icon::new("warning")
                    .size(IconSize::Regular)
                    .role(ThemeRole::Warning)
                    .into_element(),
                message.clone(),
                Some(if *retryable {
                    SettingsButton::new("Try again", move |_| {
                        check_updates_core.invoke_or_log(Command::AppCheckUpdates);
                    })
                    .into_element()
                } else {
                    let url = updater_state.manual_download_url.clone();
                    let open_manual_core = core.clone();
                    SettingsButton::new("Download manually", move |_| {
                        open_manual_core.invoke_or_log(Command::TabNew {
                            url: Some(url.clone()),
                            after: None,
                            activate: true,
                        });
                    })
                    .into_element()
                }),
            ),
            AboutUpdateStatus::Blocked { message, .. } => (
                Icon::new("info")
                    .size(IconSize::Regular)
                    .role(ThemeRole::TextMuted)
                    .into_element(),
                message.clone(),
                None,
            ),
            AboutUpdateStatus::NeverChecked | AboutUpdateStatus::Hidden => (
                Icon::new("update")
                    .size(IconSize::Regular)
                    .role(ThemeRole::TextMuted)
                    .into_element(),
                "Check for the latest version of Zendia.".to_string(),
                Some(
                    SettingsButton::new("Check for updates", move |_| {
                        check_updates_core.invoke_or_log(Command::AppCheckUpdates);
                    })
                    .into_element(),
                ),
            ),
        };

        let update_header_row = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .content(Content::Flex)
            .spacing(12.0)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(3.0)
                    .child(
                        label()
                            .text(version_heading)
                            .font_size(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(text_fg),
                    )
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .child(upd_icon)
                            .child(label().text(upd_text).font_size(12.5).color(muted_fg)),
                    ),
            )
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        SettingsButton::new("What's new", move |_| {
                            whats_new_core.invoke_or_log(Command::HelpReleaseNotes);
                        })
                        .icon("whats-new"),
                    )
                    .maybe_child(upd_btn),
            );

        let mut update_card_children: Vec<Element> = vec![update_header_row.into_element()];
        if !updater_state.managed_by_os {
            update_card_children.push(
                SettingsCheckboxRow::new(
                    "Automatically install updates (recommended)",
                    settings.updates_auto_install,
                    move |next| set_bool(&auto_install_core, "updates.auto_install", next),
                )
                .description("Download updates automatically in the background; otherwise ask before downloading.")
                .into_element(),
            );
        }
        update_card_children.push(
            SettingsCheckboxRow::new(
                "Show update notification after upgrading",
                settings.updates_show_notification,
                move |next| set_bool(&update_notif_core, "updates.show_notification", next),
            )
            .description("Display a brief \"Update Complete!\" notice in the sidebar after installing a new release.")
            .into_element(),
        );

        let updates_section = settings_group_section(vec![
            subsection_heading(
                "Zendia Updates",
                Some("Keep Zendia up to date for the best performance, stability, and security."),
            ),
            settings_card(update_card_children),
        ]);

        // =============================================================================================================
        // 2. Import Browser Data
        // =============================================================================================================
        let open_import_core = core.clone();
        let pinned_folders_core = core.clone();
        let detected_summary = match import_state.sources.len() {
            0 => "Import bookmarks, browsing history, saved passwords, or spaces from another browser or file."
                .to_string(),
            1 => format!(
                "1 browser detected ({}) — import bookmarks, history, passwords, and spaces.",
                import_state.sources[0].name
            ),
            n => format!("{n} browsers detected — import bookmarks, history, passwords, and spaces."),
        };

        let import_row = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .content(Content::Flex)
            .spacing(12.0)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .child(label().text(detected_summary).font_size(13.0).color(muted_fg)),
            )
            .child(
                SettingsButton::new("Import Data…", move |_| {
                    open_import_core.invoke_or_log(Command::ImportOpen { source_key: None });
                })
                .icon("import"),
            );

        let import_section = settings_group_section(vec![
            subsection_heading(
                "Import Browser Data",
                Some("Bring your profiles from Chrome, Firefox, Zen, Arc, Brave, Edge, Opera, Vivaldi, or Dia."),
            ),
            settings_card(vec![
                import_row.into_element(),
                SettingsCheckboxRow::new(
                    "Import bookmark folders as pinned folders",
                    settings.migration_bookmarks_as_pinned_folders,
                    move |next| set_bool(&pinned_folders_core, "migration.bookmarks_as_pinned_folders", next),
                )
                .description("Also create collapsed sidebar folders for imported bookmark folders (up to 250 tabs).")
                .into_element(),
            ]),
        ]);

        // =============================================================================================================
        // 3. Language and Spell Checking
        // =============================================================================================================
        let spell_toggle_core = core.clone();
        let refresh_dict_core = core.clone();
        let add_word_core = core.clone();

        let mut spell_children: Vec<Element> = vec![
            SettingsCheckboxRow::new("Check your spelling as you type", sc_state.enabled, move |next| {
                spell_toggle_core.invoke_or_log(Command::SpellCheckSetEnabled { enabled: next });
            })
            .description(if sc_state.engine_available {
                format!(
                    "Powered by {} — underlines misspelled words in editable fields.",
                    sc_state.engine_name
                )
            } else {
                "Hunspell library was not found on this system.".to_string()
            })
            .into_element(),
        ];

        // Dictionary languages list
        let dict_header = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .content(Content::Flex)
            .spacing(8.0)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .child(
                        Icon::new("languages")
                            .size(IconSize::Regular)
                            .role(ThemeRole::TextMuted),
                    )
                    .child(
                        label()
                            .text("Dictionaries")
                            .font_size(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(text_fg),
                    ),
            )
            .child(SettingsButton::new("Refresh", move |_| {
                refresh_dict_core.invoke_or_log(Command::SpellCheckRefreshDictionaries);
            }));
        spell_children.push(dict_header.into_element());

        if sc_state.available_languages.is_empty() {
            let hint = match &sc_state.user_dictionary_dir {
                Some(dir) => format!(
                    "No Hunspell dictionaries found. Install a system package (such as hunspell-en_us) or place .dic/.aff files in {dir}."
                ),
                None => "No Hunspell dictionaries found. Install a system dictionary package such as hunspell-en_us."
                    .to_string(),
            };
            spell_children.push(label().text(hint).font_size(12.0).color(muted_fg).into_element());
        } else {
            for lang in &sc_state.available_languages {
                let code = lang.code.clone();
                let checked = sc_state
                    .active_languages
                    .iter()
                    .any(|active| active.eq_ignore_ascii_case(&code));
                let lang_core = core.clone();
                spell_children.push(
                    SettingsCheckboxRow::new(lang.display_name.clone(), checked, move |next| {
                        lang_core.invoke_or_log(Command::SpellCheckToggleLanguage {
                            language: code.clone(),
                            enabled: Some(next),
                        });
                    })
                    .description(lang.code.clone())
                    .disabled(!sc_state.enabled)
                    .into_element(),
                );
            }
        }

        // Personal dictionary (`persdict.dat`)
        let well = theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color();
        let mut word_chips = rect().width(Size::fill()).spacing(6.0);
        for chunk in sc_state.personal_words.chunks(5) {
            let mut row = rect().width(Size::fill()).direction(Direction::Horizontal).spacing(6.0);
            for word in chunk {
                let w_remove = word.clone();
                let remove_core = core.clone();
                row = row.child(PersonalWordChip {
                    word: word.clone(),
                    on_remove: EventHandler::new(move |_| {
                        remove_core.invoke_or_log(Command::SpellCheckUnlearn { word: w_remove.clone() });
                    }),
                    key: DiffKey::from(&format!("pword-{word}")),
                });
            }
            word_chips = word_chips.child(row);
        }

        let add_row = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .child(
                TextField::new(new_word)
                    .placeholder("Add word to personal dictionary")
                    .width(Size::px(240.0))
                    .background(well)
                    .focus_background(well)
                    .border(theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(), 1.0)
                    .focus_border(theme.color(ThemeRole::Accent), 1.5)
                    .corner_radius(CornerRadius::new_all(8.0))
                    .padding(Gaps::new(6.0, 10.0, 6.0, 10.0)),
            )
            .child(SettingsButton::new("Add Word", move |_| {
                let word = new_word.peek().trim().to_string();
                if !word.is_empty() {
                    add_word_core.invoke_or_log(Command::SpellCheckLearn { word });
                    new_word.set(String::new());
                }
            }));

        spell_children.push(
            rect()
                .width(Size::fill())
                .spacing(8.0)
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(6.0)
                        .child(Icon::new("spelling").size(IconSize::Regular).role(ThemeRole::TextMuted))
                        .child(
                            label()
                                .text(format!("Personal Dictionary ({})", sc_state.personal_words.len()))
                                .font_size(13.0)
                                .font_weight(FontWeight::MEDIUM)
                                .color(text_fg),
                        ),
                )
                .maybe_child((!sc_state.personal_words.is_empty()).then_some(word_chips))
                .maybe_child(sc_state.personal_words.is_empty().then(|| {
                    label()
                        .text("Words added via 'Add to Dictionary' appear here and are saved in persdict.dat.")
                        .font_size(12.0)
                        .color(muted_fg)
                }))
                .child(add_row)
                .into_element(),
        );

        let spell_section = settings_group_section(vec![
            subsection_heading(
                "Spell Checking",
                Some("Configure as-you-type spell checking, active dictionaries, and your personal dictionary."),
            ),
            settings_card(spell_children),
        ]);

        // =============================================================================================================
        // Applications: sites that open links of a scheme (navigator.registerProtocolHandler), as Firefox's list.
        // =============================================================================================================
        let handlers = core.model().read().protocol_handlers.clone();
        let mut app_children: Vec<Element> = Vec::new();
        let schemes = handlers.schemes();
        if schemes.is_empty() {
            app_children.push(
                label()
                    .width(Size::fill())
                    .text("No site opens links for you yet. A site such as a webmail can offer to open email links.")
                    .font_size(12.5)
                    .color(muted_fg)
                    .into_element(),
            );
        }
        for scheme in schemes {
            use zendia_browser_core::protocol_handlers::{SchemeAction, scheme_label};
            let selected = match handlers.action_for(&scheme) {
                SchemeAction::Ask => "ask".to_string(),
                SchemeAction::System => "system".to_string(),
                SchemeAction::Web(template) => template,
            };
            let mut options = vec![
                ("ask".to_string(), "Always ask".to_string()),
                ("system".to_string(), "Use the system\u{2019}s application".to_string()),
            ];
            for handler in handlers.handlers_for(&scheme) {
                options.push((handler.url_template.clone(), format!("Use {}", handler.name)));
            }
            let choose_core = core.clone();
            let choose_scheme = scheme.clone();
            let label_text = scheme_label(&scheme);
            let mut title = label_text.clone();
            if let Some(first) = title.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            app_children.push(
                SettingsDropdownRow::new(format!("{title} links"), selected, options, move |action: String| {
                    choose_core.invoke_or_log(Command::ProtocolHandlerSetAction {
                        scheme: choose_scheme.clone(),
                        action,
                    });
                })
                .description(format!("{scheme}: links"))
                .into_element(),
            );
            for handler in handlers.handlers_for(&scheme) {
                let remove_core = core.clone();
                let remove_scheme = scheme.clone();
                let remove_template = handler.url_template.clone();
                app_children.push(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(12.0)
                        .padding(Gaps::new(2.0, 0.0, 2.0, 12.0))
                        .child(Icon::new("open-app").size(IconSize::Regular).role(ThemeRole::TextMuted))
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .spacing(2.0)
                                .child(
                                    label()
                                        .text(handler.name.clone())
                                        .font_size(13.0)
                                        .font_weight(FontWeight::MEDIUM)
                                        .color(text_fg),
                                )
                                .child(
                                    label()
                                        .text(handler.url_template.clone())
                                        .font_size(11.5)
                                        .color(muted_fg)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                ),
                        )
                        .child(SettingsButton::new("Remove", move |_| {
                            remove_core.invoke_or_log(Command::ProtocolHandlerRemove {
                                scheme: remove_scheme.clone(),
                                url_template: remove_template.clone(),
                            });
                        }))
                        .into_element(),
                );
            }
        }
        let applications_section = settings_group_section(vec![
            subsection_heading(
                "Applications",
                Some("Sites that open links of a kind, such as email links, and what each kind of link opens with."),
            ),
            settings_card(app_children),
        ]);

        let core_drm_toggle = core.clone();
        let core_drm_learn = core.clone();
        let mut drm_children: Vec<Element> = vec![
            SettingsCheckboxRow::new(
                "Play DRM-controlled content",
                settings.drm_enabled,
                move |next: bool| {
                    core_drm_toggle.invoke_or_log(Command::DrmSetEnabled { enabled: next });
                },
            )
            .key("drm-play-content")
            .into_element(),
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(12.0)
                .padding(Gaps::new(0.0, 4.0, 0.0, 4.0))
                .child(
                    label()
                        .text(if drm_compiled_in {
                            "Allows sites to play protected audio and video using the sandboxed Widevine Content Decryption Module."
                        } else {
                            "Widevine Content Decryption Module support is not enabled in this build."
                        })
                        .width(Size::flex(1.0))
                        .font_size(12.0)
                        .color(muted_fg),
                )
                .child(
                    SettingsButton::new("Learn more", move |_| {
                        core_drm_learn.invoke_or_log(Command::DrmOpenLearnMore);
                    })
                    .icon("drm")
                    .key("drm-learn-more"),
                )
                .into_element(),
        ];
        if !drm_compiled_in {
            drm_children.push(
                label()
                    .text("Rebuild with Widevine enabled to download and run the Widevine CDM.")
                    .font_size(11.5)
                    .color(muted_fg)
                    .into_element(),
            );
        }
        let drm_section = settings_group_section(vec![
            subsection_heading("Digital Rights Management (DRM) Content", None),
            settings_card(drm_children),
        ]);

        rect()
            .width(Size::fill())
            .spacing(22.0)
            .child(header)
            .child(startup_section)
            .child(profiles_section)
            .child(updates_section)
            .child(import_section)
            .child(crate::ui::settings::languages::LanguagesTranslationsSection)
            .child(spell_section)
            .child(applications_section)
            .child(drm_section)
    }
}

#[derive(Clone, PartialEq)]
struct PersonalWordChip {
    word: String,
    on_remove: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for PersonalWordChip {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for PersonalWordChip {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let hovered = feedback.is_hovered();
        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let bg = if hovered {
            if is_dark {
                Rgba::from_rgb_alpha(255, 255, 255, 0.14).to_color()
            } else {
                Rgba::from_rgb_alpha(0, 0, 0, 0.09).to_color()
            }
        } else if is_dark {
            Rgba::from_rgb_alpha(255, 255, 255, 0.08).to_color()
        } else {
            Rgba::from_rgb_alpha(0, 0, 0, 0.05).to_color()
        };
        let on_remove = self.on_remove.clone();
        liquid.attach(
            rect()
                .child(liquid.lift(Corners::Fixed(999.0)))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(5.0)
                .padding(Gaps::new(4.0, 8.0, 4.0, 10.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(bg)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |_| on_remove.call(()))
                .child(
                    label()
                        .text(self.word.clone())
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::Text)),
                )
                .child(Icon::new("close").size(IconSize::Small).role(ThemeRole::TextMuted)),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
