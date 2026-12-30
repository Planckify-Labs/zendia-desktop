// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! HTTP logins (`http_auth.rs`): the engine's requests that wait for one, the session's logins that worked, and the
//! tab's prompt.

use super::StubBackend;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::Event;
use crate::http_auth::{self, AuthScheme, HttpAuthPrompt, HttpAuthRequest};
use crate::model::TabId;
use crate::passwords;

/// A request that waits for the user's answer to a prompt of its realm.
#[derive(Clone, Debug)]
pub(super) struct WaitingAuth {
    tab_id: TabId,
    request: HttpAuthRequest,
    realm: String,
}

/// The session's HTTP logins and the requests that wait for one.
#[derive(Default)]
pub(super) struct HttpAuthState {
    /// Logins that were given this session: (origin, realm, private, proxy) → (username, password).
    logins: std::collections::HashMap<(String, String, bool, bool), (String, String)>,
    waiting: Vec<WaitingAuth>,
    seq: u64,
}

impl StubBackend {
    /// A page's request needs an HTTP login. Returns the engine's answer when it is known at once: a login this
    /// session gave for the realm, or nothing (no challenge Zendia answers, or no tab to ask in). Otherwise the
    /// request waits for the tab's prompt, which shows unless one of its realm is already up.
    pub fn feed_http_auth(&self, tab_id: TabId, mut request: HttpAuthRequest) -> Option<String> {
        let Some((scheme, challenge)) = http_auth::pick_challenge(&request.challenge) else {
            return Some(http_auth::engine_answer(None));
        };
        let realm = challenge.realm();
        let (prompt, saved) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(page_url) = state.model.tab(tab_id).map(|tab| tab.url.clone()) else {
                return Some(http_auth::engine_answer(None));
            };
            // NB: Another site's image or script never asks for a login over this page (Firefox's
            //     `network.auth.subresource-http-auth-allow`): it only gets one given this session.
            //     Proxy authentication (HTTP 407) is for the user's configured proxy rather than a third-party site.
            if !request.proxy
                && !request.navigation
                && passwords::origin_of(&page_url).as_deref() != Some(request.origin.as_str())
            {
                request.silent = true;
            }
            let private = state.model.private_tabs.contains(&tab_id);
            let key = (request.origin.clone(), realm.clone(), private, request.proxy);
            let given = if request.retry {
                // NB: The server did not take it: it is asked for again, with what was typed.
                state.http_auth.logins.remove(&key)
            } else if let Some((username, password)) = state.http_auth.logins.get(&key).cloned() {
                let value = http_auth::authorization(
                    scheme,
                    &challenge,
                    &request.method,
                    &request.uri(),
                    &username,
                    &password,
                    &http_auth::new_cnonce(),
                );
                return Some(http_auth::engine_answer(Some(&value)));
            } else {
                None
            };
            if request.silent {
                return Some(http_auth::engine_answer(None));
            }
            let already_asked =
                state.http_auth.waiting.iter().any(|w| {
                    w.request.origin == request.origin && w.realm == realm && w.request.proxy == request.proxy
                });
            state.http_auth.waiting.push(WaitingAuth {
                tab_id,
                request: request.clone(),
                realm: realm.clone(),
            });
            if already_asked || state.model.http_auth_prompts.contains_key(&tab_id) {
                return None;
            }
            let offer_save = !private && state.effective_passwords_remember() && state.logins_runtime.key.is_some();
            let logins = if private || request.retry || !state.effective_passwords_autofill() {
                Vec::new()
            } else {
                state.logins_runtime.logins.logins.clone()
            };
            state.http_auth.seq += 1;
            let mut prompt = HttpAuthPrompt {
                tab_id,
                seq: state.http_auth.seq,
                origin: request.origin.clone(),
                realm: realm.clone(),
                scheme,
                retry: request.retry,
                username: given.as_ref().map(|(u, _)| u.clone()).unwrap_or_default(),
                password: String::new(),
                insecure: scheme == AuthScheme::Basic && request.origin.starts_with("http:"),
                offer_save,
                proxy: request.proxy,
            };
            state.model.http_auth_prompts.insert(tab_id, prompt.clone());
            drop(state);
            let base = |host: &str| self.base_domain(host);
            let saved = passwords::logins_for(&logins, &request.origin, Some(&realm), &base)
                .into_iter()
                .next()
                .map(|(login, _)| (login.username.clone(), login.password.clone()));
            if let Some((username, password)) = &saved {
                prompt.username = username.clone();
                prompt.password = password.clone();
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.model.http_auth_prompts.insert(tab_id, prompt.clone());
            }
            (prompt, saved)
        };
        let _ = saved;
        self.bus.publish(Event::HttpAuthPromptChanged {
            tab_id,
            prompt: Some(prompt),
        });
        None
    }

    /// The view's page went away (closed, crashed): its requests wait for nothing any more.
    pub fn feed_http_auth_view_gone(&self, view_id: u64, tab_id: TabId) {
        let removed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.http_auth.waiting.retain(|w| w.request.view_id != view_id);
            let still_asks = state.http_auth.waiting.iter().any(|w| w.tab_id == tab_id);
            !still_asks && state.model.http_auth_prompts.remove(&tab_id).is_some()
        };
        if removed {
            self.bus.publish(Event::HttpAuthPromptChanged { tab_id, prompt: None });
        }
    }

    pub(super) fn handle_http_auth_command(&self, command: Command) -> CommandResult {
        let Command::HttpAuthAnswer {
            tab_id,
            login,
            remember,
        } = command
        else {
            return Err(CommandError::BackendUnavailable(command.name().to_string()));
        };
        let tab_id = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let tab_id = tab_id.or(state.model.active_tab);
            match tab_id.filter(|tab| state.model.http_auth_prompts.contains_key(tab)) {
                Some(tab_id) => tab_id,
                None => {
                    return Err(CommandError::TargetNotFound {
                        command: "http_auth.answer".to_string(),
                        target: "login prompt".to_string(),
                    });
                }
            }
        };
        self.answer_http_auth(tab_id, login, remember)
    }

    /// The user signed in (`login`) or cancelled the tab's prompt: every request of its realm gets the answer, and
    /// the next realm that waits in the tab is asked.
    fn answer_http_auth(&self, tab_id: TabId, login: Option<(String, String)>, remember: bool) -> CommandResult {
        let (answers, next, save, prompt_gone) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(prompt) = state.model.http_auth_prompts.remove(&tab_id) else {
                return Ok(());
            };
            let private = state.model.private_tabs.contains(&tab_id);
            let (answered, waiting): (Vec<WaitingAuth>, Vec<WaitingAuth>) =
                std::mem::take(&mut state.http_auth.waiting).into_iter().partition(|w| {
                    w.request.origin == prompt.origin && w.realm == prompt.realm && w.request.proxy == prompt.proxy
                });
            state.http_auth.waiting = waiting;
            if let Some((username, password)) = &login {
                state.http_auth.logins.insert(
                    (prompt.origin.clone(), prompt.realm.clone(), private, prompt.proxy),
                    (username.clone(), password.clone()),
                );
            }
            let answers: Vec<(u64, u64, String)> = answered
                .iter()
                .map(|w| {
                    let value = login.as_ref().and_then(|(username, password)| {
                        let (scheme, challenge) = http_auth::pick_challenge(&w.request.challenge)?;
                        Some(http_auth::authorization(
                            scheme,
                            &challenge,
                            &w.request.method,
                            &w.request.uri(),
                            username,
                            password,
                            &http_auth::new_cnonce(),
                        ))
                    });
                    (
                        w.request.view_id,
                        w.request.answer_id,
                        http_auth::engine_answer(value.as_deref()),
                    )
                })
                .collect();
            let next = state.http_auth.waiting.iter().find(|w| w.tab_id == tab_id).cloned();
            let save = (remember && prompt.offer_save)
                .then(|| login.clone())
                .flatten()
                .map(|login| (prompt.origin.clone(), prompt.realm.clone(), login));
            (answers, next, save, true)
        };
        if let Some(source) = self.current_tab_source() {
            for (view_id, answer_id, answer) in answers {
                source.answer_http_auth(view_id, answer_id, &answer);
            }
        }
        if let Some((origin, realm, (username, password))) = save {
            let now = passwords::now_millis();
            let _ = self.change_logins(|logins| {
                match logins
                    .logins
                    .iter_mut()
                    .find(|l| l.origin == origin && l.http_realm.as_deref() == Some(&realm) && l.username == username)
                {
                    Some(existing) => {
                        if existing.password != password {
                            existing.password = password.clone();
                            existing.time_password_changed = now;
                        }
                        existing.time_last_used = now;
                        existing.times_used += 1;
                    }
                    None => {
                        let mut login = super::passwords::new_login(origin.clone(), username.clone(), password, now);
                        login.http_realm = Some(realm.clone());
                        logins.logins.push(login);
                    }
                }
            });
        }
        if prompt_gone {
            self.bus.publish(Event::HttpAuthPromptChanged { tab_id, prompt: None });
        }
        // NB: Another realm of the tab asked meanwhile: it is asked now, as a request of its own.
        if let Some(next) = next {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.http_auth.waiting.retain(|w| {
                !(w.request.view_id == next.request.view_id && w.request.answer_id == next.request.answer_id)
            });
            drop(state);
            if let Some(answer) = self.feed_http_auth(next.tab_id, next.request.clone())
                && let Some(source) = self.current_tab_source()
            {
                source.answer_http_auth(next.request.view_id, next.request.answer_id, &answer);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::commands::CommandResult;
    use crate::tab_source::TabSource;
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
        fn answer_http_auth(&self, view_id: u64, answer_id: u64, answer: &str) {
            self.0.lock().unwrap().push((view_id, answer_id, answer.to_string()));
        }
    }

    fn core() -> (StubBackend, Arc<Answers>, TabId) {
        let core = StubBackend::new();
        let answers = Arc::new(Answers::default());
        core.attach_tab_source(answers.clone());
        let tab = core.model().active_tab.expect("an active tab");
        core.feed_tab_updated(
            tab,
            crate::tab_source::TabUpdate {
                url: Some("http://intranet.test/".to_string()),
                ..Default::default()
            },
        );
        (core, answers, tab)
    }

    fn request(answer_id: u64, path: &str, retry: bool) -> HttpAuthRequest {
        HttpAuthRequest {
            view_id: 7,
            answer_id,
            url: format!("http://intranet.test{path}"),
            origin: "http://intranet.test".to_string(),
            method: "GET".to_string(),
            challenge: r#"Basic realm="Staff""#.to_string(),
            retry,
            silent: false,
            navigation: path == "/",
            proxy: false,
        }
    }

    fn sign_in(core: &StubBackend) {
        core.invoke(Command::HttpAuthAnswer {
            tab_id: None,
            login: Some(("ana".to_string(), "pw".to_string())),
            remember: false,
        })
        .unwrap();
    }

    #[test]
    fn one_prompt_answers_every_request_of_its_realm_and_later_ones_need_none() {
        let (core, answers, tab) = core();
        assert_eq!(core.feed_http_auth(tab, request(1, "/", false)), None);
        assert_eq!(core.feed_http_auth(tab, request(2, "/logo.png", false)), None);
        let prompt = core.model().http_auth_prompts[&tab].clone();
        assert_eq!(prompt.realm, "Staff");
        assert!(prompt.insecure);
        assert_eq!(
            prompt.message(),
            "http://intranet.test is requesting your username and password. The site says: \u{201c}Staff\u{201d}"
        );
        sign_in(&core);
        let sent = answers.take();
        assert_eq!(sent.len(), 2);
        assert!(
            sent.iter()
                .all(|(_, _, a)| a == r#"{"authorization":"Basic YW5hOnB3"}"#)
        );
        assert!(core.model().http_auth_prompts.is_empty());
        // NB: The rest of the session, the realm's requests are answered at once.
        assert_eq!(
            core.feed_http_auth(tab, request(3, "/style.css", false)).as_deref(),
            Some(r#"{"authorization":"Basic YW5hOnB3"}"#)
        );
    }

    #[test]
    fn a_login_the_server_refused_asks_again_with_its_username() {
        let (core, _answers, tab) = core();
        core.feed_http_auth(tab, request(1, "/", false));
        sign_in(&core);
        assert_eq!(core.feed_http_auth(tab, request(2, "/", true)), None);
        let prompt = core.model().http_auth_prompts[&tab].clone();
        assert!(prompt.retry);
        assert_eq!(prompt.username, "ana");
        assert_eq!(prompt.password, "");
        assert!(prompt.warning().unwrap().contains("not accepted"));
    }

    #[test]
    fn cancel_answers_nothing_and_unknown_schemes_answer_at_once() {
        let (core, answers, tab) = core();
        core.feed_http_auth(tab, request(1, "/", false));
        core.invoke(Command::HttpAuthAnswer {
            tab_id: Some(tab),
            login: None,
            remember: false,
        })
        .unwrap();
        assert_eq!(answers.take(), vec![(7, 1, r#"{"cancelled":true}"#.to_string())]);
        let mut negotiate = request(2, "/", false);
        negotiate.challenge = "Negotiate".to_string();
        assert_eq!(
            core.feed_http_auth(tab, negotiate).as_deref(),
            Some(r#"{"cancelled":true}"#)
        );
    }

    #[test]
    fn a_request_that_cannot_prompt_gets_the_session_login_or_nothing() {
        let (core, _answers, tab) = core();
        let mut image = request(1, "/a.png", false);
        image.silent = true;
        assert_eq!(
            core.feed_http_auth(tab, image.clone()).as_deref(),
            Some(r#"{"cancelled":true}"#)
        );
        assert!(core.model().http_auth_prompts.is_empty(), "an image never prompts");
        core.feed_http_auth(tab, request(2, "/", false));
        sign_in(&core);
        assert_eq!(
            core.feed_http_auth(tab, image).as_deref(),
            Some(r#"{"authorization":"Basic YW5hOnB3"}"#)
        );
    }

    #[test]
    fn another_sites_subresource_never_prompts() {
        let (core, _answers, tab) = core();
        core.feed_tab_updated(
            tab,
            crate::tab_source::TabUpdate {
                url: Some("https://news.example.org/".to_string()),
                ..Default::default()
            },
        );
        let mut image = request(1, "/a.png", false);
        image.origin = "http://tracker.test".to_string();
        image.url = "http://tracker.test/a.png".to_string();
        assert_eq!(
            core.feed_http_auth(tab, image).as_deref(),
            Some(r#"{"cancelled":true}"#)
        );
        assert!(core.model().http_auth_prompts.is_empty());
    }

    #[test]
    fn a_closed_page_leaves_no_prompt() {
        let (core, _answers, tab) = core();
        core.feed_http_auth(tab, request(1, "/", false));
        core.feed_http_auth_view_gone(7, tab);
        assert!(core.model().http_auth_prompts.is_empty());
    }

    #[test]
    fn proxy_auth_prompts_separately_from_origin_auth() {
        let (core, answers, tab) = core();
        let mut proxy_req = request(10, "/", false);
        proxy_req.proxy = true;
        proxy_req.challenge = r#"Basic realm="CorpProxy""#.to_string();
        assert_eq!(core.feed_http_auth(tab, proxy_req.clone()), None);
        let prompt = core.model().http_auth_prompts[&tab].clone();
        assert!(prompt.proxy);
        assert_eq!(
            prompt.message(),
            "The proxy http://intranet.test is requesting your username and password. The proxy says: \u{201c}CorpProxy\u{201d}"
        );
        sign_in(&core);
        assert_eq!(
            answers.take(),
            vec![(7, 10, r#"{"authorization":"Basic YW5hOnB3"}"#.to_string())]
        );
        // Subsequent proxy request for same realm uses cached proxy login.
        let mut proxy_req2 = proxy_req;
        proxy_req2.answer_id = 11;
        assert_eq!(
            core.feed_http_auth(tab, proxy_req2).as_deref(),
            Some(r#"{"authorization":"Basic YW5hOnB3"}"#)
        );
        // Origin 401 with same origin+realm still prompts separately (proxy credentials do not leak to origin).
        let mut origin_req = request(12, "/", false);
        origin_req.challenge = r#"Basic realm="CorpProxy""#.to_string();
        assert_eq!(core.feed_http_auth(tab, origin_req), None);
        assert!(!core.model().http_auth_prompts[&tab].proxy);
    }
}
