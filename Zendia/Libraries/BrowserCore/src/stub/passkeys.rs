// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The passkey prompt (`passkeys.rs`): the engine's WebAuthn requests become a tab's prompt, and the user's answers
//! go back to the engine.

use super::StubBackend;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::Event;
use crate::model::TabId;
use crate::passkeys::{PasskeyEngineAnswer, PasskeyPrompt, PasskeyPromptAction, PasskeyStep, PhonePromptState};

impl StubBackend {
    /// The engine asks something of the user, or tells them something, in a tab's ceremony. The step takes the place
    /// of the one the tab shows; one the user did not answer is answered with nothing, as when they leave it.
    /// Returns `false` when `tab_id` is no tab (the caller answers the engine with nothing).
    pub fn feed_passkey_step(&self, tab_id: TabId, view_id: u64, rp_id: String, step: PasskeyStep) -> bool {
        let (prompt, replaced) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.tab(tab_id).is_none() {
                return false;
            }
            state.passkey_seq += 1;
            let prompt = PasskeyPrompt {
                tab_id,
                view_id,
                rp_id,
                step,
                seq: state.passkey_seq,
                open: true,
                waiting: false,
            };
            let replaced = state.model.passkey_prompts.insert(tab_id, prompt.clone());
            (prompt, replaced)
        };
        if let Some(replaced) = replaced {
            self.send_passkey_answer(&replaced, replaced.unanswered());
        }
        self.bus.publish(Event::PasskeyPromptChanged {
            tab_id,
            prompt: Some(prompt),
        });
        true
    }

    /// The engine listed the passkeys it keeps.
    pub fn feed_stored_passkeys(&self, passkeys: crate::passkeys::StoredPasskeys) {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .stored_passkeys = Some(passkeys.clone());
        self.bus.publish(Event::StoredPasskeysChanged { passkeys });
    }

    /// A phone took the QR code of the tab's security key prompt, or Bluetooth keeps it from doing so.
    pub fn feed_passkey_phone_state(&self, tab_id: TabId, phone_state: PhonePromptState) {
        let prompt = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(prompt) = state.model.passkey_prompts.get_mut(&tab_id) else {
                return;
            };
            let PasskeyStep::SecurityKey { phone, .. } = &mut prompt.step else {
                return;
            };
            if *phone == phone_state {
                return;
            }
            *phone = phone_state;
            prompt.clone()
        };
        self.bus.publish(Event::PasskeyPromptChanged {
            tab_id,
            prompt: Some(prompt),
        });
    }

    /// The engine takes away what the tab's prompt asks (the ceremony moved on, or ended). A message stays. A step
    /// the user did not answer gets no answer; the prompt waits, because the next step is often on its way and then
    /// takes its place. Returns the step's number for [`Self::feed_passkey_dismiss_expired`], or `None` when there is
    /// nothing to take away.
    pub fn feed_passkey_dismissed(&self, tab_id: TabId) -> Option<u64> {
        let (prompt, unanswered) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let prompt = state.model.passkey_prompts.get_mut(&tab_id)?;
            if prompt.is_message() {
                return None;
            }
            // NB: The engine took the security key prompt's answer away itself; it waits for no cancel.
            let unanswered = match prompt.unanswered() {
                Some(PasskeyEngineAnswer::CancelSecurityKey { .. }) | None => None,
                answer => answer,
            };
            prompt.waiting = true;
            (prompt.clone(), unanswered)
        };
        self.send_passkey_answer(&prompt, unanswered);
        let seq = prompt.seq;
        self.bus.publish(Event::PasskeyPromptChanged {
            tab_id,
            prompt: Some(prompt),
        });
        Some(seq)
    }

    /// A dismissed step that no other step replaced goes.
    pub fn feed_passkey_dismiss_expired(&self, tab_id: TabId, seq: u64) {
        let removed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let stale = state
                .model
                .passkey_prompts
                .get(&tab_id)
                .is_some_and(|prompt| prompt.seq == seq && prompt.waiting);
            stale && state.model.passkey_prompts.remove(&tab_id).is_some()
        };
        if removed {
            self.bus.publish(Event::PasskeyPromptChanged { tab_id, prompt: None });
        }
    }

    /// The tab's page went away: its prompt goes without an answer (the engine ended the ceremony).
    pub fn feed_passkey_prompt_dropped(&self, tab_id: TabId) {
        let removed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.passkey_prompts.remove(&tab_id).is_some()
        };
        if removed {
            self.bus.publish(Event::PasskeyPromptChanged { tab_id, prompt: None });
        }
    }

    fn send_passkey_answer(&self, prompt: &PasskeyPrompt, answer: Option<PasskeyEngineAnswer>) {
        if let Some(answer) = answer
            && let Some(source) = self.current_tab_source()
        {
            source.answer_passkey(prompt.view_id, answer);
        }
    }

    pub(super) fn handle_passkey_command(&self, command: Command) -> CommandResult {
        match command {
            Command::PasskeyPromptShow { tab_id, open } => {
                let tab_id = self.resolve_passkey_tab(tab_id, "passkey.prompt.show")?;
                let prompt = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(prompt) = state.model.passkey_prompts.get_mut(&tab_id) else {
                        return Ok(());
                    };
                    if prompt.open == open {
                        return Ok(());
                    }
                    prompt.open = open;
                    prompt.clone()
                };
                self.bus.publish(Event::PasskeyPromptChanged {
                    tab_id,
                    prompt: Some(prompt),
                });
                Ok(())
            }
            Command::PasskeysLoad => {
                let Some(source) = self.current_tab_source() else {
                    return Err(CommandError::BackendUnavailable("passkeys.load".to_string()));
                };
                let passkeys = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let mut passkeys = state.model.stored_passkeys.clone().unwrap_or_default();
                    passkeys.loading = true;
                    state.model.stored_passkeys = Some(passkeys.clone());
                    passkeys
                };
                self.bus.publish(Event::StoredPasskeysChanged { passkeys });
                source.load_passkeys();
                Ok(())
            }
            Command::PasskeyRemove { id } => {
                let Some(source) = self.current_tab_source() else {
                    return Err(CommandError::BackendUnavailable("passkey.remove".to_string()));
                };
                source.remove_passkey(&id);
                Ok(())
            }
            Command::PasskeyPromptAnswer { tab_id, action } => {
                let tab_id = self.resolve_passkey_tab(tab_id, "passkey.prompt.answer")?;
                self.answer_passkey_prompt(tab_id, action)
            }
            other => Err(CommandError::BackendUnavailable(other.name().to_string())),
        }
    }

    fn answer_passkey_prompt(&self, tab_id: TabId, action: PasskeyPromptAction) -> CommandResult {
        let invalid = |message: String| CommandError::InvalidArgument {
            command: "passkey.prompt.answer".to_string(),
            message,
        };
        let (prompt, answer, removed) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(prompt) = state.model.passkey_prompts.get_mut(&tab_id) else {
                return Ok(());
            };
            match action {
                PasskeyPromptAction::Leave => {
                    let prompt = state
                        .model
                        .passkey_prompts
                        .remove(&tab_id)
                        .expect("prompt was just found");
                    let answer = prompt.unanswered();
                    (prompt, answer, true)
                }
                PasskeyPromptAction::Choose(index) => {
                    if prompt.waiting {
                        return Ok(());
                    }
                    let PasskeyStep::Choice { answer_id, options, .. } = &prompt.step else {
                        return Err(invalid("the passkey prompt offers no choice".to_string()));
                    };
                    if index as usize >= options.len() {
                        return Err(invalid(format!("there is no option {index}")));
                    }
                    let answer = PasskeyEngineAnswer::Choice {
                        answer_id: *answer_id,
                        index: Some(index),
                    };
                    prompt.waiting = true;
                    (prompt.clone(), Some(answer), false)
                }
                PasskeyPromptAction::Pin(pin) => {
                    if prompt.waiting {
                        return Ok(());
                    }
                    let PasskeyStep::Pin { answer_id, .. } = &prompt.step else {
                        return Err(invalid("the passkey prompt asks for no PIN".to_string()));
                    };
                    let confirmation = if prompt.pin_needs_confirmation() {
                        pin.as_str()
                    } else {
                        ""
                    };
                    if !prompt.can_submit_pin(&pin, confirmation) {
                        return Err(invalid("the PIN is too short".to_string()));
                    }
                    let answer = PasskeyEngineAnswer::Pin {
                        answer_id: *answer_id,
                        pin: Some(pin),
                    };
                    prompt.waiting = true;
                    (prompt.clone(), Some(answer), false)
                }
            }
        };
        self.send_passkey_answer(&prompt, answer);
        self.bus.publish(Event::PasskeyPromptChanged {
            tab_id,
            prompt: (!removed).then_some(prompt),
        });
        Ok(())
    }

    fn resolve_passkey_tab(&self, tab_id: Option<TabId>, command: &str) -> Result<TabId, CommandError> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let tab_id = tab_id
            .or(state.model.active_tab)
            .ok_or_else(|| CommandError::TargetNotFound {
                command: command.to_string(),
                target: "active tab".to_string(),
            })?;
        if !state.model.passkey_prompts.contains_key(&tab_id) {
            return Err(CommandError::TargetNotFound {
                command: command.to_string(),
                target: format!("passkey prompt of tab {}", tab_id.0),
            });
        }
        Ok(tab_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::commands::CommandResult;
    use crate::passkeys::{PasskeyChoiceKind, PasskeyMessage, PinPromptReason, SecurityKeyPromptKind};
    use crate::tab_source::TabSource;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Answers(Mutex<Vec<(u64, PasskeyEngineAnswer)>>);

    impl Answers {
        fn take(&self) -> Vec<(u64, PasskeyEngineAnswer)> {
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
        fn answer_passkey(&self, view_id: u64, answer: PasskeyEngineAnswer) {
            self.0.lock().unwrap().push((view_id, answer));
        }
    }

    fn core() -> (StubBackend, Arc<Answers>, TabId) {
        let core = StubBackend::new();
        let answers = Arc::new(Answers::default());
        core.attach_tab_source(answers.clone());
        let tab = core.model().active_tab.expect("an active tab");
        (core, answers, tab)
    }

    fn choice(answer_id: u64) -> PasskeyStep {
        PasskeyStep::Choice {
            answer_id,
            kind: PasskeyChoiceKind::Account,
            options: vec!["ana@example.com".into(), "bo@example.com".into()],
        }
    }

    #[test]
    fn choosing_answers_the_engine_and_waits_for_the_next_step() {
        let (core, answers, tab) = core();
        assert!(core.feed_passkey_step(tab, 9, "example.com".into(), choice(3)));
        core.invoke(Command::PasskeyPromptAnswer {
            tab_id: None,
            action: PasskeyPromptAction::Choose(1),
        })
        .unwrap();
        assert_eq!(
            answers.take(),
            vec![(
                9,
                PasskeyEngineAnswer::Choice {
                    answer_id: 3,
                    index: Some(1)
                }
            )]
        );
        assert!(core.model().passkey_prompts[&tab].waiting);
        // NB: A second press while it waits answers nothing more.
        core.invoke(Command::PasskeyPromptAnswer {
            tab_id: None,
            action: PasskeyPromptAction::Choose(0),
        })
        .unwrap();
        assert!(answers.take().is_empty());

        core.feed_passkey_step(
            tab,
            9,
            "example.com".into(),
            PasskeyStep::Pin {
                answer_id: 4,
                reason: PinPromptReason::BrowserPinRequired,
            },
        );
        assert!(
            answers.take().is_empty(),
            "an answered step needs no answer when replaced"
        );
        assert!(!core.model().passkey_prompts[&tab].waiting);
        assert!(
            core.invoke(Command::PasskeyPromptAnswer {
                tab_id: None,
                action: PasskeyPromptAction::Pin("12345".into()),
            })
            .is_err(),
            "a passkeys PIN has at least six characters"
        );
        core.invoke(Command::PasskeyPromptAnswer {
            tab_id: None,
            action: PasskeyPromptAction::Pin("123456".into()),
        })
        .unwrap();
        assert_eq!(
            answers.take(),
            vec![(
                9,
                PasskeyEngineAnswer::Pin {
                    answer_id: 4,
                    pin: Some("123456".into())
                }
            )]
        );
    }

    #[test]
    fn leaving_or_replacing_an_unanswered_step_answers_nothing() {
        let (core, answers, tab) = core();
        core.feed_passkey_step(tab, 9, "example.com".into(), choice(3));
        core.feed_passkey_step(
            tab,
            9,
            "example.com".into(),
            PasskeyStep::SecurityKey {
                answer_id: 5,
                kind: SecurityKeyPromptKind::SignIn,
                qr_code: None,
                phone: PhonePromptState::default(),
            },
        );
        assert_eq!(
            answers.take(),
            vec![(
                9,
                PasskeyEngineAnswer::Choice {
                    answer_id: 3,
                    index: None
                }
            )]
        );
        core.invoke(Command::PasskeyPromptAnswer {
            tab_id: Some(tab),
            action: PasskeyPromptAction::Leave,
        })
        .unwrap();
        assert_eq!(
            answers.take(),
            vec![(9, PasskeyEngineAnswer::CancelSecurityKey { answer_id: 5 })]
        );
        assert!(core.model().passkey_prompts.is_empty());
    }

    #[test]
    fn a_dismissed_step_goes_unless_the_next_one_came() {
        let (core, answers, tab) = core();
        core.feed_passkey_step(
            tab,
            9,
            "example.com".into(),
            PasskeyStep::SecurityKey {
                answer_id: 5,
                kind: SecurityKeyPromptKind::CreatePasskey,
                qr_code: None,
                phone: PhonePromptState::default(),
            },
        );
        let seq = core.feed_passkey_dismissed(tab).unwrap();
        assert!(
            answers.take().is_empty(),
            "the engine took the security key prompt away itself"
        );
        core.feed_passkey_step(tab, 9, "example.com".into(), choice(6));
        core.feed_passkey_dismiss_expired(tab, seq);
        assert!(core.model().passkey_prompts.contains_key(&tab), "the next step stays");

        let seq = core.feed_passkey_dismissed(tab).unwrap();
        assert_eq!(
            answers.take(),
            vec![(
                9,
                PasskeyEngineAnswer::Choice {
                    answer_id: 6,
                    index: None
                }
            )]
        );
        core.feed_passkey_dismiss_expired(tab, seq);
        assert!(core.model().passkey_prompts.is_empty());
    }

    #[test]
    fn a_message_stays_until_the_user_closes_it() {
        let (core, answers, tab) = core();
        core.feed_passkey_step(
            tab,
            9,
            "example.com".into(),
            PasskeyStep::Message {
                message: PasskeyMessage::SecurityKeyHasNoPasskey,
            },
        );
        assert_eq!(core.feed_passkey_dismissed(tab), None);
        assert!(core.model().passkey_prompts.contains_key(&tab));
        core.invoke(Command::PasskeyPromptShow {
            tab_id: None,
            open: false,
        })
        .unwrap();
        assert!(!core.model().passkey_prompts[&tab].open);
        core.invoke(Command::PasskeyPromptAnswer {
            tab_id: None,
            action: PasskeyPromptAction::Leave,
        })
        .unwrap();
        assert!(core.model().passkey_prompts.is_empty());
        assert!(answers.take().is_empty());
    }

    #[test]
    fn steps_of_views_that_are_no_tab_are_refused() {
        let (core, _answers, _tab) = core();
        assert!(!core.feed_passkey_step(TabId(987_654), 9, "example.com".into(), choice(1)));
    }
}
