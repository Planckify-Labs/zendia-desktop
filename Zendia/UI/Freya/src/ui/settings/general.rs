/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Settings → General: startup and the home page, the default browser, profiles, updates, importing, languages, spelling, and
//! what opens links and protected media.

use crate::ui::core_view::use_core;
use crate::ui::downloads::fields::WellField;
use crate::ui::kit::tile::detail_color;
use crate::ui::kit::use_interactive_feedback;
use crate::ui::kit::use_liquid_press;
use crate::ui::kit::{ControlTile, DiscTone, Icon, IconDisc, IconSize, Spinner};
use crate::ui::liquid_glass::Corners;
use crate::ui::settings::controls::{
    SettingsButton, SettingsChoiceRow, SettingsDropdownRow, SettingsToggleRow, action_row, quiet_note,
    section_heading_with_action, settings_card, settings_group_section, subsection_heading,
};
use crate::ui::settings::tiles::{SettingTile, tile_grid, use_page_width};
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::default_browser::DefaultBrowserStatus;
use zendia_browser_core::menus::AboutUpdateStatus;
use zendia_browser_core::settings::SettingsGroupId;

#[derive(Clone, PartialEq)]
pub struct GeneralGroup;

/// A spinner as large as the discs it stands in for.
fn waiting(colour: Color) -> Element {
    rect()
        .width(Size::px(36.0))
        .height(Size::px(36.0))
        .center()
        .child(Spinner::new(18.0, colour))
        .into_element()
}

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
        .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
        .spacing(8.0)
        .child(
            label()
                .text("Home page")
                .font_size(13.0)
                .font_weight(FontWeight::MEDIUM)
                .color(theme.color(ThemeRole::Text)),
        )
        .child(
            label()
                .text("New windows and Alt+Home open it. Left empty, they open the address bar.")
                .font_size(11.5)
                .color(detail_color(theme)),
        )
        .child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .content(Content::Flex)
                .spacing(8.0)
                .child(WellField::new(input, "Address bar (no home page)").on_submit(move |raw: String| save(raw)))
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
        let width = use_page_width();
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

        let text_fg = theme.color(ThemeRole::Text);
        let muted_fg = theme.color(ThemeRole::TextMuted);

        let reset_core = core.clone();
        let header = section_heading_with_action(
            "General",
            Some("What opens at startup, your profiles, updates, languages and spelling."),
            Some(
                SettingsButton::new("Reset", move |_| {
                    reset_core.invoke_or_log(Command::SettingsResetGroup {
                        group: SettingsGroupId::General,
                    });
                })
                .icon("reset")
                .into_element(),
            ),
        );

        // =============================================================================================================
        // 1. Startup & Default Browser
        // =============================================================================================================
        let (status_text, can_make_default) = match db_state.status {
            DefaultBrowserStatus::Default => ("Zendia opens links from other applications.", false),
            DefaultBrowserStatus::NotDefault => ("Another browser opens links from other applications.", true),
            DefaultBrowserStatus::Unavailable => ("It can't be set in this environment.", false),
            DefaultBrowserStatus::Unknown => ("Checking…", false),
        };

        let make_default_core = core.clone();
        let check_default_core = core.clone();
        let mut default_buttons: Vec<Element> = Vec::new();
        if can_make_default {
            let busy = db_state.making_default;
            default_buttons.push(
                SettingsButton::new(if busy { "Setting…" } else { "Make Default…" }, move |_| {
                    make_default_core.invoke_in_background(Command::DefaultBrowserSet);
                })
                .primary(true)
                .disabled(busy)
                .into_element(),
            );
        } else if db_state.status == DefaultBrowserStatus::Unknown {
            default_buttons.push(
                SettingsButton::new("Check Now", move |_| {
                    check_default_core.invoke_in_background(Command::DefaultBrowserCheck);
                })
                .into_element(),
            );
        }
        let mut default_children = vec![action_row(
            "default-browser",
            db_state.status == DefaultBrowserStatus::Default,
            "Default browser",
            Some(db_state.last_error.as_deref().unwrap_or(status_text)),
            default_buttons,
        )];
        default_children.push(
            SettingsToggleRow::new("Check at startup", settings.check_default_browser, {
                let core = core.clone();
                move |next| set_bool(&core, "default_browser.always_check", next)
            })
            .description("Ask when another browser is the system's default.")
            .into_element(),
        );

        // Firefox's first General option (`browser.startup.page` 3 in the old Zendia): the same setting as
        // Spaces → "Continue where you left off".
        let new_tab_core = core.clone();
        let startup_section = settings_group_section(vec![
            subsection_heading("Startup", None),
            SettingTile::new(
                "spaces.continue_where_left_off",
                "restart",
                "Open previous windows and tabs",
            )
            .detail("Start where you left off: your windows, spaces and tabs come back")
            .into_element(),
            settings_card(vec![
                home_page_row(&core, &theme, home_input, &settings.home_page),
                SettingsChoiceRow::new(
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
                    "Needs a home page; until then new tabs open the address bar."
                } else {
                    "What Ctrl+T and the new tab button show."
                })
                .into_element(),
            ]),
            settings_card(default_children),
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
        let profiles_section = settings_group_section(vec![
            subsection_heading("Profile", None),
            settings_card(vec![action_row(
                "account",
                false,
                &active_profile_label,
                Some(if profile_state.active_profile_dir.is_empty() {
                    "Tabs, spaces, bookmarks, history, passwords and settings of its own."
                } else {
                    &profile_state.active_profile_dir
                }),
                vec![
                    SettingsButton::new("Manage Profiles…", move |_| {
                        open_profiles_core.invoke_or_log(Command::ProfileManagerOpen);
                    })
                    .into_element(),
                ],
            )]),
        ]);

        // =============================================================================================================
        // 1c. Zendia Updates (`preferences.ftl` + `zen-about.ftl`)
        // =============================================================================================================
        let whats_new_core = core.clone();
        let check_updates_core = core.clone();
        let download_update_core = core.clone();
        let restart_update_core = core.clone();

        let version_heading = if updater_state.current_version.is_empty() {
            format!("Version {}", env!("CARGO_PKG_VERSION"))
        } else {
            format!(
                "Version {} ({})",
                updater_state.current_version, updater_state.install_kind_label
            )
        };

        let (upd_icon, upd_text, upd_btn): (Element, String, Option<Element>) = match &update_status {
            AboutUpdateStatus::Checking => (waiting(text_fg), "Checking for updates…".to_string(), None),
            AboutUpdateStatus::UpToDate => (
                IconDisc::new("check").size(36.0).on(true).into_element(),
                "Zendia is up to date".to_string(),
                Some(
                    SettingsButton::new("Check for updates", move |_| {
                        check_updates_core.invoke_or_log(Command::AppCheckUpdates);
                    })
                    .into_element(),
                ),
            ),
            AboutUpdateStatus::Available { version } => (
                IconDisc::new("update").size(36.0).tone(DiscTone::Busy).into_element(),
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
            AboutUpdateStatus::Downloading { transfer } => {
                (waiting(text_fg), format!("Downloading update — {transfer}"), None)
            }
            AboutUpdateStatus::Applying => (waiting(text_fg), "Applying update…".to_string(), None),
            AboutUpdateStatus::ReadyForRestart => (
                IconDisc::new("restart").size(36.0).tone(DiscTone::Busy).into_element(),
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
            AboutUpdateStatus::Restarting => (waiting(text_fg), "Restarting…".to_string(), None),
            AboutUpdateStatus::Failed { message, retryable } => (
                IconDisc::new("warning")
                    .size(36.0)
                    .tone(DiscTone::Danger)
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
            AboutUpdateStatus::Blocked { message, .. } => {
                (IconDisc::new("info").size(36.0).into_element(), message.clone(), None)
            }
            AboutUpdateStatus::NeverChecked | AboutUpdateStatus::Hidden => (
                IconDisc::new("update").size(36.0).into_element(),
                "Look for a new version".to_string(),
                Some(
                    SettingsButton::new("Check for updates", move |_| {
                        check_updates_core.invoke_or_log(Command::AppCheckUpdates);
                    })
                    .into_element(),
                ),
            ),
        };

        let mut update_buttons = vec![
            SettingsButton::new("What's new", move |_| {
                whats_new_core.invoke_or_log(Command::HelpReleaseNotes);
            })
            .key("whats-new")
            .into_element(),
        ];
        update_buttons.extend(upd_btn);
        let update_header = rect()
            .width(Size::fill())
            .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(12.0)
            .child(upd_icon)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(2.0)
                    .child(
                        label()
                            .text(upd_text)
                            .font_size(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(text_fg),
                    )
                    .child(label().text(version_heading).font_size(11.5).color(muted_fg)),
            )
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .children(update_buttons),
            )
            .into_element();
        let mut update_tiles: Vec<Element> = Vec::new();
        if !updater_state.managed_by_os {
            update_tiles.push(
                SettingTile::new("updates.auto_install", "update", "Install by itself")
                    .detail("Updates download in the background; off, Zendia asks first")
                    .into_element(),
            );
        }
        update_tiles.push(
            SettingTile::new("updates.show_notification", "whats-new", "Say when updated")
                .detail("A short notice in the sidebar after a new version is in")
                .into_element(),
        );
        let updates_section = settings_group_section(vec![
            subsection_heading("Updates", None),
            settings_card(vec![update_header]),
            tile_grid(width, update_tiles),
        ]);

        // =============================================================================================================
        // 2. Import Browser Data
        // =============================================================================================================
        let open_import_core = core.clone();
        let detected_summary = match import_state.sources.len() {
            0 => "Import bookmarks, browsing history, saved passwords, or spaces from another browser or file."
                .to_string(),
            1 => format!(
                "1 browser detected ({}) — import bookmarks, history, passwords, and spaces.",
                import_state.sources[0].name
            ),
            n => format!("{n} browsers detected — import bookmarks, history, passwords, and spaces."),
        };

        let import_section = settings_group_section(vec![
            subsection_heading("Import", None),
            settings_card(vec![action_row(
                "import",
                false,
                "From another browser",
                Some(&detected_summary),
                vec![
                    SettingsButton::new("Import Data…", move |_| {
                        open_import_core.invoke_or_log(Command::ImportOpen { source_key: None });
                    })
                    .into_element(),
                ],
            )]),
            SettingTile::new(
                "migration.bookmarks_as_pinned_folders",
                "folder",
                "Bookmark folders as pinned folders",
            )
            .detail("Imported bookmark folders also show in the sidebar, closed (up to 250 tabs)")
            .into_element(),
        ]);

        // =============================================================================================================
        // 3. Language and Spell Checking
        // =============================================================================================================
        let spell_toggle_core = core.clone();
        let refresh_dict_core = core.clone();
        let add_word_core = core.clone();

        let spelling = ControlTile::switch("spelling", "Check spelling as you type", sc_state.enabled)
            .detail(if sc_state.engine_available {
                format!("Words that look wrong are underlined, by {}", sc_state.engine_name)
            } else {
                "The Hunspell library was not found on this system".to_string()
            })
            .on_press({
                let enabled = !sc_state.enabled;
                move |()| {
                    spell_toggle_core.invoke_or_log(Command::SpellCheckSetEnabled { enabled });
                }
            });
        let mut spell_children: Vec<Element> = Vec::new();

        // Dictionary languages list
        spell_children.push(action_row(
            "languages",
            false,
            "Dictionaries",
            Some(&match sc_state.active_languages.len() {
                0 => "None in use".to_string(),
                count => format!("{count} in use"),
            }),
            vec![
                SettingsButton::new("Refresh", move |_| {
                    refresh_dict_core.invoke_or_log(Command::SpellCheckRefreshDictionaries);
                })
                .into_element(),
            ],
        ));

        if sc_state.available_languages.is_empty() {
            let hint = match &sc_state.user_dictionary_dir {
                Some(dir) => format!(
                    "No Hunspell dictionaries found. Install a system package (such as hunspell-en_us) or place .dic/.aff files in {dir}."
                ),
                None => "No Hunspell dictionaries found. Install a system dictionary package such as hunspell-en_us."
                    .to_string(),
            };
            spell_children.push(quiet_note(hint));
        } else {
            for lang in &sc_state.available_languages {
                let code = lang.code.clone();
                let checked = sc_state
                    .active_languages
                    .iter()
                    .any(|active| active.eq_ignore_ascii_case(&code));
                let lang_core = core.clone();
                spell_children.push(
                    SettingsToggleRow::new(lang.display_name.clone(), checked, move |next| {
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
        let mut word_chips = rect()
            .width(Size::fill())
            .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
            .spacing(6.0);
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
            .padding(Gaps::new(4.0, 8.0, 6.0, 8.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .child(WellField::new(new_word, "Add a word").on_submit({
                let core = core.clone();
                move |raw: String| {
                    let word = raw.trim().to_string();
                    if !word.is_empty() {
                        core.invoke_or_log(Command::SpellCheckLearn { word });
                        new_word.set(String::new());
                    }
                }
            }))
            .child(SettingsButton::new("Add Word", move |_| {
                let word = new_word.peek().trim().to_string();
                if !word.is_empty() {
                    add_word_core.invoke_or_log(Command::SpellCheckLearn { word });
                    new_word.set(String::new());
                }
            }));
        let words = settings_card(vec![
            action_row(
                "text-cursor",
                false,
                "Your own words",
                Some(&match sc_state.personal_words.len() {
                    0 => "Words you add from a page's menu show here.".to_string(),
                    1 => "1 word".to_string(),
                    count => format!("{count} words"),
                }),
                Vec::new(),
            ),
            if sc_state.personal_words.is_empty() {
                rect().into_element()
            } else {
                word_chips.into_element()
            },
            add_row.into_element(),
        ]);

        let spell_section = settings_group_section(vec![
            subsection_heading("Spelling", None),
            spelling.into_element(),
            settings_card(spell_children),
            words,
        ]);

        // =============================================================================================================
        // Applications: sites that open links of a scheme (navigator.registerProtocolHandler), as Firefox's list.
        // =============================================================================================================
        let handlers = core.model().read().protocol_handlers.clone();
        let mut app_children: Vec<Element> = Vec::new();
        let schemes = handlers.schemes();
        if schemes.is_empty() {
            app_children.push(quiet_note(
                "No site opens links for you yet. A site such as a webmail can offer to open email links.",
            ));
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
                app_children.push(action_row(
                    "open-app",
                    false,
                    &handler.name,
                    Some(&handler.url_template),
                    vec![
                        SettingsButton::new("Remove", move |_| {
                            remove_core.invoke_or_log(Command::ProtocolHandlerRemove {
                                scheme: remove_scheme.clone(),
                                url_template: remove_template.clone(),
                            });
                        })
                        .into_element(),
                    ],
                ));
            }
        }
        let applications_section = settings_group_section(vec![
            subsection_heading("Links that open an application", None),
            settings_card(app_children),
        ]);

        let core_drm_toggle = core.clone();
        let core_drm_learn = core.clone();
        let drm_on = settings.drm_enabled;
        let drm_section = settings_group_section(vec![
            subsection_heading("Protected media", None),
            tile_grid(
                width,
                vec![
                    ControlTile::switch("drm", "Play protected media", drm_on)
                        .detail(if drm_compiled_in {
                            "Sites play DRM audio and video with Widevine, in a sandbox"
                        } else {
                            "This build has no Widevine; rebuild with it turned on"
                        })
                        .on_press(move |()| {
                            core_drm_toggle.invoke_or_log(Command::DrmSetEnabled { enabled: !drm_on });
                        })
                        .into_element(),
                    ControlTile::new("info", "About protected media", "")
                        .detail("What Widevine is, and what it can see")
                        .on_press(move |()| {
                            core_drm_learn.invoke_or_log(Command::DrmOpenLearnMore);
                        })
                        .into_element(),
                ],
            ),
        ]);

        rect()
            .width(Size::fill())
            .spacing(24.0)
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
