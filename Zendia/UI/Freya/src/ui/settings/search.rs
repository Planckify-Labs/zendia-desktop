/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Settings → Search, as Firefox's Search pane has it: the default search engine (`search-engine-group`), search
//! suggestions (`search-suggestions-header-2`) and Search Shortcuts (`search-one-click-header2`): every engine's
//! keyword, adding and removing engines, and "Restore Default Search Engines".

use crate::ui::core_view::{CoreView, use_core};
use crate::ui::kit::text_field::TextField;
use crate::ui::settings::controls::{
    SettingsButton, SettingsCheckboxRow, SettingsDropdownRow, section_heading_with_action, settings_card,
    settings_group_section, subsection_heading,
};
use crate::ui::theme::{ResolvedTheme, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::{Command, CommandError};
use zendia_browser_core::search_engines::{SearchEngineEntry, search_engines};
use zendia_browser_core::settings::SettingsGroupId;

fn set_bool(core: &CoreView, key: &str, value: bool) {
    core.invoke_or_log(Command::SettingsSet {
        key: key.to_string(),
        value: value.to_string(),
    });
}

/// The message a refused command carries (Firefox's "Duplicate Keyword" text and the like).
fn refusal(error: CommandError) -> String {
    match error {
        CommandError::InvalidArgument { message, .. } => message,
        other => other.to_string(),
    }
}

fn text_input(value: State<String>, placeholder: &'static str, theme: &ResolvedTheme) -> TextField {
    let well = theme.rgba(ThemeRole::Text).with_alpha(0.06).to_color();
    TextField::new(value)
        .placeholder(placeholder)
        .background(well)
        .focus_background(well)
        .border(theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(), 1.0)
        .focus_border(theme.color(ThemeRole::Accent), 1.5)
        .corner_radius(CornerRadius::new_all(8.0))
        .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
}

#[derive(Clone, PartialEq)]
pub struct SearchGroup;

impl Component for SearchGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut new_name = use_state(String::new);
        let mut new_url = use_state(String::new);
        let mut new_keyword = use_state(String::new);
        let mut add_error = use_state(|| None::<String>);
        let (engine_name, suggestions, in_private, engines, can_restore) = {
            let model = core.model().read();
            (
                model.search_engine.name.clone(),
                model.settings.search_suggestions_enabled,
                model.settings.search_suggestions_in_private,
                search_engines(&model.settings),
                !model.settings.hidden_search_engines.is_empty() || !model.settings.search_keywords.is_empty(),
            )
        };
        let mut options: Vec<(String, String)> = engines
            .iter()
            .map(|entry| (entry.engine.name.clone(), entry.engine.name.clone()))
            .collect();
        // An engine set some other way (the onboarding, a command) stays selectable.
        if !options.iter().any(|(value, _)| *value == engine_name) {
            options.insert(0, (engine_name.clone(), engine_name.clone()));
        }

        let engine_core = core.clone();
        let suggest_core = core.clone();
        let private_core = core.clone();
        let reset_core = core.clone();
        let add_core = core.clone();
        let restore_core = core.clone();

        let shortcut_rows: Vec<Element> = engines
            .into_iter()
            .map(|entry| {
                // Keyed by name and keyword: a restore or another change shows the new keyword in the field.
                let key = format!("{}:{}", entry.engine.name, entry.keyword);
                rect()
                    .width(Size::fill())
                    .key(key)
                    .child(SearchShortcutRow { entry })
                    .into_element()
            })
            .collect();

        settings_group_section(vec![
            section_heading_with_action(
                "Search",
                Some("Choose the search engine the address bar uses and whether it suggests searches as you type."),
                Some(
                    SettingsButton::new("Reset defaults", move |_| {
                        reset_core.invoke_or_log(Command::SettingsResetGroup {
                            group: SettingsGroupId::Search,
                        });
                    })
                    .into_element(),
                ),
            ),
            subsection_heading("Default search engine", None),
            settings_card(vec![
                SettingsDropdownRow::new("Default search engine", engine_name, options, move |value: String| {
                    // Built-in or added: the engine's own URL becomes the default.
                    let engine = search_engines(&engine_core.model().peek().settings)
                        .into_iter()
                        .find(|entry| entry.engine.name == value);
                    if let Some(entry) = engine {
                        engine_core.invoke_or_log(Command::SettingsSetSearchEngine {
                            name: entry.engine.name,
                            search_url: entry.engine.search_url,
                        });
                    }
                })
                .description("Used when you type something that is not an address.")
                .key("search-default-engine")
                .into_element(),
            ]),
            subsection_heading("Search engine suggestions", None),
            settings_card(vec![
                SettingsCheckboxRow::new("Show search suggestions", suggestions, move |next: bool| {
                    set_bool(&suggest_core, "search.suggestions_enabled", next)
                })
                .description("Suggestions from your search engine while you type in the address bar.")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Search suggestions in private windows",
                    in_private,
                    move |next: bool| set_bool(&private_core, "search.suggestions_in_private", next),
                )
                .description("Also suggest searches while you type in private windows.")
                .indent(true)
                .disabled(!suggestions)
                .into_element(),
            ]),
            subsection_heading(
                "Search Shortcuts",
                Some(
                    "Type a keyword and your search in the address bar (“@wikipedia rust”) to search with that engine.",
                ),
            ),
            settings_card(shortcut_rows),
            settings_card(vec![
                label()
                    .text("Add Search Engine")
                    .font_size(13.0)
                    .color(theme.color(ThemeRole::Text))
                    .into_element(),
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(text_input(new_name, "Name", &theme).width(Size::flex(1.0)))
                    .child(
                        text_input(new_url, "Web address with %s for the search terms", &theme).width(Size::flex(2.0)),
                    )
                    .child(text_input(new_keyword, "Keyword", &theme).width(Size::px(120.0)))
                    .child(SettingsButton::new("Add", move |_| {
                        let result = add_core.invoke(Command::SearchEngineAdd {
                            name: new_name.peek().clone(),
                            search_url: new_url.peek().clone(),
                            keyword: new_keyword.peek().clone(),
                        });
                        match result {
                            Ok(()) => {
                                new_name.set(String::new());
                                new_url.set(String::new());
                                new_keyword.set(String::new());
                                add_error.set(None);
                            }
                            Err(error) => add_error.set(Some(refusal(error))),
                        }
                    }))
                    .into_element(),
                label()
                    .text(add_error.read().clone().unwrap_or_default())
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::Danger))
                    .into_element(),
                rect()
                    .direction(Direction::Horizontal)
                    .child(
                        SettingsButton::new("Restore Default Search Engines", move |_| {
                            restore_core.invoke_or_log(Command::SearchEnginesRestoreDefaults);
                        })
                        .disabled(!can_restore),
                    )
                    .into_element(),
            ]),
        ])
    }
}

/// One engine of "Search Shortcuts": its name, its keyword (Enter saves it) and Remove.
#[derive(Clone, PartialEq)]
struct SearchShortcutRow {
    entry: SearchEngineEntry,
}

impl Component for SearchShortcutRow {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let keyword = use_state(|| self.entry.keyword.clone());
        let mut error = use_state(|| None::<String>);
        let name = self.entry.engine.name.clone();
        let keyword_core = core.clone();
        let remove_core = core.clone();
        let keyword_name = name.clone();
        let remove_name = name.clone();
        rect()
            .width(Size::fill())
            .spacing(4.0)
            .padding(Gaps::new(3.0, 0.0, 3.0, 0.0))
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text(name)
                            .font_size(13.0)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(text_input(keyword, "Keyword", &theme).width(Size::px(160.0)).on_submit(
                        move |value: String| match keyword_core.invoke(Command::SearchEngineSetKeyword {
                            name: keyword_name.clone(),
                            keyword: value,
                        }) {
                            Ok(()) => error.set(None),
                            Err(refused) => error.set(Some(refusal(refused))),
                        },
                    ))
                    .child(SettingsButton::new("Remove", move |_| {
                        if let Err(refused) = remove_core.invoke(Command::SearchEngineRemove {
                            name: remove_name.clone(),
                        }) {
                            error.set(Some(refusal(refused)));
                        }
                    })),
            )
            .maybe_child(error.read().clone().map(|message| {
                label()
                    .text(message)
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::Danger))
            }))
    }
}
