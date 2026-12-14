// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The dialogs pages ask for (`page_dialog.rs`): what the engine's requests become in the model, and the answers.

use super::StubBackend;
use crate::BrowserCore;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::Event;
use crate::model::TabId;
use crate::page_dialog::{
    DialogContext, DialogRequest, PageDialog, PageDialogAnswer, PageDialogKind, PageDialogOffer, PageDialogOpen,
    dialog_site, parse_color_hex,
};
use crate::site_info::{PermissionState, SiteInfo, SitePermissionKind, origin_for_url};
use std::time::Instant;

impl StubBackend {
    /// A page asks for a dialog. Returns the answer to send at once when it must not be shown (blocked, the tab is
    /// closing, the site's choice is remembered, or the view is neither a tab nor a panel's page); otherwise the
    /// dialog waits in the model.
    ///
    /// `panel_page` is the address of a page shown in a panel (a web chat site, an extension popup), whose view is
    /// not a tab: its dialogs show over the panel.
    pub fn feed_page_dialog(
        &self,
        tab_id: TabId,
        mut kind: PageDialogKind,
        answer_id: Option<u64>,
        anchor: Option<(i32, i32, i32, i32)>,
        panel_page: Option<&str>,
    ) -> Option<PageDialogAnswer> {
        let (open, replaced) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            // The sites that handle the link's scheme are offered besides the application.
            if let PageDialogKind::ExternalUrl {
                scheme, web_handlers, ..
            } = &mut kind
                && web_handlers.is_empty()
            {
                *web_handlers = state
                    .model
                    .protocol_handlers
                    .handlers_for(&scheme.to_ascii_lowercase())
                    .into_iter()
                    .map(|handler| crate::page_dialog::WebHandlerChoice {
                        name: handler.name.clone(),
                        url_template: handler.url_template.clone(),
                    })
                    .collect();
            }
            let url = match (state.model.tab(tab_id), panel_page) {
                (Some(tab), _) => tab.url.clone(),
                (None, Some(url)) => url.to_string(),
                (None, None) => return Some(PageDialogAnswer::default()),
            };
            let in_panel = state.model.tab(tab_id).is_none();
            let site = dialog_site(&url);
            let site_info = state.model.site_info.get(&origin_for_url(&url));
            let permission = |kind| site_info.map_or(PermissionState::Prompt, |info| info.permission_state(kind));
            let may_open_scheme = match &kind {
                PageDialogKind::ExternalUrl { scheme, .. } => {
                    site_info.is_some_and(|info| info.may_open_scheme(scheme))
                }
                _ => false,
            };
            let context = DialogContext {
                // NB: A panel's page is in view whenever it can ask.
                tab_is_active: in_panel || state.model.active_tab == Some(tab_id),
                may_focus_tab: permission(SitePermissionKind::FocusTabByPrompt) == PermissionState::Allow,
                may_open_scheme,
                blocked_from_opening: permission(SitePermissionKind::OpenProtocolHandler) == PermissionState::Block,
            };
            let request = DialogRequest {
                tab_id,
                kind,
                site,
                answer_id,
                anchor,
            };
            let open = state.page_dialog_rules.open(request, context, Instant::now());
            let replaced = match &open {
                PageDialogOpen::Show { dialog, .. } => state.model.page_dialogs.insert(tab_id, dialog.clone()),
                PageDialogOpen::AnswerNow(_) => None,
            };
            (open, replaced)
        };
        // NB: A tab shows one dialog. One it replaces (a picker left open when the page asked something else) is
        // cancelled, so the page is not left waiting on it.
        if let Some(replaced) = replaced
            && let Some(source) = self.current_tab_source()
        {
            let _ = source.answer_page_dialog(&replaced, &cancelled(&replaced));
        }
        match open {
            PageDialogOpen::AnswerNow(answer) => Some(answer),
            PageDialogOpen::Show { dialog, bring_forward } => {
                self.bus.publish(Event::PageDialogChanged {
                    tab_id,
                    dialog: Some(dialog),
                });
                if bring_forward {
                    let _ = self.invoke(Command::TabActivate { tab_id });
                }
                None
            }
        }
    }

    /// The page changed a prompt's text (WebDriver's "send alert text").
    pub fn feed_page_dialog_prompt_text(&self, tab_id: TabId, new_text: String) {
        let dialog = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(dialog) = state.model.page_dialogs.get_mut(&tab_id) else {
                return;
            };
            let PageDialogKind::Prompt { text, .. } = &mut dialog.kind else {
                return;
            };
            *text = new_text;
            dialog.clone()
        };
        self.bus.publish(Event::PageDialogChanged {
            tab_id,
            dialog: Some(dialog),
        });
    }

    /// The engine asks to accept or dismiss the tab's dialog itself (WebDriver).
    pub fn feed_page_dialog_close(&self, tab_id: TabId, accept: bool) {
        let text = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            match state.model.page_dialogs.get(&tab_id).map(|dialog| &dialog.kind) {
                None => return,
                Some(PageDialogKind::Prompt { text, .. }) => Some(text.clone()),
                Some(_) => None,
            }
        };
        let _ = self.answer_page_dialog(
            tab_id,
            PageDialogAnswer {
                accepted: accept,
                text,
                ..PageDialogAnswer::default()
            },
        );
    }

    /// The tab is closing or being taken to another page by the browser: its open script dialog is dismissed (an
    /// alert counts as read) and later ones answer at once. `false` gives that up again (the close was cancelled).
    pub fn feed_page_dialogs_suppressed(&self, tab_id: TabId, suppressed: bool) {
        let open = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if !suppressed {
                state.page_dialog_rules.unsuppress(tab_id);
                return;
            }
            state.page_dialog_rules.suppress(tab_id);
            state
                .model
                .page_dialogs
                .get(&tab_id)
                .filter(|dialog| dialog.kind.is_script_dialog())
                .map(|dialog| matches!(dialog.kind, PageDialogKind::Alert { .. }))
        };
        if let Some(is_alert) = open {
            let _ = self.answer_page_dialog(
                tab_id,
                PageDialogAnswer {
                    accepted: is_alert,
                    ..PageDialogAnswer::default()
                },
            );
        }
    }

    /// A new document committed in the tab: its predecessor's dialog block ends.
    pub fn feed_page_document_changed(&self, tab_id: TabId) {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .page_dialog_rules
            .document_changed(tab_id);
        self.clear_drm_bar_on_navigation(tab_id);
    }

    /// The tab's page process went away: whatever it asked is dropped without an answer.
    pub fn feed_page_dialogs_dropped(&self, tab_id: TabId) {
        let removed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.page_dialog_rules.unsuppress(tab_id);
            state.model.page_dialogs.remove(&tab_id).is_some()
        };
        if removed {
            self.bus.publish(Event::PageDialogChanged { tab_id, dialog: None });
        }
    }

    /// The open dialog of the tab, if any.
    pub fn page_dialog(&self, tab_id: TabId) -> Option<PageDialog> {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .page_dialogs
            .get(&tab_id)
            .cloned()
    }

    pub(super) fn handle_page_dialog_command(&self, command: Command) -> CommandResult {
        match command {
            Command::PageDialogAnswer {
                tab_id,
                accepted,
                text,
                color,
                checked,
            } => {
                let tab_id = self.resolve_dialog_tab(tab_id, "page.dialog.answer")?;
                let rgba = match color.as_deref() {
                    None => None,
                    Some(color) => Some(parse_color_hex(color).ok_or_else(|| CommandError::InvalidArgument {
                        command: "page.dialog.answer".to_string(),
                        message: format!("{color:?} is not a #rrggbb colour"),
                    })?),
                };
                self.answer_page_dialog(
                    tab_id,
                    PageDialogAnswer {
                        accepted,
                        text,
                        rgba,
                        checked,
                    },
                )
            }
            Command::PageDialogColor { tab_id, color } => {
                let tab_id = self.resolve_dialog_tab(tab_id, "page.dialog.color")?;
                let rgba = parse_color_hex(&color).ok_or_else(|| CommandError::InvalidArgument {
                    command: "page.dialog.color".to_string(),
                    message: format!("{color:?} is not a #rrggbb colour"),
                })?;
                let dialog = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(dialog) = state.model.page_dialogs.get_mut(&tab_id) else {
                        return Ok(());
                    };
                    let PageDialogKind::Color { rgba: current, .. } = &mut dialog.kind else {
                        return Ok(());
                    };
                    if *current == rgba {
                        return Ok(());
                    }
                    *current = rgba;
                    dialog.clone()
                };
                self.bus.publish(Event::PageDialogChanged {
                    tab_id,
                    dialog: Some(dialog),
                });
                match self.current_tab_source() {
                    Some(source) => source.update_color_picker(tab_id, rgba),
                    None => Ok(()),
                }
            }
            other => Err(CommandError::UnknownCommand(other.name().to_string())),
        }
    }

    /// The tab whose dialog a command answers: the one named, or the keyed tab when it has a dialog.
    fn resolve_dialog_tab(&self, tab_id: Option<TabId>, command: &str) -> Result<TabId, CommandError> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let tab_id =
            tab_id
                .or_else(|| state.model.effective_keyed_tab())
                .ok_or_else(|| CommandError::TargetNotFound {
                    command: command.to_string(),
                    target: "active tab".to_string(),
                })?;
        if !state.model.page_dialogs.contains_key(&tab_id) {
            return Err(CommandError::TargetNotFound {
                command: command.to_string(),
                target: format!("dialog of tab {}", tab_id.0),
            });
        }
        Ok(tab_id)
    }

    /// Closes the tab's dialog with `answer`: the model forgets it, the site's choices are kept, and the page hears.
    fn answer_page_dialog(&self, tab_id: TabId, mut answer: PageDialogAnswer) -> CommandResult {
        let (dialog, url) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(dialog) = state.model.page_dialogs.remove(&tab_id) else {
                return Ok(());
            };
            if let PageDialogKind::Color { rgba, .. } = &dialog.kind
                && answer.accepted
                && answer.rgba.is_none()
            {
                answer.rgba = Some(*rgba);
            }
            state.page_dialog_rules.closed(&dialog, &answer, Instant::now());
            let url = state.model.tab(tab_id).map(|tab| tab.url.clone()).unwrap_or_default();
            (dialog, url)
        };
        self.bus.publish(Event::PageDialogChanged { tab_id, dialog: None });
        // A link whose scheme sites handle: the user chose the application (`system`) or a site, whose page opens in
        // the tab for the link instead of the application.
        let mut open_in_site = None;
        if let PageDialogKind::ExternalUrl {
            url: link,
            scheme,
            application,
            web_handlers,
        } = &dialog.kind
            && !web_handlers.is_empty()
            && answer.accepted
        {
            let choice = answer
                .text
                .clone()
                .filter(|choice| choice == "system" || web_handlers.iter().any(|h| &h.url_template == choice))
                .unwrap_or_else(|| {
                    if application.is_empty() {
                        web_handlers[0].url_template.clone()
                    } else {
                        "system".to_string()
                    }
                });
            if answer.checked {
                let _ = self.invoke(Command::ProtocolHandlerSetAction {
                    scheme: scheme.clone(),
                    action: choice.clone(),
                });
            }
            if choice != "system" {
                answer.accepted = false;
                open_in_site = Some(crate::protocol_handlers::handler_url(&choice, link));
            }
            answer.checked = false;
        }
        if answer.checked && !url.is_empty() {
            if let (PageDialogOffer::AlwaysOpenScheme, true, PageDialogKind::ExternalUrl { scheme, .. }) =
                (dialog.offer, answer.accepted, &dialog.kind)
            {
                self.allow_site_scheme(&url, scheme);
            }
            let remembered = match dialog.offer {
                PageDialogOffer::AllowFocusTab => Some(SitePermissionKind::FocusTabByPrompt),
                _ => None,
            };
            if let Some(kind) = remembered {
                let _ = self.invoke(Command::SitePermissionSet {
                    origin: Some(url),
                    permission: kind,
                    state: PermissionState::Allow,
                });
            }
        }
        let source = self.current_tab_source();
        let answered = match &source {
            Some(source) => source.answer_page_dialog(&dialog, &answer),
            None => Ok(()),
        };
        if let (Some(handler_url), Some(source)) = (open_in_site, source) {
            source.load_url(tab_id, &handler_url)?;
        }
        answered
    }
}

impl StubBackend {
    /// "Always allow <site> to open <scheme> links": kept with the core's site settings, for this scheme only.
    fn allow_site_scheme(&self, url: &str, scheme: &str) {
        let (info, store) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let entry = state
                .model
                .site_info
                .entry(origin_for_url(url))
                .or_insert_with(|| SiteInfo::for_url(url));
            if !entry.allow_scheme(scheme) {
                return;
            }
            let info = entry.clone();
            let record =
                crate::site_store::record_from_sites(state.model.site_info.values(), &state.model.extension_order);
            (info, state.site_store_path.clone().map(|path| (path, record)))
        };
        if let Some((path, record)) = store
            && let Err(error) = crate::site_store::save_site_store_to(&path, &record)
        {
            eprintln!("zendia: failed to save site-settings.json: {error}");
        }
        self.bus.publish(Event::SiteInfoUpdated { info });
    }
}

/// The answer that cancels `dialog`: an alert counts as read, everything else as declined.
fn cancelled(dialog: &PageDialog) -> PageDialogAnswer {
    PageDialogAnswer {
        accepted: matches!(dialog.kind, PageDialogKind::Alert { .. }),
        ..PageDialogAnswer::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;

    fn first_tab(core: &StubBackend) -> TabId {
        core.model().tabs[0].id
    }

    #[test]
    fn always_allow_covers_one_scheme_of_one_site_and_is_kept() {
        let core = StubBackend::new();
        let dir = std::env::temp_dir().join(format!("zendia-open-schemes-{}", std::process::id()));
        let path = dir.join("site-settings.json");
        core.apply_site_store(Some(path.clone()), Default::default());
        let tab = first_tab(&core);
        let url = core.model().tabs[0].url.clone();
        let link = |scheme: &str| PageDialogKind::ExternalUrl {
            url: format!("{scheme}:someone"),
            scheme: scheme.into(),
            application: "App".into(),
            web_handlers: Vec::new(),
        };
        assert_eq!(core.feed_page_dialog(tab, link("mailto"), Some(1), None, None), None);
        core.invoke(Command::PageDialogAnswer {
            tab_id: Some(tab),
            accepted: true,
            text: None,
            color: None,
            checked: true,
        })
        .unwrap();
        let accepted = Some(PageDialogAnswer {
            accepted: true,
            ..PageDialogAnswer::default()
        });
        assert_eq!(
            core.feed_page_dialog(tab, link("mailto"), Some(2), None, None),
            accepted,
            "mailto: no longer asks"
        );
        assert_eq!(
            core.feed_page_dialog(tab, link("zoommtg"), Some(3), None, None),
            None,
            "another scheme still asks"
        );
        core.invoke(Command::PageDialogAnswer {
            tab_id: Some(tab),
            accepted: false,
            text: None,
            color: None,
            checked: false,
        })
        .unwrap();

        // Kept in site-settings.json, and back after a restart.
        let record = crate::site_store::load_site_store_from(&path).unwrap();
        let origin = origin_for_url(&url);
        assert_eq!(
            crate::site_store::open_schemes_for(&record, &origin),
            vec!["mailto".to_string()]
        );
        let restarted = StubBackend::new();
        restarted.apply_site_store(Some(path.clone()), record);
        let restarted_tab = first_tab(&restarted);
        assert_eq!(
            restarted.feed_page_dialog(restarted_tab, link("mailto"), Some(4), None, None),
            accepted
        );

        // The site panel shows it as "Open applications: Allowed"; asking again forgets it.
        let info = restarted.model().site_info.get(&origin).cloned().unwrap();
        assert!(
            info.visible_permissions()
                .iter()
                .any(|row| row.kind == SitePermissionKind::OpenProtocolHandler && row.state == PermissionState::Allow)
        );
        restarted
            .invoke(Command::SitePermissionSet {
                origin: Some(url.clone()),
                permission: SitePermissionKind::OpenProtocolHandler,
                state: PermissionState::Prompt,
            })
            .unwrap();
        assert_eq!(
            restarted.feed_page_dialog(restarted_tab, link("mailto"), Some(5), None, None),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dialog_waits_in_the_model_until_answered() {
        let core = StubBackend::new();
        let tab = first_tab(&core);
        let kind = PageDialogKind::Prompt {
            message: "Name?".into(),
            text: "Ada".into(),
        };
        assert_eq!(core.feed_page_dialog(tab, kind, None, None, None), None);
        assert!(core.model().page_dialogs.contains_key(&tab));
        core.invoke(Command::PageDialogAnswer {
            tab_id: Some(tab),
            accepted: true,
            text: Some("Grace".into()),
            color: None,
            checked: false,
        })
        .unwrap();
        assert!(!core.model().page_dialogs.contains_key(&tab));
    }

    #[test]
    fn closing_a_tab_dismisses_its_alert_and_answers_later_ones_at_once() {
        let core = StubBackend::new();
        let tab = first_tab(&core);
        let alert = || PageDialogKind::Alert { message: "hi".into() };
        assert_eq!(core.feed_page_dialog(tab, alert(), None, None, None), None);
        core.feed_page_dialogs_suppressed(tab, true);
        assert!(!core.model().page_dialogs.contains_key(&tab));
        assert_eq!(
            core.feed_page_dialog(tab, alert(), None, None, None),
            Some(PageDialogAnswer::default())
        );
        // "Leave page?" still asks while the tab is closing.
        assert_eq!(
            core.feed_page_dialog(tab, PageDialogKind::BeforeUnload, Some(1), None, None),
            None
        );
    }

    #[test]
    fn panel_pages_get_dialogs_and_unknown_views_are_answered() {
        let core = StubBackend::new();
        let panel = TabId(77_000);
        let confirm = || PageDialogKind::Confirm {
            message: "Delete chat?".into(),
        };
        assert_eq!(
            core.feed_page_dialog(panel, confirm(), None, None, Some("https://chatgpt.com/")),
            None
        );
        let dialog = core.page_dialog(panel).unwrap();
        assert_eq!(dialog.heading(), "chatgpt.com says");
        core.feed_page_dialogs_dropped(panel);
        assert!(core.page_dialog(panel).is_none());
        assert_eq!(
            core.feed_page_dialog(TabId(88_000), confirm(), None, None, None),
            Some(PageDialogAnswer::default())
        );
    }

    #[test]
    fn checking_the_focus_offer_lets_the_site_bring_its_tab_forward() {
        let core = StubBackend::new();
        let tabs: Vec<TabId> = core.model().tabs.iter().map(|tab| tab.id).take(2).collect();
        let (background, front) = (tabs[0], tabs[1]);
        core.invoke(Command::TabActivate { tab_id: front }).unwrap();
        core.feed_tab_updated(
            background,
            crate::tab_source::TabUpdate {
                url: Some("https://mail.example.org/".into()),
                ..Default::default()
            },
        );
        let alert = || PageDialogKind::Alert {
            message: "New mail".into(),
        };
        assert_eq!(core.feed_page_dialog(background, alert(), None, None, None), None);
        assert_eq!(
            core.page_dialog(background).unwrap().offer,
            PageDialogOffer::AllowFocusTab
        );
        assert_eq!(core.model().active_tab, Some(front));
        core.invoke(Command::PageDialogAnswer {
            tab_id: Some(background),
            accepted: true,
            text: None,
            color: None,
            checked: true,
        })
        .unwrap();
        assert_eq!(core.feed_page_dialog(background, alert(), None, None, None), None);
        assert_eq!(
            core.model().active_tab,
            Some(background),
            "the site may now bring its tab forward"
        );
    }
}
