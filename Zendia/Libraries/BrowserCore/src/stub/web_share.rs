// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Web Share (`web_share.rs`): the page's share that waits for the user, and the tab's share sheet.

use super::StubBackend;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::Event;
use crate::model::TabId;
use crate::web_share::{self, WebSharePrompt, WebShareRequest, WebShareTargetKind};

/// The shares that wait for the user, by tab (one sheet per tab).
#[derive(Default)]
pub(super) struct WebShareState {
    waiting: std::collections::HashMap<TabId, WebShareRequest>,
    seq: u64,
}

impl StubBackend {
    /// A page shares (`navigator.share`). Returns the engine's answer when it is known at once (no tab to ask in, a
    /// sheet already up in the tab, nothing that can take the share); otherwise the tab's sheet shows and the answer
    /// comes from the user.
    pub fn feed_web_share(&self, tab_id: TabId, request: WebShareRequest) -> Option<String> {
        let has_mail_app = crate::external_apps::default_app_for_scheme("mailto").is_some();
        let prompt = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.tab(tab_id).is_none() || state.model.web_share_prompts.contains_key(&tab_id) {
                // NB: The engine lets a document share once at a time; a second document of the tab waits for nothing.
                return Some(web_share::answer_error("AbortError"));
            }
            let targets = web_share::targets_for(&request, &state.model.chat_sites, has_mail_app);
            if targets.is_empty() {
                return Some(web_share::answer_error("AbortError"));
            }
            state.web_share.seq += 1;
            let prompt = WebSharePrompt {
                tab_id,
                seq: state.web_share.seq,
                origin: request.origin.clone(),
                title: request.title.clone(),
                text: request.text.clone(),
                url: request.url.clone(),
                files: request.files.clone(),
                targets,
                showing_qr: false,
            };
            state.web_share.waiting.insert(tab_id, request);
            state.model.web_share_prompts.insert(tab_id, prompt.clone());
            prompt
        };
        self.bus.publish(Event::WebSharePromptChanged {
            tab_id,
            prompt: Some(prompt),
        });
        None
    }

    /// The view's page went away (closed, crashed, another document loaded): its share has nobody to settle for.
    pub fn feed_web_share_view_gone(&self, view_id: u64, tab_id: TabId) {
        let removed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let gone = state
                .web_share
                .waiting
                .get(&tab_id)
                .is_some_and(|request| request.view_id == view_id);
            if gone {
                state.web_share.waiting.remove(&tab_id);
            }
            gone && state.model.web_share_prompts.remove(&tab_id).is_some()
        };
        if removed {
            self.bus.publish(Event::WebSharePromptChanged { tab_id, prompt: None });
        }
    }

    pub(super) fn handle_web_share_command(&self, command: Command) -> CommandResult {
        let (tab_id, target) = match command {
            Command::WebShareChoose { tab_id, target } => (tab_id, Some(target)),
            Command::WebShareCancel { tab_id } => (tab_id, None),
            other => return Err(CommandError::BackendUnavailable(other.name().to_string())),
        };
        let tab_id = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            match tab_id
                .or(state.model.active_tab)
                .filter(|tab| state.model.web_share_prompts.contains_key(tab))
            {
                Some(tab_id) => tab_id,
                None => {
                    return Err(CommandError::TargetNotFound {
                        command: if target.is_some() {
                            "webshare.choose".to_string()
                        } else {
                            "webshare.cancel".to_string()
                        },
                        target: "share sheet".to_string(),
                    });
                }
            }
        };
        let Some(target) = target else {
            self.settle_web_share(tab_id, web_share::answer_error("AbortError"));
            return Ok(());
        };
        if target == "done" {
            self.settle_web_share(tab_id, web_share::answer_shared());
            return Ok(());
        }
        let Some(kind) = WebShareTargetKind::from_id(&target) else {
            return Err(CommandError::InvalidArgument {
                command: "webshare.choose".to_string(),
                message: format!("unknown share target {target}"),
            });
        };
        let prompt = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.web_share_prompts.get(&tab_id).cloned()
        };
        let Some(prompt) = prompt else {
            return Ok(());
        };
        if !prompt.targets.iter().any(|offered| offered.kind == kind) {
            return Err(CommandError::InvalidArgument {
                command: "webshare.choose".to_string(),
                message: format!("the sheet does not offer {target}"),
            });
        }
        let text = web_share::shared_text(prompt.title.as_deref(), prompt.text.as_deref(), prompt.url.as_deref());
        match kind {
            WebShareTargetKind::Copy => {
                self.bus.publish(Event::ClipboardCopyRequested { text });
                self.show_toast(
                    if prompt.text.is_none() && prompt.url.is_some() {
                        "Link copied".to_string()
                    } else {
                        "Copied".to_string()
                    },
                    None,
                    None,
                );
                self.settle_web_share(tab_id, web_share::answer_shared());
            }
            WebShareTargetKind::Email => {
                let mailto =
                    web_share::mailto_url(prompt.title.as_deref(), prompt.text.as_deref(), prompt.url.as_deref());
                let launched = crate::external_apps::default_app_for_scheme("mailto")
                    .is_some_and(|app| crate::external_apps::launch(&app, &mailto));
                if launched {
                    self.settle_web_share(tab_id, web_share::answer_shared());
                } else {
                    self.show_toast("No email application could be opened".to_string(), None, None);
                    self.settle_web_share(tab_id, web_share::answer_error("DataError"));
                }
            }
            WebShareTargetKind::WebChat(site_id) => {
                if !prompt.files.is_empty() {
                    self.handle_webchat_attach(
                        Some(site_id.clone()),
                        prompt.files.iter().map(|file| file.path.clone()).collect(),
                        None,
                    )?;
                }
                if !text.is_empty() {
                    self.handle_webchat_drop_data(Some(site_id), Some(text), Vec::new(), None, None, None)?;
                }
                self.settle_web_share(tab_id, web_share::answer_shared());
            }
            WebShareTargetKind::QrCode => {
                let shown = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.web_share_prompts.get_mut(&tab_id).map(|prompt| {
                        prompt.showing_qr = true;
                        prompt.clone()
                    })
                };
                if let Some(prompt) = shown {
                    self.bus.publish(Event::WebSharePromptChanged {
                        tab_id,
                        prompt: Some(prompt),
                    });
                }
            }
        }
        Ok(())
    }

    /// Closes the tab's sheet and gives its page `answer`.
    fn settle_web_share(&self, tab_id: TabId, answer: String) {
        let request = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.web_share_prompts.remove(&tab_id);
            state.web_share.waiting.remove(&tab_id)
        };
        self.bus.publish(Event::WebSharePromptChanged { tab_id, prompt: None });
        if let Some(request) = request
            && let Some(source) = self.current_tab_source()
        {
            source.answer_page_request(request.view_id, request.answer_id, &answer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::StubBackend;
    use crate::BrowserCore;
    use crate::commands::{Command, CommandResult};
    use crate::model::TabId;
    use crate::tab_source::TabSource;
    use crate::web_share::WebShareRequest;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Answers(Mutex<Vec<(u64, u64, String)>>);

    impl Answers {
        fn take(&self) -> Vec<(u64, u64, String)> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    impl TabSource for Answers {
        fn new_tab(&self, _: Option<&str>, _: Option<TabId>, _: bool) -> CommandResult {
            Ok(())
        }
        fn close_tab(&self, _: TabId, _: bool) -> CommandResult {
            Ok(())
        }
        fn activate_tab(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn navigate_back(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn navigate_forward(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn reload(&self, _: TabId, _: bool) -> CommandResult {
            Ok(())
        }
        fn stop_loading(&self, _: TabId) -> CommandResult {
            Ok(())
        }
        fn load_url(&self, _: TabId, _: &str) -> CommandResult {
            Ok(())
        }
        fn answer_page_request(&self, view_id: u64, answer_id: u64, answer: &str) {
            self.0.lock().unwrap().push((view_id, answer_id, answer.to_string()));
        }
    }

    fn core_with_tab() -> (StubBackend, Arc<Answers>, TabId) {
        let core = StubBackend::new();
        let answers = Arc::new(Answers::default());
        core.attach_tab_source(answers.clone());
        let tab = core.model().active_tab.expect("an active tab");
        (core, answers, tab)
    }

    fn share(view_id: u64, answer_id: u64, json: &str) -> WebShareRequest {
        WebShareRequest::from_engine_json(view_id, answer_id, json, Vec::new()).unwrap()
    }

    #[test]
    fn copy_settles_the_share_and_closes_the_sheet() {
        let (core, answers, tab) = core_with_tab();
        let request = share(7, 1, r#"{"origin":"https://a.example","url":"https://a.example/x"}"#);
        assert_eq!(core.feed_web_share(tab, request), None);
        assert!(core.model().web_share_prompts.contains_key(&tab));
        // A second share while the sheet is up is turned away at once.
        let second = share(7, 2, r#"{"origin":"https://a.example","text":"hi"}"#);
        assert_eq!(
            core.feed_web_share(tab, second).as_deref(),
            Some(r#"{"error":"AbortError"}"#)
        );
        core.invoke(Command::WebShareChoose {
            tab_id: Some(tab),
            target: "copy".to_string(),
        })
        .unwrap();
        assert_eq!(answers.take(), vec![(7, 1, r#"{"shared":true}"#.to_string())]);
        assert!(!core.model().web_share_prompts.contains_key(&tab));
    }

    #[test]
    fn cancel_aborts_and_qr_waits_for_done() {
        let (core, answers, tab) = core_with_tab();
        core.feed_web_share(
            tab,
            share(7, 1, r#"{"origin":"https://a.example","url":"https://a.example/"}"#),
        );
        core.invoke(Command::WebShareCancel { tab_id: Some(tab) }).unwrap();
        assert_eq!(answers.take(), vec![(7, 1, r#"{"error":"AbortError"}"#.to_string())]);

        core.feed_web_share(
            tab,
            share(7, 2, r#"{"origin":"https://a.example","url":"https://a.example/"}"#),
        );
        core.invoke(Command::WebShareChoose {
            tab_id: Some(tab),
            target: "qr".to_string(),
        })
        .unwrap();
        assert!(answers.take().is_empty());
        assert!(core.model().web_share_prompts[&tab].showing_qr);
        core.invoke(Command::WebShareChoose {
            tab_id: Some(tab),
            target: "done".to_string(),
        })
        .unwrap();
        assert_eq!(answers.take(), vec![(7, 2, r#"{"shared":true}"#.to_string())]);
    }

    #[test]
    fn a_target_the_sheet_does_not_offer_is_refused_and_a_gone_page_closes_it() {
        let (core, answers, tab) = core_with_tab();
        core.feed_web_share(tab, share(7, 1, r#"{"origin":"https://a.example","text":"only text"}"#));
        assert!(
            core.invoke(Command::WebShareChoose {
                tab_id: Some(tab),
                target: "qr".to_string(),
            })
            .is_err()
        );
        core.feed_web_share_view_gone(7, tab);
        assert!(!core.model().web_share_prompts.contains_key(&tab));
        assert!(answers.take().is_empty());
    }
}
