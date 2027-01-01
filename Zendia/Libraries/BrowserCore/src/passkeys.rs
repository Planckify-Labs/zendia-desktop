/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The passkey prompt: what the engine asks the user during a WebAuthn ceremony (choose a passkey or where to keep
//! one, touch a security key or scan a QR code with a phone, give a PIN) and what it tells them when the ceremony
//! cannot go on. One prompt per tab; each request of the engine is a step that takes the place of the one before.
//!
//! Behaviour and texts follow upstream Ladybird's passkey popover (`UI/Qt/PasskeyPopover.cpp`), the engine's own
//! user interface for these requests (`LibWebView/PasskeyPrompts.h`).

use crate::model::TabId;
use jiff::tz::TimeZone;

const BROWSER_NAME: &str = "Zendia";

/// The fewest code points a PIN of the passkeys that the browser keeps has (`WebView::shortest_browser_pin`).
pub const SHORTEST_BROWSER_PIN: usize = 6;
/// The fewest code points a security key's PIN has.
pub const SHORTEST_SECURITY_KEY_PIN: usize = 4;
/// A list with more options than this scrolls.
pub const OPTIONS_SHOWN_AT_ONCE: usize = 6;

/// What the user chooses among (`WebView::PasskeyChoiceKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasskeyChoiceKind {
    /// The accounts of the passkeys to sign in with.
    Account,
    /// The same, with a security key as the last option.
    AccountOrSecurityKey,
    /// The accounts, offered for a form field the user is in; they can go on typing there instead.
    AccountForFormControl,
    /// The authenticators to create a passkey on.
    Authenticator,
    /// How to go on after the platform did not verify the user: again, or with a security key.
    OtherWaysToSignIn,
    OtherWaysToCreate,
    /// How to go on after the platform did not give the passkeys it has (a keyring that stayed locked).
    PasskeysNotRead,
}

/// What the user touches a security key for (`WebView::SecurityKeyPromptKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecurityKeyPromptKind {
    SignIn,
    CreatePasskey,
}

/// How far a ceremony with a phone is (`WebView::PhonePromptState`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PhonePromptState {
    #[default]
    ShowsQrCode,
    BluetoothIsOff,
    BluetoothIsNotAllowed,
    NoBluetooth,
    Connecting,
    WaitingForUser,
}

/// Which PIN the user is asked for (`WebView::PinPromptReason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinPromptReason {
    SecurityKeyRequired,
    SecurityKeyWrong,
    NewBrowserPin,
    BrowserPinRequired,
    BrowserPinWrong,
}

/// What the user is told when a ceremony cannot go on (`WebView::PasskeyMessage`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasskeyMessage {
    SecurityKeyHasNoPasskey,
    SecurityKeyAlreadyHasPasskey,
    SecurityKeyPinBlocked,
    SecurityKeyNotSupported,
    PhoneHasNoPasskey,
    PhoneAlreadyHasPasskey,
    PhoneNotSupported,
}

/// A QR code as the engine gives it: a byte for each module of its square, row by row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrCode {
    pub size: usize,
    pub modules: Vec<u8>,
}

impl QrCode {
    /// The code the modules make, or `None` when they make no square a QR code can be (21 to 177 a side).
    pub fn from_modules(modules: Vec<u8>) -> Option<Self> {
        (21..=177)
            .step_by(4)
            .find(|size| size * size == modules.len())
            .map(|size| Self { size, modules })
    }

    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        self.modules.get(y * self.size + x).is_some_and(|module| *module != 0)
    }
}

/// The icon in front of an option of a choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasskeyOptionIcon {
    Account,
    Passkey,
    SecurityKey,
}

impl PasskeyOptionIcon {
    pub fn name(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Passkey => "passkey",
            Self::SecurityKey => "security-key",
        }
    }
}

/// What the prompt asks or tells at the moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasskeyStep {
    Choice {
        answer_id: u64,
        kind: PasskeyChoiceKind,
        options: Vec<String>,
    },
    SecurityKey {
        answer_id: u64,
        kind: SecurityKeyPromptKind,
        qr_code: Option<QrCode>,
        phone: PhonePromptState,
    },
    Pin {
        answer_id: u64,
        reason: PinPromptReason,
    },
    Message {
        message: PasskeyMessage,
    },
}

/// What the engine is told for a step the user leaves, or that another step replaces, without an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasskeyEngineAnswer {
    Choice {
        answer_id: u64,
        index: Option<u32>,
    },
    Pin {
        answer_id: u64,
        pin: Option<String>,
    },
    /// The user cancelled the prompt to touch a security key (`view_answer(.., false)`).
    CancelSecurityKey {
        answer_id: u64,
    },
}

/// The passkey prompt of a tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasskeyPrompt {
    pub tab_id: TabId,
    pub view_id: u64,
    /// The Relying Party: the site, as the user knows it.
    pub rp_id: String,
    pub step: PasskeyStep,
    /// Counts the steps, so a view knows a new one from the last.
    pub seq: u64,
    /// Open, rather than folded into the address bar's passkey button.
    pub open: bool,
    /// The user answered; the prompt waits for the engine's next step and takes no more answers.
    pub waiting: bool,
}

impl PasskeyPrompt {
    /// The answer the engine still waits for: the step's, unless the user gave it already or it needs none.
    pub fn unanswered(&self) -> Option<PasskeyEngineAnswer> {
        if self.waiting {
            return None;
        }
        match &self.step {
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
        }
    }

    pub fn is_message(&self) -> bool {
        matches!(self.step, PasskeyStep::Message { .. })
    }

    /// The prompt leaves the keyboard to the page (a choice offered for the form field the user is typing in).
    pub fn leaves_keyboard_to_page(&self) -> bool {
        matches!(
            self.step,
            PasskeyStep::Choice {
                kind: PasskeyChoiceKind::AccountForFormControl,
                ..
            }
        )
    }

    pub fn icon(&self) -> &'static str {
        if self.is_message() { "warning" } else { "passkey" }
    }

    pub fn title(&self) -> String {
        let site = &self.rp_id;
        match &self.step {
            PasskeyStep::Choice { options, .. } if options.is_empty() => format!("No passkey for {site}"),
            PasskeyStep::Choice { kind, .. } if is_for_new_passkey(*kind) => format!("Create a passkey for {site}"),
            PasskeyStep::Choice { .. } => format!("Sign in to {site}"),
            PasskeyStep::SecurityKey {
                kind: SecurityKeyPromptKind::SignIn,
                ..
            } => format!("Sign in to {site}"),
            PasskeyStep::SecurityKey { .. } => format!("Create a passkey for {site}"),
            PasskeyStep::Pin { reason, .. } => match reason {
                PinPromptReason::SecurityKeyRequired | PinPromptReason::SecurityKeyWrong => {
                    "Enter the PIN of your security key".to_string()
                }
                PinPromptReason::NewBrowserPin => "Choose a PIN for your passkeys".to_string(),
                PinPromptReason::BrowserPinRequired | PinPromptReason::BrowserPinWrong => {
                    "Enter the PIN of your passkeys".to_string()
                }
            },
            PasskeyStep::Message { message } => match message {
                PasskeyMessage::SecurityKeyHasNoPasskey => format!("No passkey for {site} on this security key"),
                PasskeyMessage::SecurityKeyAlreadyHasPasskey => {
                    "This security key already has your passkey".to_string()
                }
                PasskeyMessage::SecurityKeyPinBlocked => "This security key takes no more PINs".to_string(),
                PasskeyMessage::SecurityKeyNotSupported => format!("This security key cannot do what {site} asks for"),
                PasskeyMessage::PhoneHasNoPasskey => format!("No passkey for {site} on this phone"),
                PasskeyMessage::PhoneAlreadyHasPasskey => "This phone already has your passkey".to_string(),
                PasskeyMessage::PhoneNotSupported => format!("This phone cannot do what {site} asks for"),
            },
        }
    }

    /// What the step is about, under the title (empty for none).
    pub fn body(&self) -> String {
        let site = &self.rp_id;
        match &self.step {
            PasskeyStep::Choice { options, .. } if options.is_empty() => format!(
                "Passkeys from other browsers are not available in {BROWSER_NAME}. Sign in another way, then create a \
                 passkey here."
            ),
            PasskeyStep::Choice {
                kind: PasskeyChoiceKind::PasskeysNotRead,
                ..
            } => format!("{BROWSER_NAME} could not read your passkeys. The keyring that keeps them can be locked."),
            PasskeyStep::Choice { kind, .. } if is_other_ways(*kind) => {
                format!("{BROWSER_NAME} could not confirm that it is you.")
            }
            PasskeyStep::Choice { kind, .. } if is_for_new_passkey(*kind) => "Choose where to keep the passkey.".into(),
            PasskeyStep::Choice { .. } => "Choose a passkey to sign in with.".to_string(),
            PasskeyStep::SecurityKey { qr_code: Some(_), .. } => {
                "Scan this code with the camera of your phone, or connect your security key and touch it.".to_string()
            }
            PasskeyStep::SecurityKey { .. } => "Connect your security key and touch it.".to_string(),
            PasskeyStep::Pin { reason, .. } => match reason {
                PinPromptReason::SecurityKeyRequired | PinPromptReason::SecurityKeyWrong => {
                    format!("Your security key needs its PIN for {site}.")
                }
                PinPromptReason::NewBrowserPin => format!(
                    "{BROWSER_NAME} asks for this PIN each time you use a passkey that it keeps. Use at least \
                     {SHORTEST_BROWSER_PIN} characters. If you forget the PIN, those passkeys are lost."
                ),
                PinPromptReason::BrowserPinRequired | PinPromptReason::BrowserPinWrong => {
                    format!("{BROWSER_NAME} needs the PIN of your passkeys for {site}.")
                }
            },
            PasskeyStep::Message { message } => match message {
                PasskeyMessage::SecurityKeyHasNoPasskey => {
                    "Sign in another way, or use the security key that has your passkey for this site.".to_string()
                }
                PasskeyMessage::SecurityKeyAlreadyHasPasskey | PasskeyMessage::PhoneAlreadyHasPasskey => {
                    format!("It has a passkey for your account on {site}, so it needs no other.")
                }
                PasskeyMessage::SecurityKeyPinBlocked => "Remove the key and connect it again to try once more. After \
                                                          too many wrong PINs, a key must be reset before it works \
                                                          again."
                    .to_string(),
                PasskeyMessage::PhoneHasNoPasskey => {
                    "Sign in another way, or use the device that has your passkey for this site.".to_string()
                }
                PasskeyMessage::SecurityKeyNotSupported | PasskeyMessage::PhoneNotSupported => String::new(),
            },
        }
    }

    /// The options of a choice with the icon of each, and whether a divider goes above it (the security key is
    /// another way to sign in than the passkeys above it).
    pub fn options(&self) -> Vec<(PasskeyOptionIcon, bool, String)> {
        let PasskeyStep::Choice { kind, options, .. } = &self.step else {
            return Vec::new();
        };
        let kind = *kind;
        options
            .iter()
            .enumerate()
            .map(|(index, text)| {
                let is_last = index + 1 == options.len();
                let icon = if is_for_new_passkey(kind) || is_other_ways(kind) {
                    if index == 0 {
                        PasskeyOptionIcon::Passkey
                    } else {
                        PasskeyOptionIcon::SecurityKey
                    }
                } else if kind == PasskeyChoiceKind::AccountOrSecurityKey && is_last {
                    PasskeyOptionIcon::SecurityKey
                } else {
                    PasskeyOptionIcon::Account
                };
                let divider =
                    icon == PasskeyOptionIcon::SecurityKey && !is_for_new_passkey(kind) && !is_other_ways(kind);
                (icon, divider, text.clone())
            })
            .collect()
    }

    /// What the phone ceremony says in place of the QR code once a phone took it (`None` while the code shows).
    pub fn phone_status(&self) -> Option<String> {
        let PasskeyStep::SecurityKey {
            qr_code: Some(_),
            phone,
            ..
        } = &self.step
        else {
            return None;
        };
        match phone {
            PhonePromptState::ShowsQrCode => None,
            PhonePromptState::BluetoothIsOff => Some("Turn on Bluetooth on this computer to use your phone.".into()),
            PhonePromptState::BluetoothIsNotAllowed => Some(format!(
                "Allow {BROWSER_NAME} to use Bluetooth in the settings of this computer to use your phone."
            )),
            PhonePromptState::NoBluetooth => {
                Some("This computer has no Bluetooth, so it cannot use your phone.".into())
            }
            PhonePromptState::Connecting => Some("Connecting to your phone\u{2026}".into()),
            PhonePromptState::WaitingForUser => Some("Continue on your phone.".into()),
        }
    }

    /// The error under the PIN field after a wrong PIN.
    pub fn pin_error(&self) -> Option<&'static str> {
        match self.step {
            PasskeyStep::Pin {
                reason: PinPromptReason::BrowserPinWrong,
                ..
            } => Some(
                "That PIN was not correct. Try again. If you forgot the PIN, remove your passkeys in Settings to \
                 choose a new one.",
            ),
            PasskeyStep::Pin {
                reason: PinPromptReason::SecurityKeyWrong,
                ..
            } => Some("That PIN was not correct. Try again."),
            _ => None,
        }
    }

    /// A new PIN is typed twice: a mistyped one would cost the user the passkeys it then keeps.
    pub fn pin_needs_confirmation(&self) -> bool {
        matches!(
            self.step,
            PasskeyStep::Pin {
                reason: PinPromptReason::NewBrowserPin,
                ..
            }
        )
    }

    pub fn pin_field_name(&self) -> &'static str {
        match self.step {
            PasskeyStep::Pin {
                reason: PinPromptReason::SecurityKeyRequired | PinPromptReason::SecurityKeyWrong,
                ..
            } => "PIN of the security key",
            PasskeyStep::Pin {
                reason: PinPromptReason::NewBrowserPin,
                ..
            } => "New PIN for your passkeys",
            _ => "PIN of your passkeys",
        }
    }

    /// Whether `pin` (and its confirmation, for a new PIN) can be sent.
    pub fn can_submit_pin(&self, pin: &str, confirmation: &str) -> bool {
        let PasskeyStep::Pin { reason, .. } = self.step else {
            return false;
        };
        let shortest = match reason {
            PinPromptReason::SecurityKeyRequired | PinPromptReason::SecurityKeyWrong => SHORTEST_SECURITY_KEY_PIN,
            _ => SHORTEST_BROWSER_PIN,
        };
        // NB: The vault and a security key count the code points of the PIN in Unicode Normalization Form C. Typed
        //     PINs are already composed in practice, so the code points are counted as they are.
        if pin.chars().count() < shortest {
            return false;
        }
        !self.pin_needs_confirmation() || pin == confirmation
    }
}

pub fn is_for_new_passkey(kind: PasskeyChoiceKind) -> bool {
    matches!(
        kind,
        PasskeyChoiceKind::Authenticator | PasskeyChoiceKind::OtherWaysToCreate
    )
}

pub fn is_other_ways(kind: PasskeyChoiceKind) -> bool {
    matches!(
        kind,
        PasskeyChoiceKind::OtherWaysToSignIn
            | PasskeyChoiceKind::OtherWaysToCreate
            | PasskeyChoiceKind::PasskeysNotRead
    )
}

/// A passkey the browser keeps (the engine's built-in authenticator, in the user's keyring), as Settings lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredPasskey {
    /// The credential id (base64url): what removing it names.
    pub id: String,
    pub site: String,
    pub account: String,
    pub created_ms: Option<i64>,
    pub last_used_ms: Option<i64>,
}

impl StoredPasskey {
    /// "Created Dec 10, 2026 · Last used Dec 11, 2026".
    pub fn dates(&self, tz: &TimeZone) -> String {
        let date = |ms: i64| {
            jiff::Timestamp::from_millisecond(ms)
                .map(|at| at.to_zoned(tz.clone()).strftime("%b %-d, %Y").to_string())
                .unwrap_or_default()
        };
        let mut parts = Vec::new();
        if let Some(ms) = self.created_ms {
            parts.push(format!("Created {}", date(ms)));
        }
        if let Some(ms) = self.last_used_ms {
            parts.push(format!("Last used {}", date(ms)));
        }
        parts.join(" \u{b7} ")
    }
}

/// The passkeys the browser keeps, as the engine last listed them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoredPasskeys {
    /// Asked for, and no answer yet.
    pub loading: bool,
    /// The platform has a built-in authenticator (on Linux: a Secret Service keyring).
    pub available: bool,
    /// The keyring could not be read (locked, or no service answered).
    pub failed: bool,
    pub passkeys: Vec<StoredPasskey>,
    /// The last removal did not happen.
    pub remove_failed: bool,
}

impl StoredPasskeys {
    /// Reads the engine's list (the JSON about:settings gets as `loadPasskeys`).
    pub fn from_engine_json(json: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(json).ok()?;
        let passkeys = value
            .get("passkeys")?
            .as_array()?
            .iter()
            .filter_map(|entry| {
                Some(StoredPasskey {
                    id: entry.get("id")?.as_str()?.to_string(),
                    site: entry.get("site")?.as_str()?.to_string(),
                    account: entry.get("account")?.as_str().unwrap_or_default().to_string(),
                    created_ms: entry.get("created").and_then(serde_json::Value::as_i64),
                    last_used_ms: entry.get("lastUsed").and_then(serde_json::Value::as_i64),
                })
            })
            .collect();
        Some(Self {
            loading: false,
            available: value
                .get("available")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            failed: value
                .get("failed")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            passkeys,
            remove_failed: value.get("removed").and_then(serde_json::Value::as_bool) == Some(false),
        })
    }
}

/// What the user does in the prompt (`passkey.prompt.*` commands).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasskeyPromptAction {
    Choose(u32),
    Pin(String),
    /// Cancel, Escape, or OK on a message: the prompt goes and the engine hears no answer.
    Leave,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(step: PasskeyStep) -> PasskeyPrompt {
        PasskeyPrompt {
            tab_id: TabId(1),
            view_id: 1,
            rp_id: "example.com".into(),
            step,
            seq: 1,
            open: true,
            waiting: false,
        }
    }

    #[test]
    fn the_engine_list_reads_as_settings_shows_it() {
        let list = StoredPasskeys::from_engine_json(
            r#"{"available":true,"failed":false,"passkeys":[{"id":"abc","site":"example.com","account":"ana",
            "created":1765324800000,"lastUsed":1765411200000}],"removed":false}"#,
        )
        .unwrap();
        assert!(list.available && !list.failed && list.remove_failed);
        assert_eq!(list.passkeys[0].site, "example.com");
        assert_eq!(
            list.passkeys[0].dates(&TimeZone::UTC),
            "Created Dec 10, 2025 \u{b7} Last used Dec 11, 2025"
        );
        // Midnight in UTC is the evening before in New York.
        assert_eq!(
            list.passkeys[0].dates(&TimeZone::get("America/New_York").unwrap()),
            "Created Dec 9, 2025 \u{b7} Last used Dec 10, 2025"
        );
        let before_1970 = StoredPasskey {
            created_ms: Some(-1),
            last_used_ms: None,
            ..list.passkeys[0].clone()
        };
        assert_eq!(before_1970.dates(&TimeZone::UTC), "Created Dec 31, 1969");
    }

    #[test]
    fn qr_codes_are_squares_of_a_qr_size() {
        assert_eq!(QrCode::from_modules(vec![0; 21 * 21]).map(|code| code.size), Some(21));
        assert_eq!(QrCode::from_modules(vec![0; 25 * 25]).map(|code| code.size), Some(25));
        assert!(QrCode::from_modules(vec![0; 22 * 22]).is_none());
        assert!(QrCode::from_modules(Vec::new()).is_none());
    }

    #[test]
    fn security_key_is_set_apart_only_among_accounts() {
        let accounts = prompt(PasskeyStep::Choice {
            answer_id: 1,
            kind: PasskeyChoiceKind::AccountOrSecurityKey,
            options: vec!["ana".into(), "bo".into(), "Security key".into()],
        });
        let options = accounts.options();
        assert_eq!(options[0].0, PasskeyOptionIcon::Account);
        assert!(!options[0].1);
        assert_eq!(options[2].0, PasskeyOptionIcon::SecurityKey);
        assert!(options[2].1);

        let create = prompt(PasskeyStep::Choice {
            answer_id: 1,
            kind: PasskeyChoiceKind::Authenticator,
            options: vec!["This device".into(), "Security key".into()],
        });
        let options = create.options();
        assert_eq!(options[0].0, PasskeyOptionIcon::Passkey);
        assert_eq!(options[1].0, PasskeyOptionIcon::SecurityKey);
        assert!(!options[1].1);
        assert_eq!(create.title(), "Create a passkey for example.com");
    }

    #[test]
    fn pins_need_their_length_and_a_new_one_twice() {
        let key = prompt(PasskeyStep::Pin {
            answer_id: 1,
            reason: PinPromptReason::SecurityKeyRequired,
        });
        assert!(!key.can_submit_pin("123", ""));
        assert!(key.can_submit_pin("1234", ""));
        let new = prompt(PasskeyStep::Pin {
            answer_id: 1,
            reason: PinPromptReason::NewBrowserPin,
        });
        assert!(!new.can_submit_pin("123456", "123457"));
        assert!(new.can_submit_pin("123456", "123456"));
        assert!(!new.can_submit_pin("12345", "12345"));
    }

    #[test]
    fn an_answered_step_or_a_message_waits_for_nothing() {
        let mut choice = prompt(PasskeyStep::Choice {
            answer_id: 7,
            kind: PasskeyChoiceKind::Account,
            options: vec!["ana".into()],
        });
        assert_eq!(
            choice.unanswered(),
            Some(PasskeyEngineAnswer::Choice {
                answer_id: 7,
                index: None
            })
        );
        choice.waiting = true;
        assert_eq!(choice.unanswered(), None);
        let message = prompt(PasskeyStep::Message {
            message: PasskeyMessage::SecurityKeyPinBlocked,
        });
        assert_eq!(message.unanswered(), None);
    }
}
