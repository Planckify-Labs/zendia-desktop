/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The engine's WebAuthn requests (`view_request_passkey_choice`, `view_request_security_key_prompt`,
//! `view_request_pin`, ...) become the tab's passkey prompt in the core (`passkeys.rs`), and its answers go back.

use super::HubTabAdapter;
use crate::hub;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::ipc_types::*;
use libipc_rust::wire::Utf8String;
use std::sync::Arc;
use std::time::Duration;
use zendia_browser_core::passkeys::{
    PasskeyChoiceKind, PasskeyEngineAnswer, PasskeyMessage, PasskeyStep, PhonePromptState, PinPromptReason, QrCode,
    SecurityKeyPromptKind,
};

/// How long a dismissed step stays for the next one to take its place, before it goes.
const DISMISS_GRACE: Duration = Duration::from_millis(150);

impl HubTabAdapter {
    /// A step of a tab's ceremony. A view that is no tab (a panel's page) gets no prompt, and the engine is told
    /// that the user gave no answer, so the page does not wait.
    pub fn on_passkey_step(&self, view_id: u64, rp_id: &Utf8String, step: PasskeyStep) {
        let tab_id = self.tab_id_for_view(view_id);
        let rp_id = rp_id.as_str().unwrap_or_default().to_string();
        let unanswered = match &step {
            PasskeyStep::Choice { answer_id, .. } => Some(PasskeyEngineAnswer::Choice {
                answer_id: *answer_id,
                index: None,
            }),
            PasskeyStep::Pin { answer_id, .. } => Some(PasskeyEngineAnswer::Pin {
                answer_id: *answer_id,
                pin: None,
            }),
            PasskeyStep::SecurityKey { answer_id, .. } => {
                Some(PasskeyEngineAnswer::CancelSecurityKey { answer_id: *answer_id })
            }
            PasskeyStep::Message { .. } => None,
        };
        if !self.core.feed_passkey_step(tab_id, view_id, rp_id, step)
            && let Some(answer) = unanswered
        {
            send_passkey_answer(view_id, answer);
        }
    }

    /// The engine listed the passkeys it keeps (`zendia_passkeys_loaded`).
    pub fn on_passkeys_loaded(&self, json: &str) {
        match zendia_browser_core::passkeys::StoredPasskeys::from_engine_json(json) {
            Some(passkeys) => self.core.feed_stored_passkeys(passkeys),
            None => eprintln!("zendia: unreadable passkey list from the engine"),
        }
    }

    pub fn on_passkey_phone_state(&self, view_id: u64, state: WebView_PhonePromptState) {
        self.core
            .feed_passkey_phone_state(self.tab_id_for_view(view_id), phone_state(state));
    }

    /// The engine takes the prompt's step away. It goes unless the next step comes right after.
    pub fn on_passkey_dismiss(self: &Arc<Self>, view_id: u64) {
        let tab_id = self.tab_id_for_view(view_id);
        let Some(seq) = self.core.feed_passkey_dismissed(tab_id) else {
            return;
        };
        let adapter = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("zendia-passkey-dismiss".into())
            .spawn(move || {
                std::thread::sleep(DISMISS_GRACE);
                adapter.core.feed_passkey_dismiss_expired(tab_id, seq);
            });
    }
}

/// Gives the engine the user's answer (`TabSource::answer_passkey`).
pub(super) fn send_passkey_answer(view_id: u64, answer: PasskeyEngineAnswer) {
    let hub = hub::connection();
    match answer {
        PasskeyEngineAnswer::Choice { answer_id, index } => hub.post_or_log(server::ViewAnswerPasskeyChoice {
            view_id,
            answer_id,
            index,
        }),
        PasskeyEngineAnswer::Pin { answer_id, pin } => hub.post_or_log(server::ViewAnswerPin {
            view_id,
            answer_id,
            pin: pin.map(Utf8String::from),
        }),
        PasskeyEngineAnswer::CancelSecurityKey { answer_id } => hub.post_or_log(server::ViewAnswer {
            view_id,
            answer_id,
            answer: false,
        }),
    }
}

pub fn choice_step(
    answer_id: u64,
    kind: WebView_PasskeyChoiceKind,
    options: &[libipc_rust::wire::Utf16String],
) -> PasskeyStep {
    PasskeyStep::Choice {
        answer_id,
        kind: match kind {
            WebView_PasskeyChoiceKind::Account => PasskeyChoiceKind::Account,
            WebView_PasskeyChoiceKind::AccountOrSecurityKey => PasskeyChoiceKind::AccountOrSecurityKey,
            WebView_PasskeyChoiceKind::AccountForFormControl => PasskeyChoiceKind::AccountForFormControl,
            WebView_PasskeyChoiceKind::Authenticator => PasskeyChoiceKind::Authenticator,
            WebView_PasskeyChoiceKind::OtherWaysToSignIn => PasskeyChoiceKind::OtherWaysToSignIn,
            WebView_PasskeyChoiceKind::OtherWaysToCreate => PasskeyChoiceKind::OtherWaysToCreate,
            WebView_PasskeyChoiceKind::PasskeysNotRead => PasskeyChoiceKind::PasskeysNotRead,
        },
        options: options.iter().map(|option| option.to_string_lossy()).collect(),
    }
}

pub fn security_key_step(answer_id: u64, kind: WebView_SecurityKeyPromptKind, qr_code: Vec<u8>) -> PasskeyStep {
    PasskeyStep::SecurityKey {
        answer_id,
        kind: match kind {
            WebView_SecurityKeyPromptKind::SignIn => SecurityKeyPromptKind::SignIn,
            WebView_SecurityKeyPromptKind::CreatePasskey => SecurityKeyPromptKind::CreatePasskey,
        },
        qr_code: QrCode::from_modules(qr_code),
        phone: PhonePromptState::default(),
    }
}

pub fn pin_step(answer_id: u64, reason: WebView_PinPromptReason) -> PasskeyStep {
    PasskeyStep::Pin {
        answer_id,
        reason: match reason {
            WebView_PinPromptReason::SecurityKeyRequired => PinPromptReason::SecurityKeyRequired,
            WebView_PinPromptReason::SecurityKeyWrong => PinPromptReason::SecurityKeyWrong,
            WebView_PinPromptReason::NewBrowserPin => PinPromptReason::NewBrowserPin,
            WebView_PinPromptReason::BrowserPinRequired => PinPromptReason::BrowserPinRequired,
            WebView_PinPromptReason::BrowserPinWrong => PinPromptReason::BrowserPinWrong,
        },
    }
}

pub fn message_step(message: WebView_PasskeyMessage) -> PasskeyStep {
    PasskeyStep::Message {
        message: match message {
            WebView_PasskeyMessage::SecurityKeyHasNoPasskey => PasskeyMessage::SecurityKeyHasNoPasskey,
            WebView_PasskeyMessage::SecurityKeyAlreadyHasPasskey => PasskeyMessage::SecurityKeyAlreadyHasPasskey,
            WebView_PasskeyMessage::SecurityKeyPinBlocked => PasskeyMessage::SecurityKeyPinBlocked,
            WebView_PasskeyMessage::SecurityKeyNotSupported => PasskeyMessage::SecurityKeyNotSupported,
            WebView_PasskeyMessage::PhoneHasNoPasskey => PasskeyMessage::PhoneHasNoPasskey,
            WebView_PasskeyMessage::PhoneAlreadyHasPasskey => PasskeyMessage::PhoneAlreadyHasPasskey,
            WebView_PasskeyMessage::PhoneNotSupported => PasskeyMessage::PhoneNotSupported,
        },
    }
}

fn phone_state(state: WebView_PhonePromptState) -> PhonePromptState {
    match state {
        WebView_PhonePromptState::ShowsQRCode => PhonePromptState::ShowsQrCode,
        WebView_PhonePromptState::BluetoothIsOff => PhonePromptState::BluetoothIsOff,
        WebView_PhonePromptState::BluetoothIsNotAllowed => PhonePromptState::BluetoothIsNotAllowed,
        WebView_PhonePromptState::NoBluetooth => PhonePromptState::NoBluetooth,
        WebView_PhonePromptState::Connecting => PhonePromptState::Connecting,
        WebView_PhonePromptState::WaitingForUser => PhonePromptState::WaitingForUser,
    }
}
