/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What is asked about before it happens, because it cannot be undone: deleting a space that has tabs, clearing history
//! and forgetting a site. The question goes to the window as [`ViewRequest::Confirm`] with the command to run.

use super::StubBackend;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::{ConfirmPrompt, Event, ViewRequest};
use crate::history::{HistoryClearRange, extract_host};
use crate::model::SpaceId;
use crate::space_routing::space_taking_tabs_of;

impl StubBackend {
    fn ask_before(&self, command: Command, title: String, body: String, accept: &str) {
        self.request_view(ViewRequest::Confirm {
            prompt: Box::new(ConfirmPrompt {
                title,
                body,
                accept: accept.to_string(),
                command,
            }),
        });
    }

    /// Deletes `space_id` (the active space without one). A space with tabs is asked about first.
    pub(super) fn handle_space_close(&self, space_id: Option<SpaceId>) -> CommandResult {
        let (space_id, name, tab_count, heir) =
            {
                let state = self.lock_state();
                let model = &state.model;
                let space_id = space_id
                    .or(model.active_space)
                    .ok_or_else(|| CommandError::TargetNotFound {
                        command: "space.close".to_string(),
                        target: "active space".to_string(),
                    })?;
                let name = model.space(space_id).map(|space| space.name.clone()).ok_or_else(|| {
                    CommandError::TargetNotFound {
                        command: "space.close".to_string(),
                        target: format!("space {}", space_id.0),
                    }
                })?;
                let tab_count = model
                    .tabs
                    .iter()
                    .filter(|tab| tab.space_id == Some(space_id) && !model.is_glance_tab(tab.id))
                    .count();
                let heir = space_taking_tabs_of(model, space_id)
                    .and_then(|heir| model.space(heir))
                    .map(|space| space.name.clone());
                (space_id, name, tab_count, heir)
            };
        let Some(heir) = heir else {
            self.show_toast("Cannot close the last space".to_string(), None, None);
            return Ok(());
        };
        let command = Command::SpaceDelete { space_id };
        if tab_count == 0 {
            return self.handle_space_or_routing_command(command);
        }
        let tabs = if tab_count == 1 {
            "Its tab moves".to_string()
        } else {
            format!("Its {tab_count} tabs move")
        };
        self.ask_before(
            command,
            format!("Delete \u{201c}{name}\u{201d}?"),
            format!("{tabs} to \u{201c}{heir}\u{201d}. The space, with its name, icon and theme, can\u{2019}t be brought back."),
            "Delete Space",
        );
        Ok(())
    }

    pub(super) fn ask_to_clear_history(&self, range: HistoryClearRange) {
        self.ask_before(
            Command::HistoryClear { range },
            "Clear history?".to_string(),
            format!("{} will be forgotten. This can\u{2019}t be undone.", range.forgets()),
            "Clear History",
        );
    }

    /// The site `host` belongs to (`news.bbc.co.uk` to `bbc.co.uk`): what its cookies and storage are kept under. A host
    /// without one, such as an IP address, stands for itself.
    fn site_of_host(&self, host: &str) -> String {
        let host = host.trim().to_ascii_lowercase();
        self.current_tab_source()
            .and_then(|source| source.base_domain(&host))
            .unwrap_or(host)
    }

    pub(super) fn ask_to_forget_site(&self, host: &str) -> CommandResult {
        let site = self.site_of_host(host);
        if site.is_empty() {
            return Err(CommandError::InvalidArgument {
                command: "history.forget_site.ask".to_string(),
                message: "no site to forget".to_string(),
            });
        }
        self.ask_before(
            Command::HistoryForgetSite { host: site.clone() },
            format!("Forget about {site}?"),
            format!(
                "Every page of {site} leaves your history, and its cookies and saved data are cleared, which may log you \
                 out. This can\u{2019}t be undone."
            ),
            "Forget Site",
        );
        Ok(())
    }

    /// Forgets the pages of the site `host` belongs to and clears what it stored.
    pub(super) fn handle_history_forget_site(&self, host: &str) -> CommandResult {
        let site = self.site_of_host(host);
        let below = format!(".{site}");
        let history = {
            let mut state = self.lock_state();
            if let Some(store) = state.history_store.as_mut() {
                store.forget_site(&site);
                state.model.history = state.history_store.as_ref().map(|s| s.entries()).unwrap_or_default();
            } else {
                state.model.history.retain(|entry| {
                    extract_host(&entry.url).is_none_or(|host| host != site && !host.ends_with(&below))
                });
            }
            Self::forget_cleared_sync_ids_locked(&mut state);
            state.model.history.clone()
        };
        self.bus.publish(Event::HistoryChanged { history });
        self.clear_data_of_site(&site)
    }

    /// Clears the cookies and stored data of `base_domain` and every host below it.
    pub(super) fn clear_data_of_site(&self, base_domain: &str) -> CommandResult {
        if let Some(source) = self.current_tab_source() {
            source.clear_site_data(base_domain)?;
        }
        let below = format!(".{base_domain}");
        let cleared: Vec<_> = self
            .lock_state()
            .model
            .site_info
            .values_mut()
            .filter(|info| info.host == base_domain || info.host.ends_with(&below))
            .map(|info| {
                info.clear_data();
                info.clone()
            })
            .collect();
        for info in cleared {
            self.bus.publish(Event::SiteDataCleared {
                origin: info.origin.clone(),
            });
            self.bus.publish(Event::SiteInfoUpdated { info });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;

    fn asked(core: &StubBackend, run: impl FnOnce(&StubBackend)) -> Option<ConfirmPrompt> {
        let events = core.subscribe();
        run(core);
        std::iter::from_fn(|| events.try_recv().ok()).find_map(|event| match event {
            Event::ViewRequested {
                request: ViewRequest::Confirm { prompt },
                ..
            } => Some(*prompt),
            _ => None,
        })
    }

    fn run(name: &str, args: &[(&str, &str)]) -> Command {
        let args: Vec<(String, String)> = args.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Command::from_name_and_args(name, &args).unwrap()
    }

    #[test]
    fn clearing_history_from_a_menu_asks_and_only_the_answer_clears() {
        let core = StubBackend::new();
        let before = core.model().history.len();
        assert!(before > 0);
        let prompt = asked(&core, |core| {
            core.invoke(run("history.clear.ask", &[("range", "all")])).unwrap();
        })
        .expect("a question");
        assert_eq!(core.model().history.len(), before);
        core.invoke(prompt.command).unwrap();
        assert!(core.model().history.is_empty());
    }

    #[test]
    fn forgetting_a_site_asks_then_forgets_its_pages_below_it_too() {
        let core = StubBackend::new();
        let url = core.model().history[0].url.clone();
        let host = extract_host(&url).unwrap();
        let prompt = asked(&core, |core| {
            core.invoke(run("history.forget_site.ask", &[("host", &host)])).unwrap();
        })
        .expect("a question");
        assert!(prompt.title.contains(&host));
        core.invoke(prompt.command).unwrap();
        assert!(
            core.model()
                .history
                .iter()
                .all(|entry| extract_host(&entry.url).as_deref() != Some(host.as_str()))
        );
    }

    #[test]
    fn deleting_a_space_with_tabs_says_where_they_go_and_that_is_where_they_go() {
        let core = StubBackend::new();
        let model = core.model();
        let space = model
            .spaces
            .iter()
            .find(|space| model.tabs.iter().any(|tab| tab.space_id == Some(space.id)))
            .unwrap()
            .clone();
        let tabs: Vec<_> = model
            .tabs
            .iter()
            .filter(|tab| tab.space_id == Some(space.id))
            .map(|tab| tab.id)
            .collect();
        let prompt = asked(&core, |core| {
            core.invoke(run("space.close", &[("space_id", &space.id.0.to_string())]))
                .unwrap();
        })
        .expect("a question");
        assert!(core.model().space(space.id).is_some());
        core.invoke(prompt.command).unwrap();
        let model = core.model();
        assert!(model.space(space.id).is_none());
        let heir = model.tab(tabs[0]).unwrap().space_id.unwrap();
        assert!(prompt.body.contains(&model.space(heir).unwrap().name));
    }
}
