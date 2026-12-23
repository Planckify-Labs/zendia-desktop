/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core handlers for Settings → Search → Search Shortcuts (`crate::search_engines`).

use super::StubBackend;
use crate::address_bar::SearchEngine;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::Event;
use crate::search_engines::{
    CustomSearchEngine, duplicate_keyword_message, keyword_owner, search_engines, validate_new_engine,
};

fn invalid(command: &str, message: String) -> CommandError {
    CommandError::InvalidArgument {
        command: command.to_string(),
        message,
    }
}

impl StubBackend {
    pub(super) fn handle_search_engine_command(&self, command: Command) -> CommandResult {
        let name = command.name().to_string();
        let (settings, new_default) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let settings = &mut state.model.settings;
            match command {
                Command::SearchEngineAdd {
                    name: engine,
                    search_url,
                    keyword,
                } => {
                    validate_new_engine(settings, &engine, &search_url, &keyword).map_err(|m| invalid(&name, m))?;
                    settings.custom_search_engines.push(CustomSearchEngine {
                        name: engine.trim().to_string(),
                        search_url: search_url.trim().to_string(),
                        keyword: keyword.trim().to_string(),
                    });
                }
                Command::SearchEngineRemove { name: engine } => {
                    let builtin = search_engines(settings)
                        .into_iter()
                        .find(|entry| entry.engine.name == engine)
                        .ok_or_else(|| invalid(&name, format!("no search engine named “{engine}”")))?
                        .builtin;
                    if search_engines(settings).len() <= 1 {
                        return Err(invalid(&name, "the last search engine cannot be removed".to_string()));
                    }
                    if builtin {
                        settings.hidden_search_engines.push(engine.clone());
                    } else {
                        settings.custom_search_engines.retain(|custom| custom.name != engine);
                    }
                }
                Command::SearchEngineSetKeyword { name: engine, keyword } => {
                    if let Some(owner) = keyword_owner(settings, &keyword, &engine) {
                        return Err(invalid(&name, duplicate_keyword_message(&owner)));
                    }
                    if let Some(custom) = settings.custom_search_engines.iter_mut().find(|c| c.name == engine) {
                        custom.keyword = keyword;
                    } else if search_engines(settings).iter().any(|entry| entry.engine.name == engine) {
                        settings.search_keywords.insert(engine, keyword);
                    } else {
                        return Err(invalid(&name, format!("no search engine named “{engine}”")));
                    }
                }
                Command::SearchEnginesRestoreDefaults => {
                    settings.hidden_search_engines.clear();
                    settings.search_keywords.clear();
                }
                _ => return Ok(()),
            }
            // The default engine was removed: the first one left takes its place.
            let current = state.model.search_engine.name.clone();
            let engines = search_engines(&state.model.settings);
            let new_default = (!engines.iter().any(|entry| entry.engine.name == current))
                .then(|| engines.first().map(|entry| entry.engine.clone()))
                .flatten();
            (state.model.settings.clone(), new_default)
        };
        self.bus.publish(Event::BrowserSettingsChanged { settings });
        if let Some(engine) = new_default {
            self.choose_search_engine(engine)?;
        }
        Ok(())
    }

    /// Makes `engine` the default one, and saves that. It's saved with the engine's settings, which only know the
    /// built-in ones by themselves.
    pub(super) fn choose_search_engine(&self, engine: SearchEngine) -> CommandResult {
        self.set_search_engine(engine.clone());
        let (mut added, suggests) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let model = &state.model;
            (
                model.custom_search_engines.clone(),
                model.settings.search_suggestions_enabled,
            )
        };
        if !engine.is_builtin() {
            added.retain(|known| known.name != engine.name);
            added.push(engine.clone());
        }
        match self.current_tab_source() {
            Some(source) => source.sync_search_engine_settings(&engine, &added, suggests),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;

    #[test]
    fn add_set_keyword_remove_and_restore() {
        let core = StubBackend::new();
        core.invoke(Command::SearchEngineAdd {
            name: "Docs".to_string(),
            search_url: "https://docs.test/?q=%s".to_string(),
            keyword: "d".to_string(),
        })
        .unwrap();
        assert_eq!(core.model().settings.custom_search_engines.len(), 1);

        let err = core
            .invoke(Command::SearchEngineSetKeyword {
                name: "Google".to_string(),
                keyword: "d".to_string(),
            })
            .unwrap_err();
        assert!(err.to_string().contains("“Docs”"));

        core.invoke(Command::SearchEngineSetKeyword {
            name: "Google".to_string(),
            keyword: "g".to_string(),
        })
        .unwrap();
        assert_eq!(core.model().settings.search_keywords["Google"], "g");

        // Removing the default engine moves the default to the first engine left.
        core.invoke(Command::SettingsSetSearchEngine {
            name: "Docs".to_string(),
            search_url: "https://docs.test/?q=%s".to_string(),
        })
        .unwrap();
        core.invoke(Command::SearchEngineRemove {
            name: "Docs".to_string(),
        })
        .unwrap();
        assert_eq!(core.model().search_engine.name, "Google");

        core.invoke(Command::SearchEngineRemove {
            name: "Bing".to_string(),
        })
        .unwrap();
        assert!(
            core.model()
                .settings
                .hidden_search_engines
                .contains(&"Bing".to_string())
        );
        core.invoke(Command::SearchEnginesRestoreDefaults).unwrap();
        assert!(core.model().settings.hidden_search_engines.is_empty());
        assert!(core.model().settings.search_keywords.is_empty());
    }
}
