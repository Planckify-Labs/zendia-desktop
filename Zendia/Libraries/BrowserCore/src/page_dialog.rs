// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Dialogs a page asks the browser for: `alert`, `confirm`, `prompt`, "Leave page?", opening another application
//! for a link (`mailto:`), and the colour and date pickers of form fields.
//!
//! The core holds the dialog each tab is waiting on and the rules the old Zendia (Firefox 160) followed:
//!
//! - A dialog belongs to its tab and waits there. The tab is not switched to, except for "Leave page?", and except
//!   when the site may bring its tab forward (`focus-tab-by-prompt`, [`SitePermissionKind::FocusTabByPrompt`]).
//!   Otherwise the tab is marked as wanting attention, and the dialog offers "Allow notifications like this from
//!   {site} to take you to their tab".
//! - A dialog shown within [`SUCCESSIVE_DIALOG_LIMIT`] of the previous one closing offers "Don't allow {site} to
//!   prompt you again". Checked, the page's later dialogs answer at once (alert closes, confirm is false, prompt is
//!   null) until another document loads.
//! - While the tab is closing or the browser is navigating it away, its dialogs answer at once too.

use crate::model::TabId;
use std::time::{Duration, Instant};

/// Firefox's `dom.successive_dialog_time_limit`: a dialog that opens this soon after the last one closed offers to
/// block the page's dialogs.
pub const SUCCESSIVE_DIALOG_LIMIT: Duration = Duration::from_secs(3);

/// Which `<input>` a date picker serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DateInputKind {
    Date,
    Month,
    Week,
    Time,
    DateTimeLocal,
}

impl DateInputKind {
    /// The kind for an `<input type>` value, as the engine names it.
    pub fn parse(input_type: &str) -> Option<Self> {
        Some(match input_type.to_ascii_lowercase().as_str() {
            "date" => Self::Date,
            "month" => Self::Month,
            "week" => Self::Week,
            "time" => Self::Time,
            "datetime-local" | "datetime" => Self::DateTimeLocal,
            _ => return None,
        })
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::Month => "month",
            Self::Week => "week",
            Self::Time => "time",
            Self::DateTimeLocal => "datetime-local",
        }
    }
}

/// A site that opens links of a scheme, as the external-link dialog offers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebHandlerChoice {
    pub name: String,
    pub url_template: String,
}

/// What a page asks.
#[derive(Clone, Debug, PartialEq)]
pub enum PageDialogKind {
    /// `window.alert(message)`: OK only.
    Alert { message: String },
    /// `window.confirm(message)`: OK or Cancel.
    Confirm { message: String },
    /// `window.prompt(message, default)`: a text field, OK or Cancel.
    Prompt { message: String, text: String },
    /// The page has a `beforeunload` handler that asks before it is left or closed.
    BeforeUnload,
    /// A link of a scheme another application handles (`mailto:`, `tel:`, `zoommtg:`).
    ExternalUrl {
        url: String,
        scheme: String,
        /// The application that would open it, empty when the system has none.
        application: String,
        /// The sites that open links of the scheme (`navigator.registerProtocolHandler`), offered besides the
        /// application: the user picks one (the answer's text is `system` or a site's URL template).
        web_handlers: Vec<WebHandlerChoice>,
    },
    /// `<input type=color>`: the colour being picked, as RGBA.
    Color { rgba: [u8; 4], initial: [u8; 4] },
    /// `<input type=date>` and friends: the value in the input's own format, and its limits.
    Date {
        input: DateInputKind,
        value: String,
        min: String,
        max: String,
    },
}

impl PageDialogKind {
    /// Whether this is one of the page's script dialogs, the kinds that count towards blocking.
    pub const fn is_script_dialog(&self) -> bool {
        matches!(self, Self::Alert { .. } | Self::Confirm { .. } | Self::Prompt { .. })
    }

    /// Whether this kind is shown as a card over the page (the pickers are popovers at the field).
    pub const fn is_modal(&self) -> bool {
        !matches!(self, Self::Color { .. } | Self::Date { .. })
    }
}

/// The checkbox a dialog offers, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageDialogOffer {
    None,
    /// "Don't allow {site} to prompt you again".
    BlockFurtherDialogs,
    /// "Allow notifications like this from {site} to take you to their tab".
    AllowFocusTab,
    /// "Always allow {site} to open {scheme} links".
    AlwaysOpenScheme,
    /// "Always use this for {scheme} links" (a link whose scheme sites handle: the choice is kept for the scheme).
    AlwaysUseChoice,
}

/// A dialog a tab is waiting on.
#[derive(Clone, Debug, PartialEq)]
pub struct PageDialog {
    pub tab_id: TabId,
    /// Grows with every dialog, so a view can tell a new dialog from the one it showed.
    pub seq: u64,
    pub kind: PageDialogKind,
    /// The host the dialog comes from ("example.com"), empty for pages without one (`data:`, `about:blank`).
    pub site: String,
    pub offer: PageDialogOffer,
    /// The engine's id for the answer, for the kinds it asks with one ("Leave page?", external links).
    pub answer_id: Option<u64>,
    /// The field a picker belongs to, in the page's viewport CSS pixels: `(x, y, width, height)`.
    pub anchor: Option<(i32, i32, i32, i32)>,
}

impl PageDialog {
    /// The dialog's heading: "{site} says", as the old Zendia titled page dialogs, or "This page says".
    pub fn heading(&self) -> String {
        match &self.kind {
            PageDialogKind::BeforeUnload => "Are you sure?".to_string(),
            PageDialogKind::ExternalUrl {
                scheme, web_handlers, ..
            } if !web_handlers.is_empty() => {
                format!("Open the {scheme} link with\u{2026}")
            }
            PageDialogKind::ExternalUrl {
                scheme, application, ..
            } => {
                let who = if self.site.is_empty() {
                    "this site".to_string()
                } else {
                    self.site.clone()
                };
                if application.is_empty() {
                    format!("Allow {who} to open the {scheme} link?")
                } else {
                    format!("Allow {who} to open the {scheme} link with {application}?")
                }
            }
            _ if self.site.is_empty() => "This page says".to_string(),
            _ => format!("{} says", self.site),
        }
    }

    /// The body text.
    pub fn message(&self) -> String {
        match &self.kind {
            PageDialogKind::Alert { message }
            | PageDialogKind::Confirm { message }
            | PageDialogKind::Prompt { message, .. } => message.clone(),
            PageDialogKind::BeforeUnload => {
                "This page is asking you to confirm that you want to leave \u{2014} information you\u{2019}ve entered \
                 may not be saved."
                    .to_string()
            }
            PageDialogKind::ExternalUrl {
                application,
                web_handlers,
                ..
            } if application.is_empty() && web_handlers.is_empty() => {
                "You\u{2019}ll need to choose an application.".to_string()
            }
            PageDialogKind::ExternalUrl { url, .. } => url.clone(),
            PageDialogKind::Color { .. } | PageDialogKind::Date { .. } => String::new(),
        }
    }

    /// The checkbox's label, when the dialog offers one.
    pub fn offer_label(&self) -> Option<String> {
        let site = if self.site.is_empty() { "this site" } else { &self.site };
        match self.offer {
            PageDialogOffer::None => None,
            PageDialogOffer::BlockFurtherDialogs if self.site.is_empty() => {
                Some("Don\u{2019}t allow this site to prompt you again".to_string())
            }
            PageDialogOffer::BlockFurtherDialogs => Some(format!("Don\u{2019}t allow {site} to prompt you again")),
            PageDialogOffer::AllowFocusTab => Some(format!(
                "Allow notifications like this from {site} to take you to their tab"
            )),
            PageDialogOffer::AlwaysOpenScheme => match &self.kind {
                PageDialogKind::ExternalUrl { scheme, .. } => {
                    Some(format!("Always allow {site} to open {scheme} links"))
                }
                _ => None,
            },
            PageDialogOffer::AlwaysUseChoice => match &self.kind {
                PageDialogKind::ExternalUrl { scheme, .. } => Some(format!(
                    "Always use this for {} links",
                    crate::protocol_handlers::scheme_label(scheme)
                )),
                _ => None,
            },
        }
    }

    /// The labels of the cancel and accept buttons; `None` for a dialog with one button.
    pub fn buttons(&self) -> (Option<&'static str>, &'static str) {
        match self.kind {
            PageDialogKind::Alert { .. } => (None, "OK"),
            PageDialogKind::Confirm { .. } | PageDialogKind::Prompt { .. } => (Some("Cancel"), "OK"),
            PageDialogKind::BeforeUnload => (Some("Stay on page"), "Leave page"),
            PageDialogKind::ExternalUrl { .. } => (Some("Cancel"), "Open Link"),
            PageDialogKind::Color { .. } | PageDialogKind::Date { .. } => (Some("Cancel"), "Done"),
        }
    }
}

/// How the user answered.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageDialogAnswer {
    /// OK, Leave page, Open Link, Done.
    pub accepted: bool,
    /// The prompt's text, or the picked date.
    pub text: Option<String>,
    /// The picked colour.
    pub rgba: Option<[u8; 4]>,
    /// The dialog's checkbox.
    pub checked: bool,
}

/// What [`PageDialogs::open`] decided.
#[derive(Clone, Debug, PartialEq)]
pub enum PageDialogOpen {
    /// Show it. `bring_forward` says to switch to its tab.
    Show { dialog: PageDialog, bring_forward: bool },
    /// Answer it at once, with this answer, and show nothing.
    AnswerNow(PageDialogAnswer),
}

/// What the core knows about one tab's dialogs.
#[derive(Clone, Debug, Default)]
struct TabDialogState {
    /// The user blocked this document's dialogs.
    blocked: bool,
    /// The tab is closing or navigating away: dialogs answer at once.
    suppressed: bool,
    /// When the last script dialog closed.
    last_closed: Option<Instant>,
}

/// Every tab's dialog rules. The dialogs themselves live in the model (`BrowserModel::page_dialogs`).
#[derive(Clone, Debug, Default)]
pub struct PageDialogs {
    tabs: std::collections::BTreeMap<TabId, TabDialogState>,
    next_seq: u64,
}

/// What a page asks for, as [`PageDialogs::open`] takes it.
#[derive(Clone, Debug, PartialEq)]
pub struct DialogRequest {
    pub tab_id: TabId,
    pub kind: PageDialogKind,
    /// The host the page belongs to ([`dialog_site`]).
    pub site: String,
    pub answer_id: Option<u64>,
    pub anchor: Option<(i32, i32, i32, i32)>,
}

/// What the core passes [`PageDialogs::open`] about the tab and its site.
#[derive(Clone, Copy, Debug)]
pub struct DialogContext {
    pub tab_is_active: bool,
    /// The site may bring its tab forward (`focus-tab-by-prompt` allowed).
    pub may_focus_tab: bool,
    /// The site may always open links of this scheme (`open-protocol-handler` allowed).
    pub may_open_scheme: bool,
    /// The site may never open other applications.
    pub blocked_from_opening: bool,
}

impl PageDialogs {
    /// Decides what to do with a dialog `tab_id` asks for at `now`.
    pub fn open(&mut self, request: DialogRequest, context: DialogContext, now: Instant) -> PageDialogOpen {
        let DialogRequest {
            tab_id,
            kind,
            site,
            answer_id,
            anchor,
        } = request;
        let state = self.tabs.entry(tab_id).or_default();
        if kind.is_script_dialog() && (state.blocked || state.suppressed) {
            return PageDialogOpen::AnswerNow(PageDialogAnswer::default());
        }
        if let PageDialogKind::ExternalUrl { web_handlers, .. } = &kind {
            if context.blocked_from_opening {
                return PageDialogOpen::AnswerNow(PageDialogAnswer::default());
            }
            // NB: With sites that handle the scheme, the user chooses each time ("always ask").
            if context.may_open_scheme && web_handlers.is_empty() {
                return PageDialogOpen::AnswerNow(PageDialogAnswer {
                    accepted: true,
                    ..PageDialogAnswer::default()
                });
            }
        }
        let background = !context.tab_is_active;
        let bring_forward = background
            && (matches!(kind, PageDialogKind::BeforeUnload) || (kind.is_script_dialog() && context.may_focus_tab));
        let offer = if kind.is_script_dialog() && background && !context.may_focus_tab && !site.is_empty() {
            PageDialogOffer::AllowFocusTab
        } else if kind.is_script_dialog()
            && state
                .last_closed
                .is_some_and(|closed| now.saturating_duration_since(closed) < SUCCESSIVE_DIALOG_LIMIT)
        {
            PageDialogOffer::BlockFurtherDialogs
        } else if matches!(&kind, PageDialogKind::ExternalUrl { web_handlers, .. } if !web_handlers.is_empty()) {
            PageDialogOffer::AlwaysUseChoice
        } else if matches!(kind, PageDialogKind::ExternalUrl { .. }) && !site.is_empty() {
            PageDialogOffer::AlwaysOpenScheme
        } else {
            PageDialogOffer::None
        };
        self.next_seq += 1;
        PageDialogOpen::Show {
            dialog: PageDialog {
                tab_id,
                seq: self.next_seq,
                kind,
                site,
                offer,
                answer_id,
                anchor,
            },
            bring_forward,
        }
    }

    /// Records that `dialog` closed with `answer` at `now`.
    pub fn closed(&mut self, dialog: &PageDialog, answer: &PageDialogAnswer, now: Instant) {
        let state = self.tabs.entry(dialog.tab_id).or_default();
        if dialog.kind.is_script_dialog() {
            state.last_closed = Some(now);
            if answer.checked && dialog.offer == PageDialogOffer::BlockFurtherDialogs {
                state.blocked = true;
            }
        }
        // NB: Staying on the page takes back the close or navigation that asked.
        if matches!(dialog.kind, PageDialogKind::BeforeUnload) && !answer.accepted {
            state.suppressed = false;
        }
    }

    /// The tab is closing, or the browser is taking it to another page: its script dialogs answer at once.
    pub fn suppress(&mut self, tab_id: TabId) {
        self.tabs.entry(tab_id).or_default().suppressed = true;
    }

    /// A close or navigation that suppressed dialogs was given up.
    pub fn unsuppress(&mut self, tab_id: TabId) {
        if let Some(state) = self.tabs.get_mut(&tab_id) {
            state.suppressed = false;
        }
    }

    /// The tab finished loading a page: dialogs are welcome again.
    pub fn load_finished(&mut self, tab_id: TabId) {
        self.unsuppress(tab_id);
    }

    /// A new document took the tab: its predecessor's block and timing go with it.
    pub fn document_changed(&mut self, tab_id: TabId) {
        self.tabs.insert(tab_id, TabDialogState::default());
    }

    /// The tab closed.
    pub fn forget(&mut self, tab_id: TabId) {
        self.tabs.remove(&tab_id);
    }

    /// Whether the tab's script dialogs are blocked for its document.
    pub fn is_blocked(&self, tab_id: TabId) -> bool {
        self.tabs.get(&tab_id).is_some_and(|state| state.blocked)
    }
}

/// The host a dialog names for a page at `url`, or empty for a page without one.
pub fn dialog_site(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https" | "file" | "ftp"))
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_default()
}

/// `rgba` as the `#rrggbb` an `<input type=color>` holds.
pub fn color_hex(rgba: [u8; 4]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgba[0], rgba[1], rgba[2])
}

/// Parses `#rgb` or `#rrggbb` (with or without `#`).
pub fn parse_color_hex(text: &str) -> Option<[u8; 4]> {
    let hex = text.trim().trim_start_matches('#');
    let digits: Vec<u8> = hex
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect::<Option<_>>()?;
    match digits.len() {
        3 => Some([digits[0] * 17, digits[1] * 17, digits[2] * 17, 255]),
        6 => Some([
            digits[0] * 16 + digits[1],
            digits[2] * 16 + digits[3],
            digits[4] * 16 + digits[5],
            255,
        ]),
        _ => None,
    }
}

/// `rgb` as hue (0 to 360), saturation and value (0 to 1).
pub fn rgb_to_hsv(rgba: [u8; 4]) -> (f32, f32, f32) {
    let [r, g, b] = [rgba[0], rgba[1], rgba[2]].map(|c| f32::from(c) / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let hue = if delta <= f32::EPSILON {
        0.0
    } else if max == r {
        60.0 * ((g - b) / delta).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    let saturation = if max <= f32::EPSILON { 0.0 } else { delta / max };
    (hue, saturation, max)
}

/// Hue (degrees), saturation and value (0 to 1) as an opaque colour.
pub fn hsv_to_rgb(hue: f32, saturation: f32, value: f32) -> [u8; 4] {
    let hue = hue.rem_euclid(360.0);
    let saturation = saturation.clamp(0.0, 1.0);
    let value = value.clamp(0.0, 1.0);
    let c = value * saturation;
    let x = c * (1.0 - ((hue / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = value - c;
    let (r, g, b) = match (hue / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let byte = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    [byte(r), byte(g), byte(b), 255]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(active: bool) -> DialogContext {
        DialogContext {
            tab_is_active: active,
            may_focus_tab: false,
            may_open_scheme: false,
            blocked_from_opening: false,
        }
    }

    fn alert() -> PageDialogKind {
        PageDialogKind::Alert {
            message: "hi".to_string(),
        }
    }

    fn req(
        tab_id: TabId,
        kind: PageDialogKind,
        site: String,
        answer_id: Option<u64>,
        anchor: Option<(i32, i32, i32, i32)>,
    ) -> DialogRequest {
        DialogRequest {
            tab_id,
            kind,
            site,
            answer_id,
            anchor,
        }
    }

    fn shown(open: PageDialogOpen) -> (PageDialog, bool) {
        match open {
            PageDialogOpen::Show { dialog, bring_forward } => (dialog, bring_forward),
            other => panic!("expected a dialog, got {other:?}"),
        }
    }

    #[test]
    fn a_first_dialog_offers_nothing_and_a_quick_second_offers_to_block() {
        let mut dialogs = PageDialogs::default();
        let tab = TabId(1);
        let start = Instant::now();
        let (first, _) = shown(dialogs.open(req(tab, alert(), "a.test".into(), None, None), context(true), start));
        assert_eq!(first.offer, PageDialogOffer::None);
        dialogs.closed(&first, &PageDialogAnswer::default(), start);
        let (second, _) = shown(dialogs.open(
            req(tab, alert(), "a.test".into(), None, None),
            context(true),
            start + Duration::from_secs(1),
        ));
        assert_eq!(second.offer, PageDialogOffer::BlockFurtherDialogs);
        assert_eq!(
            second.offer_label().unwrap(),
            "Don\u{2019}t allow a.test to prompt you again"
        );
        let later = start + Duration::from_secs(10);
        dialogs.closed(&second, &PageDialogAnswer::default(), start + Duration::from_secs(1));
        let (third, _) = shown(dialogs.open(req(tab, alert(), "a.test".into(), None, None), context(true), later));
        assert_eq!(third.offer, PageDialogOffer::None);
    }

    #[test]
    fn blocking_answers_later_dialogs_until_the_document_changes() {
        let mut dialogs = PageDialogs::default();
        let tab = TabId(1);
        let now = Instant::now();
        let (first, _) = shown(dialogs.open(req(tab, alert(), "a.test".into(), None, None), context(true), now));
        dialogs.closed(&first, &PageDialogAnswer::default(), now);
        let (second, _) = shown(dialogs.open(req(tab, alert(), "a.test".into(), None, None), context(true), now));
        dialogs.closed(
            &second,
            &PageDialogAnswer {
                checked: true,
                ..PageDialogAnswer::default()
            },
            now,
        );
        let confirm = PageDialogKind::Confirm { message: "?".into() };
        assert_eq!(
            dialogs.open(
                req(tab, confirm.clone(), "a.test".into(), None, None),
                context(true),
                now
            ),
            PageDialogOpen::AnswerNow(PageDialogAnswer::default())
        );
        dialogs.document_changed(tab);
        assert!(matches!(
            dialogs.open(req(tab, confirm, "a.test".into(), None, None), context(true), now),
            PageDialogOpen::Show { .. }
        ));
    }

    #[test]
    fn background_dialogs_wait_unless_the_site_may_focus_its_tab() {
        let mut dialogs = PageDialogs::default();
        let now = Instant::now();
        let (dialog, forward) =
            shown(dialogs.open(req(TabId(1), alert(), "a.test".into(), None, None), context(false), now));
        assert!(!forward);
        assert_eq!(dialog.offer, PageDialogOffer::AllowFocusTab);
        let allowed = DialogContext {
            may_focus_tab: true,
            ..context(false)
        };
        let (_, forward) = shown(dialogs.open(req(TabId(2), alert(), "a.test".into(), None, None), allowed, now));
        assert!(forward);
        let (_, forward) = shown(dialogs.open(
            req(TabId(3), PageDialogKind::BeforeUnload, "a.test".into(), Some(7), None),
            context(false),
            now,
        ));
        assert!(forward, "Leave page? always brings its tab forward");
    }

    #[test]
    fn a_closing_tab_answers_script_dialogs_at_once_until_it_stays() {
        let mut dialogs = PageDialogs::default();
        let tab = TabId(4);
        let now = Instant::now();
        dialogs.suppress(tab);
        assert!(matches!(
            dialogs.open(req(tab, alert(), String::new(), None, None), context(true), now),
            PageDialogOpen::AnswerNow(_)
        ));
        let (leave, _) = shown(dialogs.open(
            req(tab, PageDialogKind::BeforeUnload, String::new(), Some(1), None),
            context(true),
            now,
        ));
        dialogs.closed(&leave, &PageDialogAnswer::default(), now);
        assert!(matches!(
            dialogs.open(req(tab, alert(), String::new(), None, None), context(true), now),
            PageDialogOpen::Show { .. }
        ));
    }

    #[test]
    fn external_links_follow_the_sites_choice() {
        let mut dialogs = PageDialogs::default();
        let now = Instant::now();
        let link = PageDialogKind::ExternalUrl {
            url: "mailto:a@b.c".into(),
            scheme: "mailto".into(),
            application: "Thunderbird".into(),
            web_handlers: Vec::new(),
        };
        let (dialog, _) = shown(dialogs.open(
            req(TabId(1), link.clone(), "a.test".into(), Some(3), None),
            context(true),
            now,
        ));
        assert_eq!(
            dialog.heading(),
            "Allow a.test to open the mailto link with Thunderbird?"
        );
        assert_eq!(
            dialog.offer_label().unwrap(),
            "Always allow a.test to open mailto links"
        );
        let allowed = DialogContext {
            may_open_scheme: true,
            ..context(true)
        };
        assert_eq!(
            dialogs.open(
                req(TabId(1), link.clone(), "a.test".into(), Some(4), None),
                allowed,
                now
            ),
            PageDialogOpen::AnswerNow(PageDialogAnswer {
                accepted: true,
                ..PageDialogAnswer::default()
            })
        );
        let blocked = DialogContext {
            blocked_from_opening: true,
            ..context(true)
        };
        assert_eq!(
            dialogs.open(req(TabId(1), link, "a.test".into(), Some(5), None), blocked, now),
            PageDialogOpen::AnswerNow(PageDialogAnswer::default())
        );
    }

    #[test]
    fn headings_name_the_site() {
        let mut dialogs = PageDialogs::default();
        let (dialog, _) = shown(dialogs.open(
            req(TabId(1), alert(), dialog_site("https://news.example.org/a"), None, None),
            context(true),
            Instant::now(),
        ));
        assert_eq!(dialog.heading(), "news.example.org says");
        assert_eq!(dialog_site("data:text/html,hi"), "");
        assert_eq!(dialog_site("about:blank"), "");
    }

    #[test]
    fn hsv_round_trips() {
        for rgba in [
            [255, 0, 0, 255],
            [12, 200, 99, 255],
            [0, 0, 0, 255],
            [255, 255, 255, 255],
            [61, 122, 31, 255],
        ] {
            let (h, s, v) = rgb_to_hsv(rgba);
            assert_eq!(hsv_to_rgb(h, s, v), rgba);
        }
        assert_eq!(rgb_to_hsv([0, 0, 255, 255]).0, 240.0);
    }

    #[test]
    fn colours_round_trip() {
        assert_eq!(parse_color_hex("#ff8000"), Some([255, 128, 0, 255]));
        assert_eq!(parse_color_hex("0f0"), Some([0, 255, 0, 255]));
        assert_eq!(parse_color_hex("#12345"), None);
        assert_eq!(color_hex([255, 128, 0, 255]), "#ff8000");
    }
}
