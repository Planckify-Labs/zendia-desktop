/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Stub handling for [`crate::page_actions`]: asks the page's Automation World and acts on its answers, and owns the
//! jump that the UI draws over each page (including staying CAPTCHA jumps and the keyboard cursor, `CAP-01`..`CAP-09`).

use super::StubBackend;
use crate::BrowserCore;
use crate::captcha::{
    CHALLENGE_POLL_MS, CHALLENGE_SETTLE_MS, NO_CAPTCHA_CURSOR_BANNER, PadStepOutcome, PointerPadOptions, VACANT_POLLS,
    WATCH_AFTER_CLICK_MS, middle, rects_meet,
};
use crate::commands::{Command, CommandResult};
use crate::events::Event;
use crate::model::{InputMode, PageFlash, PageFlashKind, PageScrollFocus, TabId};
use crate::page_actions::{HintKey, HintOutcome, PageAction, PageHintItem, PageHintSession};
use crate::tab_source::PointerStep;
use zendia_automation::{AutomationRequest, AutomationResponse, CaptchaOp, JumpKind, PageTarget, ViewportRect};

struct VisualStateUpdate {
    active: bool,
    yanked: Option<String>,
    copied_by_page: bool,
    caret: Option<ViewportRect>,
    land: bool,
    flash: Vec<ViewportRect>,
}

struct TargetsUpdate {
    jump: JumpKind,
    pattern: String,
    targets: Vec<PageTarget>,
    captcha_tokens: u32,
    captcha_areas: Vec<ViewportRect>,
    viewport: Option<(f32, f32)>,
}

impl StubBackend {
    pub(super) fn handle_page_actions(&self, action: PageAction) -> CommandResult {
        match action {
            PageAction::PageHintInput { key } => self.feed_page_hint(key),
            PageAction::PageHintRefresh => self.refresh_page_hints(),
            PageAction::PageHintPoll { seq } => self.poll_page_hints(seq),
            PageAction::PageHintClearNotice { seq } => self.clear_page_hint_notice(seq),
            PageAction::PageHintCancel => {
                if let Some(tab_id) = self.effective_keyed_tab() {
                    self.set_page_hints_for_tab(tab_id, None);
                }
                Ok(())
            }
            PageAction::VisualEnter => {
                let Some(tab_id) = self.effective_keyed_tab() else {
                    return Ok(());
                };
                self.set_page_hints_for_tab(tab_id, None);
                self.ask_page_mode_changing(tab_id, AutomationRequest::VisualEnter)
            }
            PageAction::VisualExit => {
                if let Some(tab_id) = self.effective_keyed_tab() {
                    self.set_page_hints_for_tab(tab_id, None);
                    self.set_visual_caret_for_tab(tab_id, None);
                    self.set_page_mode_for_tab(tab_id, InputMode::Normal);
                    self.ask_page_for_tab(tab_id, AutomationRequest::VisualExit)
                } else {
                    Ok(())
                }
            }
            PageAction::VisualYank => {
                if let Some(tab_id) = self.effective_keyed_tab() {
                    self.set_page_hints_for_tab(tab_id, None);
                    self.set_visual_caret_for_tab(tab_id, None);
                    self.set_page_mode_for_tab(tab_id, InputMode::Normal);
                    self.ask_page_for_tab(tab_id, AutomationRequest::VisualYank)
                } else {
                    Ok(())
                }
            }
            PageAction::VisualSwapEnds => self.ask_page(AutomationRequest::VisualSwapEnds),
            PageAction::VisualMove { motion, count } => self.ask_page(AutomationRequest::VisualMove {
                motion,
                count: count.unwrap_or(1),
            }),
            PageAction::VisualObject { keys, count } => self.ask_page(AutomationRequest::VisualTextObject {
                keys,
                count: count.unwrap_or(1),
            }),
            PageAction::Jump { kind, or_page } => self.start_jump(kind, or_page),
            PageAction::InputChoose { count } => {
                let Some(tab_id) = self.effective_keyed_tab() else {
                    return Ok(());
                };
                self.set_page_hints_for_tab(tab_id, None);
                self.ask_page_mode_changing(tab_id, AutomationRequest::InputChoose { count })
            }
            PageAction::InputFirst { count } => {
                let Some(tab_id) = self.effective_keyed_tab() else {
                    return Ok(());
                };
                self.ask_page_mode_changing(tab_id, AutomationRequest::InputFirst { count })
            }
            PageAction::InputLast { count } => {
                let Some(tab_id) = self.effective_keyed_tab() else {
                    return Ok(());
                };
                self.ask_page_mode_changing(tab_id, AutomationRequest::InputLast { count })
            }
            PageAction::InputNext { count } => {
                let Some(tab_id) = self.effective_keyed_tab() else {
                    return Ok(());
                };
                self.ask_page_mode_changing(
                    tab_id,
                    AutomationRequest::InputStep {
                        delta: count.unwrap_or(1).min(1000) as i32,
                    },
                )
            }
            PageAction::InputPrev { count } => {
                let Some(tab_id) = self.effective_keyed_tab() else {
                    return Ok(());
                };
                self.ask_page_mode_changing(
                    tab_id,
                    AutomationRequest::InputStep {
                        delta: -(count.unwrap_or(1).min(1000) as i32),
                    },
                )
            }
            PageAction::ScrollChoose { count } => {
                let Some(tab_id) = self.effective_keyed_tab() else {
                    return Ok(());
                };
                self.set_page_hints_for_tab(tab_id, None);
                self.ask_page_mode_changing(tab_id, AutomationRequest::ScrollChoose { count })
            }
            PageAction::ScrollLast { count } => {
                let Some(tab_id) = self.effective_keyed_tab() else {
                    return Ok(());
                };
                self.set_page_hints_for_tab(tab_id, None);
                self.ask_page_for_tab(tab_id, AutomationRequest::ScrollLast { count })
            }
            PageAction::ScrollNext { count } => {
                let Some(tab_id) = self.effective_keyed_tab() else {
                    return Ok(());
                };
                self.set_page_hints_for_tab(tab_id, None);
                self.ask_page_for_tab(
                    tab_id,
                    AutomationRequest::ScrollStep {
                        delta: count.unwrap_or(1).min(1000) as i32,
                    },
                )
            }
            PageAction::ScrollPrev { count } => {
                let Some(tab_id) = self.effective_keyed_tab() else {
                    return Ok(());
                };
                self.set_page_hints_for_tab(tab_id, None);
                self.ask_page_for_tab(
                    tab_id,
                    AutomationRequest::ScrollStep {
                        delta: -(count.unwrap_or(1).min(1000) as i32),
                    },
                )
            }
            PageAction::ScrollReset => {
                let Some(tab_id) = self.effective_keyed_tab() else {
                    return Ok(());
                };
                self.set_page_hints_for_tab(tab_id, None);
                self.ask_page_for_tab(tab_id, AutomationRequest::ScrollReset)
            }
            PageAction::Captcha { op } => {
                let Some(tab_id) = self.effective_keyed_tab() else {
                    return Ok(());
                };
                if op == CaptchaOp::Answer {
                    self.ask_page_mode_changing(tab_id, AutomationRequest::CaptchaAction { action: op })
                } else {
                    self.ask_page_for_tab(tab_id, AutomationRequest::CaptchaAction { action: op })
                }
            }
            PageAction::CaptchaFill { text } => self.ask_page(AutomationRequest::CaptchaFill { text }),
        }
    }

    /// Acts on an answer from `tab_id`'s Automation World.
    pub fn feed_automation_response(&self, tab_id: TabId, response: AutomationResponse) {
        let is_unsolicited_scroll_focus = matches!(
            response,
            AutomationResponse::ScrollFocus {
                reason: Some(ref r),
                ..
            } if matches!(r.as_str(), "sync" | "auto_clear" | "scroll")
        );
        if !is_unsolicited_scroll_focus
            && !matches!(
                response,
                AutomationResponse::PageMoved { .. }
                    | AutomationResponse::PageYank { .. }
                    | AutomationResponse::GlanceLinkBox { .. }
                    | AutomationResponse::MediaHover { .. }
                    | AutomationResponse::MediaHoverEnd
                    | AutomationResponse::MediaSnapshot { .. }
                    | AutomationResponse::PipHover { .. }
                    | AutomationResponse::PipHoverEnd
                    | AutomationResponse::PrintRequested
                    | AutomationResponse::PipVideoGone
                    | AutomationResponse::HorizontalScrollability { .. }
                    | AutomationResponse::PageSerialized { .. }
                    | AutomationResponse::PrintSnapshot { .. }
                    | AutomationResponse::PdfPrintCapture { .. }
                    | AutomationResponse::PdfPrintPages { .. }
                    | AutomationResponse::PdfPrintDocument { .. }
                    | AutomationResponse::PrintLayout { .. }
                    | AutomationResponse::DownloadLinkClick { .. }
                    | AutomationResponse::GlanceOpen { .. }
                    | AutomationResponse::GlanceEscape { .. }
                    | AutomationResponse::CaptchaWatchReport { .. }
                    | AutomationResponse::CaptchaWatchGone { .. }
                    | AutomationResponse::LoginForms { .. }
                    | AutomationResponse::LoginSubmitted { .. }
                    | AutomationResponse::LoginUsernameSubmitted { .. }
                    | AutomationResponse::LoginFieldFocus { .. }
                    | AutomationResponse::LoginFieldBlur
                    | AutomationResponse::FieldFocus { .. }
                    | AutomationResponse::FieldInput { .. }
                    | AutomationResponse::FieldAnchorChanged { .. }
                    | AutomationResponse::FieldBlur
                    | AutomationResponse::FormSubmitted { .. }
                    | AutomationResponse::Readerable { .. }
                    | AutomationResponse::ReaderArticleExtracted { .. }
            )
        {
            self.set_mode_transition_pending(tab_id, false);
        }

        match response {
            AutomationResponse::LoginForms { origin, forms } => self.on_login_forms(tab_id, origin, forms),
            AutomationResponse::LoginSubmitted {
                origin,
                action_origin,
                username,
                password,
                old_password,
                username_field,
                password_field,
            } => self.on_login_submitted(
                tab_id,
                crate::passwords::SubmittedLogin {
                    origin,
                    form_action_origin: action_origin,
                    http_realm: None,
                    username,
                    password,
                    old_password,
                    username_field,
                    password_field,
                },
            ),
            AutomationResponse::LoginUsernameSubmitted { origin, username } => {
                self.on_login_username_step(tab_id, origin, username)
            }
            AutomationResponse::LoginFieldFocus {
                origin,
                role,
                field_ref,
                username_ref,
                password_ref,
                confirm_ref,
                field_box,
                value,
                password_rules,
                max_length,
                context_menu,
            } => self.on_login_field_focus(
                tab_id,
                origin,
                role,
                field_ref,
                username_ref,
                password_ref,
                confirm_ref,
                (
                    field_box.x.round() as i32,
                    field_box.y.round() as i32,
                    field_box.width.round() as i32,
                    field_box.height.round() as i32,
                ),
                value,
                password_rules,
                max_length,
                context_menu,
            ),
            AutomationResponse::LoginFieldBlur => self.on_login_field_blur(tab_id),
            AutomationResponse::LoginContextClear => self.on_login_context_clear(tab_id),
            AutomationResponse::FieldAnchorChanged { field_ref, field_box } => self.on_field_anchor_changed(
                tab_id,
                field_ref,
                (
                    field_box.x.round() as i32,
                    field_box.y.round() as i32,
                    field_box.width.round() as i32,
                    field_box.height.round() as i32,
                ),
            ),
            AutomationResponse::FieldOverlayChanged { field_ref, obscured } => {
                self.on_field_overlay_changed(tab_id, field_ref, obscured)
            }
            AutomationResponse::FieldFocus {
                origin,
                field_box,
                siblings,
                suppress_dropdown,
                field,
            } => self.on_field_focus(
                tab_id,
                origin,
                (
                    field_box.x.round() as i32,
                    field_box.y.round() as i32,
                    field_box.width.round() as i32,
                    field_box.height.round() as i32,
                ),
                field,
                siblings,
                suppress_dropdown,
            ),
            AutomationResponse::FieldInput { field_ref, value } => self.on_field_input(tab_id, field_ref, value),
            AutomationResponse::FieldBlur => self.on_field_blur(tab_id),
            AutomationResponse::FormSubmitted { origin, fields } => self.on_form_submitted(tab_id, origin, fields),
            AutomationResponse::Targets {
                jump,
                pattern,
                targets,
                captcha_tokens,
                captcha_areas,
                viewport,
            } => self.on_targets(
                tab_id,
                TargetsUpdate {
                    jump,
                    pattern,
                    targets,
                    captcha_tokens,
                    captcha_areas,
                    viewport,
                },
            ),
            AutomationResponse::CaptchaAreas {
                areas,
                captcha_tokens,
                viewport,
            } => self.on_captcha_areas(tab_id, areas, captcha_tokens, viewport),
            AutomationResponse::Activated { mode, url, message } => {
                if mode.as_deref() == Some("i") && self.model().vim_mode_enabled {
                    let mut release_steps = Vec::new();
                    {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        let page = state.vim.pages.entry(tab_id).or_default();
                        page.editing = true;
                        page.mode = InputMode::Insert;
                        // Keep staying CAPTCHA labels alive while typing into the challenge's answer field (`CAP-08`).
                        if let Some(hints) = page.page_hints.as_mut() {
                            if hints.staying {
                                hints.switching = false;
                                hints.schedule_poll(CHALLENGE_POLL_MS);
                            } else {
                                if let Some(mut pad) = hints.cursor_pad.take() {
                                    release_steps = pad.release_if_held();
                                }
                                page.page_hints = None;
                            }
                        }
                        page.visual_caret = None;
                    }
                    self.dispatch_pointer_for_tab(tab_id, &release_steps);
                    self.sync_published_vim_state();
                }
                if let Some(url) = url {
                    let _ = self.invoke(Command::TabNew {
                        url: Some(url),
                        after: Some(tab_id),
                        activate: false,
                    });
                }
                if let Some(message) = message {
                    eprintln!("zendia: automation: {message}");
                }
            }
            AutomationResponse::Press { x, y, ctrl } => {
                if let Some(source) = self.current_tab_source() {
                    let _ = source.click_at_with_modifiers(tab_id, f64::from(x), f64::from(y), ctrl);
                }
                // After a challenge press, ensure the top window keeps keyboard focus (`ZendiaJumpContent:1264`, `CAP-07`).
                let is_staying = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state
                        .vim
                        .pages
                        .get(&tab_id)
                        .and_then(|p| p.page_hints.as_ref())
                        .is_some_and(|h| h.staying)
                };
                if is_staying {
                    let _ = self.ask_page_for_tab(tab_id, AutomationRequest::RefocusTop);
                }
            }
            AutomationResponse::VisualState {
                active,
                yanked,
                copied_by_page,
                caret,
                land,
                flash,
            } => self.on_visual_state(
                tab_id,
                VisualStateUpdate {
                    active,
                    yanked,
                    copied_by_page,
                    caret,
                    land,
                    flash,
                },
            ),
            AutomationResponse::ExplicitInsert => {
                {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let page = state.vim.pages.entry(tab_id).or_default();
                    page.explicit_insert = true;
                    page.mode = InputMode::Insert;
                    page.page_hints = None;
                    page.visual_caret = None;
                }
                self.sync_published_vim_state();
            }
            AutomationResponse::EditableFocus { editing } => {
                self.apply_editable_focus(tab_id, editing);
            }
            AutomationResponse::CanvasFocus { focused } => {
                self.apply_canvas_focus(tab_id, focused);
            }
            AutomationResponse::PageMoved { scrolled } => {
                self.bus.publish(Event::PageMoved { tab_id, scrolled });
                if self.effective_keyed_tab() == Some(tab_id) {
                    let _ = self.refresh_page_hints_for_tab(tab_id);
                }
            }
            AutomationResponse::ScrollFocus {
                active,
                rect,
                axis,
                label,
                reason,
            } => {
                self.on_scroll_focus(tab_id, active, rect, axis, label, reason);
            }
            AutomationResponse::PageYank { text, host } => {
                if !text.trim().is_empty() {
                    self.record_yank_from_page(&text, tab_id, Some(host));
                }
            }
            AutomationResponse::CaptchaWatchReport {
                frame_id,
                top,
                url,
                detections,
                state,
            } => {
                let now_ms = crate::yank_webchat_actions::now_unix_ms();
                let (published, handoff, dismiss_hints) = {
                    let mut st = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let prev_active = st
                        .captcha_watch
                        .last_for(tab_id)
                        .is_some_and(Self::is_captcha_record_active);
                    let (record, _changed) =
                        st.captcha_watch
                            .report(tab_id, &url, &detections, &state, frame_id, top, now_ms);
                    let handoff = Self::captcha_update_from_record(record.as_ref());
                    let next_finding = Self::actionable_captcha_finding(record.as_ref());
                    let prev_finding = st.model.tab_captcha_findings.get(&tab_id).cloned();
                    let published = if next_finding != prev_finding {
                        if let Some(ref text) = next_finding {
                            st.model.tab_captcha_findings.insert(tab_id, text.clone());
                        } else {
                            st.model.tab_captcha_findings.remove(&tab_id);
                        }
                        Some(next_finding)
                    } else {
                        None
                    };
                    let dismiss_hints = Self::should_dismiss_captcha_hints(prev_active, record.as_ref());
                    (published, handoff, dismiss_hints)
                };
                if dismiss_hints {
                    self.dismiss_captcha_hints_for_tab(tab_id);
                }
                if let Some(finding) = published {
                    self.bus.publish(Event::TabCaptchaFindingChanged { tab_id, finding });
                }
                if let Some(source) = self.current_agent_source() {
                    source.on_captcha_state_changed(tab_id, handoff);
                }
            }
            AutomationResponse::CaptchaWatchGone { frame_id } => {
                let now_ms = crate::yank_webchat_actions::now_unix_ms();
                let (published, handoff, dismiss_hints) = {
                    let mut st = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let prev_active = st
                        .captcha_watch
                        .last_for(tab_id)
                        .is_some_and(Self::is_captcha_record_active);
                    let (record, _changed) = st.captcha_watch.drop_frame(tab_id, frame_id, now_ms);
                    let handoff = Self::captcha_update_from_record(record.as_ref());
                    let next_finding = Self::actionable_captcha_finding(record.as_ref());
                    let prev_finding = st.model.tab_captcha_findings.get(&tab_id).cloned();
                    let published = if next_finding != prev_finding {
                        if let Some(ref text) = next_finding {
                            st.model.tab_captcha_findings.insert(tab_id, text.clone());
                        } else {
                            st.model.tab_captcha_findings.remove(&tab_id);
                        }
                        Some(next_finding)
                    } else {
                        None
                    };
                    let dismiss_hints = Self::should_dismiss_captcha_hints(prev_active, record.as_ref());
                    (published, handoff, dismiss_hints)
                };
                if dismiss_hints {
                    self.dismiss_captcha_hints_for_tab(tab_id);
                }
                if let Some(finding) = published {
                    self.bus.publish(Event::TabCaptchaFindingChanged { tab_id, finding });
                }
                if let Some(source) = self.current_agent_source() {
                    source.on_captcha_state_changed(tab_id, handoff);
                }
            }
            AutomationResponse::ReaderMode { active, message } => {
                if let Some(msg) = message {
                    self.show_toast(msg, None, None);
                }
                self.feed_tab_reader_state(tab_id, None, Some(active));
            }
            // Answered to the screenshot tool directly, never through the core.
            AutomationResponse::ElementBox { .. } => {}
            AutomationResponse::Readerable { readerable, .. } => {
                // Only update page readability; never clobber `active` while Zendia's Freya Reader View is open.
                self.feed_tab_reader_state(tab_id, Some(readerable), None);
            }
            AutomationResponse::ReaderArticleExtracted {
                for_simplify,
                ok,
                url,
                title,
                byline,
                site_name,
                excerpt,
                dir,
                lang,
                length,
                content_html,
                blocks,
                scroll_x,
                scroll_y,
                text_plain_doc,
                error,
            } => {
                self.on_reader_article_extracted(
                    tab_id,
                    for_simplify,
                    ok,
                    url,
                    title,
                    byline,
                    site_name,
                    excerpt,
                    dir,
                    lang,
                    length,
                    content_html,
                    blocks,
                    scroll_x,
                    scroll_y,
                    text_plain_doc,
                    error,
                );
            }
            AutomationResponse::Put { ok, text, flash } => {
                if ok {
                    self.flash_page(tab_id, flash, PageFlashKind::Put);
                } else {
                    self.bus.publish(Event::ClipboardCopyRequested { text });
                    self.show_toast("Copied to the clipboard.".to_string(), None, None);
                }
            }
            AutomationResponse::Cycle { index } => {
                let text = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.vim.yank_ring.at(index).map(|entry| entry.text.clone())
                };
                if let Some(text) = text {
                    let _ = self.ask_page_for_tab(
                        tab_id,
                        AutomationRequest::YankPut {
                            text,
                            index,
                            replace: true,
                        },
                    );
                }
            }
            AutomationResponse::AgentResult { .. } | AutomationResponse::UserInput => {}
            AutomationResponse::AgentUiBridge {
                conversation_id,
                page_id,
                action,
                text,
                url,
                tab,
                height,
            } => match action.as_str() {
                "prompt" | "sendPrompt" => {
                    if let Some(msg) = text {
                        let trimmed = msg.trim();
                        if !trimmed.is_empty() {
                            let bounded: String = trimmed.chars().take(8000).collect();
                            let cid = crate::model::ConversationId(conversation_id);
                            if let Some(source) = self.current_agent_source() {
                                let _ = source.ui_bridge_prompt(cid, bounded);
                            } else {
                                let _ = self.handle_agent_send_with_files(Some(cid), None, bounded, Vec::new());
                            }
                        }
                    }
                }
                "open" | "openLink" => {
                    if let Some(u) = url {
                        let trimmed = u.trim();
                        if trimmed.len() >= 7
                            && trimmed.len() <= 8192
                            && (trimmed[..7].eq_ignore_ascii_case("http://")
                                || trimmed.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://")))
                        {
                            let _ = self.invoke(Command::TabNew {
                                url: Some(trimmed.to_string()),
                                after: None,
                                activate: true,
                            });
                        }
                    }
                }
                "focus" | "focusTab" => {
                    if let Some(t) = tab
                        && let Ok(id) = t.trim().trim_start_matches('t').parse::<u64>()
                    {
                        let _ = self.invoke(Command::TabActivate { tab_id: TabId(id) });
                    }
                }
                "height" => {
                    if let Some(raw_h) = height {
                        let clamped = raw_h.clamp(48, 900);
                        let cid = crate::model::ConversationId(conversation_id);
                        let updated = {
                            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                            state
                                .model
                                .conversations
                                .iter_mut()
                                .find(|c| c.id == cid)
                                .and_then(|conv| {
                                    let target_step = conv.steps.iter_mut().rev().find(|step| match &step.kind {
                                        crate::model::StepKind::HtmlPage(p) => {
                                            page_id.as_deref().is_none_or(|pid| p.id == pid)
                                        }
                                        _ => false,
                                    })?;
                                    if let crate::model::StepKind::HtmlPage(page) = &mut target_step.kind
                                        && page.height != clamped
                                    {
                                        page.height = clamped;
                                        Some(conv.clone())
                                    } else {
                                        None
                                    }
                                })
                        };
                        if let Some(conversation) = updated {
                            self.bus.publish(Event::ConversationUpdated { conversation });
                        }
                    }
                }
                _ => {}
            },
            AutomationResponse::DownloadLinkClick { url, force } => {
                self.download_link_clicked(tab_id, url, force);
            }
            AutomationResponse::MediaHover {
                x,
                y,
                width,
                height,
                src,
                item_url,
                stream_urls,
                is_video,
                video_height,
                protected,
                page_dark,
                corner,
            } => self.feed_media_hover(Some(crate::downloads::video::MediaHover {
                tab_id,
                x,
                y,
                width,
                height,
                src: Some(src).filter(|s| !s.is_empty()),
                item_url: Some(item_url).filter(|s| !s.is_empty()),
                stream_urls,
                is_video,
                video_height,
                protected,
                page_dark,
                corner,
            })),
            AutomationResponse::MediaHoverEnd => {
                if self
                    .lock_state()
                    .model
                    .media_hover
                    .as_ref()
                    .is_some_and(|h| h.tab_id == tab_id)
                {
                    self.feed_media_hover(None);
                }
            }
            AutomationResponse::PipHover {
                x,
                y,
                width,
                height,
                duration_secs,
                video_ref,
                page_dark,
            } => {
                self.feed_pip_hover_toggle(Some(crate::pip::PipHoverToggle {
                    tab_id,
                    video_rect: (x, y, width, height),
                    duration_secs,
                    video_ref,
                    page_dark,
                }));
            }
            AutomationResponse::PrintRequested => {
                let already = self
                    .lock_state()
                    .model
                    .print_dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.tab_id == tab_id);
                if !already {
                    let _ = self.open_print_dialog(Some(tab_id));
                }
            }
            AutomationResponse::PipHoverEnd => {
                if self
                    .lock_state()
                    .model
                    .pip_hover_toggle
                    .as_ref()
                    .is_some_and(|h| h.tab_id == tab_id)
                {
                    self.feed_pip_hover_toggle(None);
                }
            }
            AutomationResponse::MediaSnapshot {
                title,
                artist,
                album,
                artwork_src,
                has_media,
                is_playing,
                is_muted,
                has_audio,
                is_background,
                volume,
                position_secs,
                duration_secs,
                is_live,
                playback_rate,
                eligible_pip_count,
                disabled_pip_count,
                has_playing_video,
                has_unmuted_playing_video,
                has_visible_playing_video,
                is_in_pip,
                in_fullscreen,
                video_width,
                video_height,
                has_subtitles,
                subtitles_enabled,
                subtitle_text,
                ..
            } => {
                self.feed_tab_video_info(
                    tab_id,
                    crate::pip::TabVideoInfo {
                        eligible_pip_count,
                        disabled_pip_count,
                        has_playing_video,
                        has_unmuted_playing_video,
                        has_visible_playing_video,
                        is_in_pip,
                        duration_secs,
                        video_size: (video_width > 0 && video_height > 0).then_some((video_width, video_height)),
                    },
                );
                if is_in_pip {
                    self.feed_pip_playback_state(
                        tab_id,
                        is_playing,
                        is_muted,
                        volume,
                        position_secs as f32,
                        duration_secs.map(|d| d as f32),
                        is_live,
                        playback_rate,
                        has_subtitles,
                        subtitles_enabled,
                    );
                    self.feed_pip_subtitle_text(
                        tab_id,
                        if subtitles_enabled {
                            subtitle_text
                        } else {
                            String::new()
                        },
                    );
                }
                let audible_foreground = is_playing && !is_muted && volume > 0.0 && has_audio && !is_background;
                if audible_foreground {
                    let _ = self.feed_tab_media_playback(
                        tab_id,
                        crate::stub::MediaPlaybackUpdate {
                            title,
                            artist,
                            album,
                            artwork_url: artwork_src.map(Some),
                            is_playing: Some(true),
                            is_muted: Some(is_muted),
                            position_secs: Some(position_secs as f32),
                            duration_secs: if is_live {
                                Some(None)
                            } else {
                                Some(duration_secs.map(|d| d as f32))
                            },
                            playback_rate: Some(playback_rate),
                            is_live: is_live.then_some(true),
                            in_fullscreen: Some(in_fullscreen),
                            ..Default::default()
                        },
                    );
                } else if has_media {
                    if !is_playing {
                        self.feed_tab_media_stopped(tab_id, true);
                    }
                    // Only update metadata/position on an existing session without creating a card for paused, muted,
                    // silent, or ambient background media.
                    let _ = self.feed_tab_media_playback(
                        tab_id,
                        crate::stub::MediaPlaybackUpdate {
                            title,
                            artist,
                            album,
                            artwork_url: artwork_src.map(Some),
                            is_playing: Some(is_playing),
                            is_muted: Some(is_muted),
                            position_secs: Some(position_secs as f32),
                            duration_secs: if is_live {
                                Some(None)
                            } else {
                                Some(duration_secs.map(|d| d as f32))
                            },
                            playback_rate: Some(playback_rate),
                            is_live: is_live.then_some(true),
                            in_fullscreen: Some(in_fullscreen),
                            update_only: true,
                            ..Default::default()
                        },
                    );
                } else {
                    self.feed_tab_media_stopped(tab_id, false);
                }
            }
            AutomationResponse::PipVideoGone
            | AutomationResponse::HorizontalScrollability { .. }
            | AutomationResponse::PageSerialized { .. }
            | AutomationResponse::PrintSnapshot { .. }
            | AutomationResponse::PdfPrintCapture { .. }
            | AutomationResponse::PdfPrintPages { .. }
            | AutomationResponse::PdfPrintDocument { .. }
            | AutomationResponse::PrintLayout { .. } => {}
            AutomationResponse::GlanceLinkBox { x, y, width, height } => {
                self.record_glance_link_box(tab_id, crate::split::GlanceOrigin { x, y, width, height });
            }
            AutomationResponse::GlanceOpen { url } => {
                let enabled = self
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .model
                    .settings
                    .glance_enabled;
                if enabled {
                    let _ = self.invoke(Command::GlanceOpen {
                        url,
                        parent_tab_id: Some(tab_id),
                        origin: None,
                    });
                }
            }
            AutomationResponse::GlanceEscape { has_focused } => {
                // Only the page in front hears keys; Zen closes the shown Glance on any page's `<Esc>`.
                let shown = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state
                        .model
                        .glance
                        .as_ref()
                        .is_some_and(|glance| glance.tab_id == tab_id || glance.parent_tab_id == Some(tab_id))
                };
                if shown {
                    let _ = self.invoke(Command::GlanceClose { has_focused });
                }
            }
            AutomationResponse::NeedRuntime
            | AutomationResponse::Ok
            | AutomationResponse::DictationResult { .. }
            | AutomationResponse::WebChatResult { .. }
            | AutomationResponse::Links { .. }
            | AutomationResponse::LinkText { .. }
            | AutomationResponse::DictationText { .. }
            | AutomationResponse::WebChannelToChrome { .. } => {}
            AutomationResponse::Message { text } => eprintln!("zendia: automation: {text}"),
        }
    }

    pub(super) fn clear_page_hints_on_vim_disabled(&self) {
        let mut releases: Vec<(TabId, Vec<PointerStep>)> = Vec::new();
        let mut reset_scroll_tabs: Vec<TabId> = Vec::new();
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            for (&tab_id, page) in state.vim.pages.iter_mut() {
                if let Some(mut hints) = page.page_hints.take()
                    && let Some(mut pad) = hints.cursor_pad.take()
                {
                    let steps = pad.release_if_held();
                    if !steps.is_empty() {
                        releases.push((tab_id, steps));
                    }
                }
                page.visual_caret = None;
                if page.scroll_focus.take().is_some() {
                    reset_scroll_tabs.push(tab_id);
                }
                page.mode_transition_pending = false;
            }
        }
        for (tab_id, steps) in releases {
            self.dispatch_pointer_for_tab(tab_id, &steps);
        }
        for tab_id in reset_scroll_tabs {
            let _ = self.ask_page_for_tab(tab_id, AutomationRequest::ScrollReset);
        }
        self.sync_published_vim_state();
    }

    pub(super) fn dispatch_pointer_for_tab(&self, tab_id: TabId, steps: &[PointerStep]) {
        if steps.is_empty() {
            return;
        }
        if let Some(source) = self.current_tab_source() {
            let _ = source.dispatch_pointer_steps(tab_id, steps);
        }
    }

    /// Asks the effective keyed page's Automation World.
    pub(super) fn ask_page(&self, request: AutomationRequest) -> CommandResult {
        let Some(tab_id) = self.effective_keyed_tab() else {
            return Ok(());
        };
        self.ask_page_for_tab(tab_id, request)
    }

    pub(super) fn ask_page_mode_changing(&self, tab_id: TabId, request: AutomationRequest) -> CommandResult {
        match self.current_tab_source() {
            Some(source) => {
                self.set_mode_transition_pending(tab_id, true);
                let res = source.run_automation(tab_id, request);
                if res.is_err() {
                    self.set_mode_transition_pending(tab_id, false);
                }
                res
            }
            None => Ok(()),
        }
    }

    pub(super) fn ask_page_for_tab(&self, tab_id: TabId, request: AutomationRequest) -> CommandResult {
        match self.current_tab_source() {
            Some(source) => source.run_automation(tab_id, request),
            None => Ok(()),
        }
    }

    fn start_jump(&self, kind: JumpKind, or_page: bool) -> CommandResult {
        let Some(tab_id) = self.effective_keyed_tab() else {
            return Ok(());
        };
        self.start_jump_for_tab(tab_id, kind, or_page)
    }

    fn start_jump_for_tab(&self, tab_id: TabId, kind: JumpKind, or_page: bool) -> CommandResult {
        self.start_jump_for_tab_with_owner(
            tab_id,
            kind,
            or_page,
            matches!(kind, JumpKind::Captcha | JumpKind::Challenge),
        )
    }

    fn start_jump_for_tab_with_owner(
        &self,
        tab_id: TabId,
        kind: JumpKind,
        or_page: bool,
        captcha_owned: bool,
    ) -> CommandResult {
        let page_mode = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .vim
                .pages
                .get(&tab_id)
                .map(|p| p.mode)
                .unwrap_or(InputMode::Normal)
        };
        let extend = kind != JumpKind::Land && page_mode == InputMode::Visual;
        let mut session = PageHintSession::new(tab_id, kind, extend);
        session.or_page = or_page;
        session.captcha_owned = captcha_owned;
        session.awaiting = Some(String::new());
        self.set_page_hints_for_tab(tab_id, Some(session));
        if kind == JumpKind::Captcha {
            let _ = self.ask_page_for_tab(tab_id, AutomationRequest::RefocusTop);
        }
        self.ask_page_for_tab(
            tab_id,
            AutomationRequest::JumpScan {
                jump: kind,
                pattern: String::new(),
                top_only: false,
                include_fields: false,
                watch_mutations: false,
            },
        )
    }

    /// The page moved: the visual mode cursor and a jump's targets are found again where they are now.
    fn refresh_page_hints(&self) -> CommandResult {
        let Some(tab_id) = self.effective_keyed_tab() else {
            return Ok(());
        };
        self.refresh_page_hints_for_tab(tab_id)
    }

    fn refresh_page_hints_for_tab(&self, tab_id: TabId) -> CommandResult {
        let in_visual = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .vim
                .pages
                .get(&tab_id)
                .is_some_and(|p| p.mode == InputMode::Visual)
        };
        if in_visual {
            self.ask_page_for_tab(tab_id, AutomationRequest::Caret)?;
        }
        let request = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(page) = state.vim.pages.get_mut(&tab_id) else {
                return Ok(());
            };
            let Some(session) = page.page_hints.as_mut() else {
                return Ok(());
            };
            if session.cursor_pad.is_some() {
                return Ok(());
            }
            if session.awaiting.is_some() {
                session.refresh_queued = true;
                drop(state);
                self.sync_published_vim_state();
                return Ok(());
            }
            session.refresh_queued = false;
            session.awaiting = Some(session.pattern.clone());
            AutomationRequest::JumpScan {
                jump: session.kind,
                pattern: session.pattern.clone(),
                top_only: false,
                include_fields: false,
                watch_mutations: false,
            }
        };
        self.sync_published_vim_state();
        self.ask_page_for_tab(tab_id, request)
    }

    fn poll_page_hints(&self, seq: Option<u64>) -> CommandResult {
        let Some(tab_id) = self.effective_keyed_tab() else {
            return Ok(());
        };
        self.poll_page_hints_for_tab(tab_id, seq)
    }

    fn poll_page_hints_for_tab(&self, tab_id: TabId, seq: Option<u64>) -> CommandResult {
        let req = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(page) = state.vim.pages.get_mut(&tab_id) else {
                return Ok(());
            };
            let Some(session) = page.page_hints.as_mut() else {
                return Ok(());
            };
            if let Some(expected) = seq
                && session.poll_seq != expected
            {
                return Ok(());
            }
            if let Some(pad) = session.cursor_pad.as_ref() {
                if !pad.watches_captcha {
                    return Ok(());
                }
                session.schedule_poll(CHALLENGE_POLL_MS);
                Some(AutomationRequest::CaptchaAreas)
            } else if session.staying {
                session.schedule_poll(CHALLENGE_POLL_MS);
                if session.awaiting.is_some() {
                    None
                } else {
                    session.awaiting = Some(String::new());
                    Some(AutomationRequest::JumpScan {
                        jump: session.kind,
                        pattern: String::new(),
                        top_only: false,
                        include_fields: false,
                        watch_mutations: false,
                    })
                }
            } else {
                None
            }
        };
        self.sync_published_vim_state();
        if let Some(request) = req {
            self.ask_page_for_tab(tab_id, request)?;
        }
        Ok(())
    }

    fn clear_page_hint_notice(&self, seq: u64) -> CommandResult {
        let Some(tab_id) = self.effective_keyed_tab() else {
            return Ok(());
        };
        let changed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(session) = state.vim.pages.get_mut(&tab_id).and_then(|p| p.page_hints.as_mut())
                && session.notice_seq == seq
            {
                session.notice = None;
                if let Some(pad) = session.cursor_pad.as_mut() {
                    pad.notice = None;
                }
                true
            } else {
                false
            }
        };
        if changed {
            self.sync_published_vim_state();
        }
        Ok(())
    }

    fn on_captcha_areas(
        &self,
        tab_id: TabId,
        areas: Vec<ViewportRect>,
        captcha_tokens: u32,
        viewport: Option<(f32, f32)>,
    ) {
        let mut session = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.vim.pages.get(&tab_id).and_then(|p| p.page_hints.clone())
        };
        let Some(current) = session.as_mut() else {
            return;
        };
        if let Some(vp) = viewport {
            current.viewport = vp;
        }
        current.captcha_areas = areas.clone();
        if let Some(drag) = current.pending_cursor_drag.take() {
            let found = !areas.is_empty();
            let staying = current.staying;
            let init_steps = current.open_cursor_pad(PointerPadOptions {
                areas,
                viewport: current.viewport,
                drag,
                grab: None,
                grab_rect: None,
                slider: false,
                track: None,
                piece: None,
                lattice: None,
                banner: if found {
                    String::new()
                } else {
                    NO_CAPTCHA_CURSOR_BANNER.to_string()
                },
                can_verify: staying || found,
                watches_captcha: staying || found,
                standalone: false,
                click_order: false,
            });
            self.set_page_hints_for_tab(tab_id, session);
            let _ = self.ask_page_for_tab(tab_id, AutomationRequest::RefocusTop);
            self.dispatch_pointer_for_tab(tab_id, &init_steps);
            return;
        }
        if current.staying && current.tokens_recorded && captcha_tokens > current.initial_tokens {
            self.set_page_hints_for_tab(tab_id, None);
            return;
        }
        let mut pad_closed = false;
        let mut release_steps = Vec::new();
        if let Some(pad) = current.cursor_pad.as_mut()
            && pad.watches_captcha
            && pad.holding.is_none()
        {
            let still_there = areas
                .iter()
                .any(|now| pad.areas.iter().any(|prev| rects_meet(*now, *prev)));
            pad.gone_polls = if still_there { 0 } else { pad.gone_polls + 1 };
            if pad.gone_polls >= VACANT_POLLS {
                release_steps = pad.release_if_held();
                pad_closed = true;
            }
        }
        self.dispatch_pointer_for_tab(tab_id, &release_steps);
        if pad_closed {
            let standalone = current.cursor_pad.as_ref().is_some_and(|p| p.standalone);
            current.cursor_pad = None;
            if standalone {
                self.set_page_hints_for_tab(tab_id, None);
            } else {
                current.schedule_poll(CHALLENGE_SETTLE_MS);
                self.set_page_hints_for_tab(tab_id, session);
                let _ = self.refresh_page_hints_for_tab(tab_id);
            }
            return;
        }
        self.set_page_hints_for_tab(tab_id, session);
    }

    fn on_targets(&self, tab_id: TabId, update: TargetsUpdate) {
        let TargetsUpdate {
            jump,
            pattern,
            targets,
            captcha_tokens,
            captcha_areas,
            viewport,
        } = update;
        if jump == JumpKind::Inputs {
            let mut fields = PageHintSession::new(tab_id, JumpKind::Inputs, false);
            fields.set_targets(targets);
            self.set_page_hints_for_tab(tab_id, Some(fields));
            return;
        }
        if jump == JumpKind::Scrollers {
            let mut scrollers = PageHintSession::new(tab_id, JumpKind::Scrollers, false);
            if let Some(vp) = viewport
                && vp.0 > 0.0
                && vp.1 > 0.0
            {
                scrollers.viewport = vp;
            }
            scrollers.set_targets(targets);
            self.set_page_hints_for_tab(tab_id, Some(scrollers));
            return;
        }
        let mut session = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.vim.pages.get(&tab_id).and_then(|p| p.page_hints.clone())
        };
        let Some(current) = session.as_mut() else {
            self.bus.publish(Event::PopupTargetsUpdated { tab_id, targets });
            return;
        };
        if current.tab_id != tab_id || current.kind != jump {
            return;
        }
        if let Some(vp) = viewport
            && vp.0 > 0.0
            && vp.1 > 0.0
        {
            current.viewport = vp;
        }
        if !captcha_areas.is_empty() || matches!(jump, JumpKind::Captcha | JumpKind::Challenge) {
            current.captcha_areas = captcha_areas.clone();
        }
        let first_scan =
            !current.tokens_recorded && current.items.is_empty() && current.pattern.is_empty() && pattern.is_empty();
        if !current.tokens_recorded {
            current.initial_tokens = captcha_tokens;
            current.tokens_recorded = true;
        } else if current.staying && captcha_tokens > current.initial_tokens {
            // Solved: a token field filled or widget gained a solved mark (`CAP-02`, `CAP-03`).
            self.set_page_hints_for_tab(tab_id, None);
            return;
        }

        // Initial `gc` with 0 labelable targets falls back to `jump.hints` (`orPage`) or opens `PointerPad` (`CAP-03`, `CAP-05`).
        if first_scan && jump == JumpKind::Captcha && targets.is_empty() {
            current.awaiting = None;
            let found = !captcha_areas.is_empty();
            if !found && current.or_page {
                let _ = self.start_jump_for_tab_with_owner(tab_id, JumpKind::Hints, false, true);
                return;
            }
            let init_steps = current.open_cursor_pad(PointerPadOptions {
                areas: captcha_areas,
                viewport: current.viewport,
                drag: false,
                grab: None,
                grab_rect: None,
                slider: false,
                track: None,
                piece: None,
                lattice: None,
                banner: if found {
                    String::new()
                } else {
                    NO_CAPTCHA_CURSOR_BANNER.to_string()
                },
                can_verify: found,
                watches_captcha: found,
                standalone: true,
                click_order: false,
            });
            self.set_page_hints_for_tab(tab_id, session);
            self.dispatch_pointer_for_tab(tab_id, &init_steps);
            return;
        }

        let was_switching = current.switching;
        current.switching = false;
        if first_scan || current.awaiting.as_deref() == Some(pattern.as_str()) && pattern == current.pattern {
            current.awaiting = None;
            current.set_targets(targets);
        } else {
            current.answer(&pattern, targets);
        }

        if current.staying {
            if current.items.is_empty() {
                // Only count vacant polls once the initial scan or transition has begun (`VACANT_POLLS = 3`).
                if !was_switching {
                    current.vacant_polls = current.vacant_polls.saturating_add(1);
                }
                if current.vacant_polls >= VACANT_POLLS {
                    self.set_page_hints_for_tab(tab_id, None);
                    return;
                }
            } else {
                current.vacant_polls = 0;
            }
        } else if current.kind.labels_at_once() && current.items.is_empty() {
            self.set_page_hints_for_tab(tab_id, None);
            return;
        }

        let pending_purpose = current.pending_purpose.take();
        let refresh_needed = std::mem::take(&mut current.refresh_queued);
        let queued: Vec<HintKey> = current.queued.drain(..).collect();
        self.set_page_hints_for_tab(tab_id, session);

        if let Some(purposes) = pending_purpose {
            let _ = self.complete_purpose_after_reread(tab_id, &purposes);
        }
        for key in queued {
            let _ = self.feed_page_hint_for_tab(tab_id, key);
        }
        if refresh_needed {
            let _ = self.refresh_page_hints_for_tab(tab_id);
        }
    }

    fn feed_page_hint(&self, key: HintKey) -> CommandResult {
        let Some(tab_id) = self.effective_keyed_tab() else {
            return Ok(());
        };
        self.feed_page_hint_for_tab(tab_id, key)
    }

    fn feed_page_hint_for_tab(&self, tab_id: TabId, key: HintKey) -> CommandResult {
        let (outcome, session) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(page) = state.vim.pages.get_mut(&tab_id) else {
                return Ok(());
            };
            let Some(session) = page.page_hints.as_mut() else {
                return Ok(());
            };
            let outcome = session.feed(key);
            (outcome, page.page_hints.clone())
        };
        let Some(session) = session else {
            return Ok(());
        };
        match outcome {
            HintOutcome::Pick { id, new_tab } => {
                if let Some(item) = session.items.iter().find(|i| i.id == id).cloned()
                    && item.challenge
                    && session.supports_challenge()
                {
                    return self.pick_in_challenge(tab_id, item, new_tab, false);
                }
                self.set_page_hints_for_tab(tab_id, None);
                self.ask_page_mode_changing(
                    session.tab_id,
                    AutomationRequest::JumpPick {
                        id,
                        new_tab,
                        extend: session.extend,
                    },
                )
            }
            HintOutcome::PressPurpose { purposes } => self.press_purpose_in_challenge(tab_id, purposes),
            HintOutcome::OpenCursor { drag } => self.open_cursor_from_labels(tab_id, drag),
            HintOutcome::CursorAct { outcome } => self.apply_cursor_outcome(tab_id, outcome),
            HintOutcome::Ask { pattern } => {
                self.sync_published_vim_state();
                self.ask_page_for_tab(
                    session.tab_id,
                    AutomationRequest::JumpScan {
                        jump: session.kind,
                        pattern,
                        top_only: false,
                        include_fields: false,
                        watch_mutations: false,
                    },
                )
            }
            HintOutcome::Changed => {
                self.sync_published_vim_state();
                Ok(())
            }
            HintOutcome::Finished | HintOutcome::FinishedPassingKey => {
                self.set_page_hints_for_tab(tab_id, None);
                Ok(())
            }
            HintOutcome::Ignored => Ok(()),
        }
    }

    fn pick_in_challenge(
        &self,
        tab_id: TabId,
        item: PageHintItem,
        new_tab: bool,
        is_purpose_press: bool,
    ) -> CommandResult {
        let mut open_pad_steps: Option<Vec<PointerStep>> = None;
        let mut need_transition_scan = false;
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(page) = state.vim.pages.get_mut(&tab_id) else {
                return Ok(());
            };
            let Some(session) = page.page_hints.as_mut() else {
                return Ok(());
            };
            let first = !session.staying;
            if first {
                for each in &session.items {
                    if each.challenge
                        && let Some(lbl) = each.label.as_ref()
                    {
                        session.kept.insert(each.id.clone(), lbl.clone());
                    }
                }
                session.staying = true;
                session.kind = JumpKind::Challenge;
                session.switching = true;
            }
            session.typed.clear();
            if item.purpose.as_deref() == Some("reload") {
                session.board_places = None;
                session.kept.clear();
            }

            let board = if is_purpose_press {
                None
            } else {
                session.board_of(&item)
            };
            let hold = !is_purpose_press
                && (item.drag || new_tab || board.as_ref().is_some_and(|(places, pieces)| places.len() > *pieces));
            if hold || (item.picture && !is_purpose_press) {
                session.switching = false;
                if hold {
                    let slider = item.slider && board.is_none();
                    let shown_pictures: Vec<ViewportRect> = session
                        .items
                        .iter()
                        .filter(|each| each.picture && each.challenge && each.id != item.id)
                        .map(|each| each.rect)
                        .collect();
                    let areas = if !slider && board.is_none() && !shown_pictures.is_empty() {
                        // A piece drawn in the picture needs no places of its own over those of the picture.
                        let (x, y) = middle(item.rect);
                        let mut a = shown_pictures;
                        if !a
                            .iter()
                            .any(|p| x >= p.x && x <= p.x + p.width && y >= p.y && y <= p.y + p.height)
                        {
                            a.push(item.rect);
                        }
                        a
                    } else if slider {
                        let around_handle = session.captcha_areas.iter().copied().find(|a| {
                            let c = middle(item.rect);
                            c.0 >= a.x && c.0 <= a.x + a.width && c.1 >= a.y && c.1 <= a.y + a.height
                        });
                        if around_handle.is_some_and(|a| a.y < item.rect.y - 40.0) {
                            session.captcha_areas.clone()
                        } else {
                            let along = item.track.unwrap_or(item.rect);
                            let puzzle_above = shown_pictures.into_iter().find(|p| {
                                p.y + p.height <= item.rect.y + 24.0
                                    && p.x < along.x + along.width
                                    && p.x + p.width > along.x
                            });
                            let mut left = item.rect.x.min(along.x);
                            let mut right = (item.rect.x + item.rect.width).max(along.x + along.width);
                            let mut top = item.rect.y.min(along.y);
                            let mut bottom = (item.rect.y + item.rect.height).max(along.y + along.height);
                            if let Some(p) = puzzle_above {
                                left = left.min(p.x);
                                right = right.max(p.x + p.width);
                                top = top.min(p.y);
                                bottom = bottom.max(p.y + p.height);
                            }
                            vec![ViewportRect {
                                x: left,
                                y: top,
                                width: right - left,
                                height: bottom - top,
                            }]
                        }
                    } else if !session.captcha_areas.is_empty() {
                        session.captcha_areas.clone()
                    } else {
                        vec![item.rect]
                    };
                    let piece = if item.slider { session.piece_of(&item) } else { None };
                    open_pad_steps = Some(session.open_cursor_pad(PointerPadOptions {
                        areas,
                        viewport: session.viewport,
                        drag: true,
                        grab: Some(middle(item.rect)),
                        grab_rect: Some(item.rect),
                        slider,
                        track: item.track,
                        piece,
                        lattice: board.map(|(places, _)| places),
                        banner: String::new(),
                        can_verify: true,
                        watches_captcha: true,
                        standalone: false,
                        click_order: false,
                    }));
                } else {
                    open_pad_steps = Some(session.open_cursor_pad(PointerPadOptions {
                        areas: vec![item.rect],
                        viewport: session.viewport,
                        drag: false,
                        grab: None,
                        grab_rect: None,
                        slider: false,
                        track: None,
                        piece: None,
                        lattice: None,
                        banner: String::new(),
                        can_verify: true,
                        watches_captcha: true,
                        standalone: false,
                        click_order: true,
                    }));
                }
            } else {
                session.schedule_poll(CHALLENGE_SETTLE_MS);
                if first && item.kind != "field" {
                    need_transition_scan = true;
                    session.awaiting = Some(String::new());
                }
            }
        }
        self.sync_published_vim_state();
        if let Some(steps) = open_pad_steps {
            self.dispatch_pointer_for_tab(tab_id, &steps);
            return Ok(());
        }
        self.ask_page_mode_changing(
            tab_id,
            AutomationRequest::JumpPick {
                id: item.id,
                new_tab: false,
                extend: false,
            },
        )?;
        if need_transition_scan {
            self.ask_page_for_tab(
                tab_id,
                AutomationRequest::JumpScan {
                    jump: JumpKind::Challenge,
                    pattern: String::new(),
                    top_only: false,
                    include_fields: false,
                    watch_mutations: false,
                },
            )?;
        }
        Ok(())
    }

    fn press_purpose_in_challenge(&self, tab_id: TabId, purposes: Vec<String>) -> CommandResult {
        let found = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let session = state.vim.pages.get(&tab_id).and_then(|p| p.page_hints.as_ref());
            session.and_then(|s| {
                purposes.iter().find_map(|p| {
                    s.items
                        .iter()
                        .find(|each| each.purpose.as_deref() == Some(p.as_str()))
                        .cloned()
                })
            })
        };
        if let Some(target) = found {
            return self.pick_in_challenge(tab_id, target, false, true);
        }
        // Re-read once before flashing `"no <purpose> here"` (`ZendiaJumpContent:1106-1117`, `CAP-04`).
        let scan_kind = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(session) = state.vim.pages.get_mut(&tab_id).and_then(|p| p.page_hints.as_mut()) else {
                return Ok(());
            };
            session.pending_purpose = Some(purposes);
            session.awaiting = Some(String::new());
            session.kind
        };
        self.sync_published_vim_state();
        self.ask_page_for_tab(
            tab_id,
            AutomationRequest::JumpScan {
                jump: scan_kind,
                pattern: String::new(),
                top_only: false,
                include_fields: false,
                watch_mutations: false,
            },
        )
    }

    fn complete_purpose_after_reread(&self, tab_id: TabId, purposes: &[String]) -> CommandResult {
        let found = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(session) = state.vim.pages.get_mut(&tab_id).and_then(|p| p.page_hints.as_mut()) else {
                return Ok(());
            };
            let item = purposes.iter().find_map(|p| {
                session
                    .items
                    .iter()
                    .find(|each| each.purpose.as_deref() == Some(p.as_str()))
                    .cloned()
            });
            if item.is_none() {
                session.flash_staying_notice(PageHintSession::missing_purpose_notice(purposes));
            }
            item
        };
        self.sync_published_vim_state();
        if let Some(target) = found {
            return self.pick_in_challenge(tab_id, target, false, true);
        }
        Ok(())
    }

    fn open_cursor_from_labels(&self, tab_id: TabId, drag: bool) -> CommandResult {
        let (steps, need_areas_scan) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(session) = state.vim.pages.get_mut(&tab_id).and_then(|p| p.page_hints.as_mut()) else {
                return Ok(());
            };
            if session.captcha_areas.is_empty() && !session.staying {
                session.pending_cursor_drag = Some(drag);
                (Vec::new(), true)
            } else {
                let areas = session.captcha_areas.clone();
                let staying = session.staying;
                let found = !areas.is_empty();
                let steps = session.open_cursor_pad(PointerPadOptions {
                    areas,
                    viewport: session.viewport,
                    drag,
                    grab: None,
                    grab_rect: None,
                    slider: false,
                    track: None,
                    piece: None,
                    lattice: None,
                    banner: if found {
                        String::new()
                    } else {
                        NO_CAPTCHA_CURSOR_BANNER.to_string()
                    },
                    can_verify: staying || found,
                    watches_captcha: staying || found,
                    standalone: false,
                    click_order: false,
                });
                (steps, false)
            }
        };
        self.sync_published_vim_state();
        if need_areas_scan {
            return self.ask_page_for_tab(tab_id, AutomationRequest::CaptchaAreas);
        }
        let _ = self.ask_page_for_tab(tab_id, AutomationRequest::RefocusTop);
        self.dispatch_pointer_for_tab(tab_id, &steps);
        Ok(())
    }

    fn apply_cursor_outcome(&self, tab_id: TabId, outcome: PadStepOutcome) -> CommandResult {
        self.dispatch_pointer_for_tab(tab_id, &outcome.steps);
        let mut run_purpose: Option<Vec<String>> = None;
        let mut run_standalone_verify = false;
        let mut need_resume_refresh = false;
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(page) = state.vim.pages.get_mut(&tab_id) else {
                return Ok(());
            };
            let Some(session) = page.page_hints.as_mut() else {
                return Ok(());
            };
            if outcome.flash_click {
                session.flash_cursor_click();
            }
            if outcome.check_soon && !outcome.finished {
                session.schedule_poll(WATCH_AFTER_CLICK_MS);
            }
            if outcome.finished {
                let standalone = session.cursor_pad.as_ref().is_some_and(|p| p.standalone);
                session.cursor_pad = None;
                if let Some(purposes) = outcome.trigger_purpose {
                    run_purpose = Some(purposes.into_iter().map(str::to_string).collect());
                } else if outcome.trigger_verify {
                    if standalone {
                        run_standalone_verify = true;
                        page.page_hints = None;
                    } else {
                        run_purpose = Some(vec!["verify".to_string()]);
                    }
                } else if standalone {
                    page.page_hints = None;
                } else if session.staying {
                    session.schedule_poll(CHALLENGE_SETTLE_MS);
                    need_resume_refresh = true;
                } else {
                    need_resume_refresh = true;
                }
            }
        }
        self.sync_published_vim_state();
        if run_standalone_verify {
            return self.ask_page_for_tab(
                tab_id,
                AutomationRequest::CaptchaAction {
                    action: CaptchaOp::Verify,
                },
            );
        }
        if let Some(purposes) = run_purpose {
            return self.press_purpose_in_challenge(tab_id, purposes);
        }
        if need_resume_refresh {
            let _ = self.refresh_page_hints_for_tab(tab_id);
        }
        Ok(())
    }

    fn on_visual_state(&self, tab_id: TabId, update: VisualStateUpdate) {
        let VisualStateUpdate {
            active,
            yanked,
            copied_by_page,
            caret,
            land,
            flash,
        } = update;
        if !self.model().vim_mode_enabled {
            return;
        }
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let page = state.vim.pages.entry(tab_id).or_default();
            page.visual_caret = if active { caret } else { None };
            if active && page.mode != InputMode::Visual {
                page.mode = InputMode::Visual;
                page.explicit_insert = false;
            } else if !active && page.mode == InputMode::Visual {
                page.mode = InputMode::Normal;
            }
        }
        self.sync_published_vim_state();
        if let Some(text) = yanked
            && !text.is_empty()
        {
            self.record_yank_from_page(&text, tab_id, None);
            if !copied_by_page {
                self.bus.publish(Event::ClipboardCopyRequested { text });
            }
        }
        if !flash.is_empty() {
            self.flash_page(tab_id, flash, PageFlashKind::Yank);
        }
        if land {
            let _ = self.start_jump_for_tab(tab_id, JumpKind::Land, false);
        }
    }

    fn on_scroll_focus(
        &self,
        tab_id: TabId,
        active: bool,
        rect: Option<ViewportRect>,
        axis: Option<String>,
        label: Option<String>,
        reason: Option<String>,
    ) {
        if !self.model().vim_mode_enabled {
            return;
        }
        let reason_str = reason.as_deref().unwrap_or("");
        let axis_str = axis.unwrap_or_else(|| "y".to_string());
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if active && let Some(rect) = rect {
                let is_lock = reason_str == "lock";
                let is_scroll = reason_str == "scroll";
                let next_seq = if is_lock || is_scroll {
                    state.vim.scroll_focus_seq = state.vim.scroll_focus_seq.wrapping_add(1).max(1);
                    Some(state.vim.scroll_focus_seq)
                } else {
                    None
                };
                let page = state.vim.pages.entry(tab_id).or_default();
                let (prev_lock, prev_scroll) = page
                    .scroll_focus
                    .as_ref()
                    .map_or((0, 0), |f| (f.lock_seq, f.scroll_seq));
                let lock_seq = if is_lock {
                    next_seq.unwrap_or(prev_lock)
                } else {
                    prev_lock
                };
                let scroll_seq = if is_scroll {
                    next_seq.unwrap_or(prev_scroll)
                } else {
                    prev_scroll
                };
                page.scroll_focus = Some(PageScrollFocus {
                    tab_id,
                    rect,
                    axis: axis_str.clone(),
                    lock_seq,
                    scroll_seq,
                });
            } else if !active && reason_str != "none" {
                let page = state.vim.pages.entry(tab_id).or_default();
                page.scroll_focus = None;
            }
        }
        self.sync_published_vim_state();

        match reason_str {
            "lock" if active => {
                let target_name = label
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("region");
                let desc = match axis_str.as_str() {
                    "x" => "Horizontal scroll · zz or Esc to reset",
                    "xy" => "Scroll in any direction · zz or Esc to reset",
                    _ => "Press zz or Esc to return to page",
                };
                self.show_scroll_toast(format!("Scroll focused on {target_name}"), Some(desc.to_string()), 2200);
            }
            "reset" => {
                self.show_scroll_toast("Scroll focus reset to page".to_string(), None, 1800);
            }
            "none" => {
                self.show_scroll_toast("No other scrollable area on this page".to_string(), None, 1800);
            }
            "already_page" => {
                self.show_scroll_toast("Already scrolling the page".to_string(), None, 1500);
            }
            _ => {}
        }
    }

    fn show_scroll_toast(&self, message: String, description: Option<String>, timeout_ms: u64) {
        let dismissed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(prev_id) = state.vim.scroll_toast_id.take() {
                let before = state.model.toasts.len();
                state.model.toasts.retain(|t| t.id != prev_id);
                (state.model.toasts.len() != before).then_some(prev_id)
            } else {
                None
            }
        };
        if let Some(toast_id) = dismissed {
            self.bus.publish(Event::ToastDismissed { toast_id });
        }
        let id = self.show_toast_with_description(message, description, None, Some(timeout_ms));
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.vim.scroll_toast_id = Some(id);
    }

    fn flash_page(&self, tab_id: TabId, rects: Vec<ViewportRect>, kind: PageFlashKind) {
        let flash = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let serial = state.model.page_flash.as_ref().map_or(1, |flash| flash.serial + 1);
            let flash = PageFlash {
                serial,
                tab_id,
                rects,
                kind,
            };
            state.model.page_flash = Some(flash.clone());
            flash
        };
        self.bus.publish(Event::PageFlashed { flash });
    }

    pub(super) fn set_page_hints_for_tab(&self, tab_id: TabId, hints: Option<PageHintSession>) {
        let mut release_steps = Vec::new();
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let page = state.vim.pages.entry(tab_id).or_default();
            if hints.is_none()
                && let Some(mut prev) = page.page_hints.take()
                && let Some(mut pad) = prev.cursor_pad.take()
            {
                release_steps = pad.release_if_held();
            }
            page.page_hints = hints;
        }
        self.dispatch_pointer_for_tab(tab_id, &release_steps);
        self.sync_published_vim_state();
    }

    pub(super) fn set_visual_caret_for_tab(&self, tab_id: TabId, caret: Option<ViewportRect>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.vim.pages.entry(tab_id).or_default().visual_caret = caret;
        }
        self.sync_published_vim_state();
    }

    /// Whether `record` represents a CAPTCHA that is currently visible and asking the user (not an invisible score
    /// script, sensor, hidden challenge frame, auto-checking spinner, or already-solved widget).
    fn is_captcha_record_active(record: &crate::captcha::CaptchaWatchRecord) -> bool {
        crate::captcha::asks_user(&record.state) || (record.state == "none" && record.asks_on_page())
    }

    /// Returns the UI-facing finding text only when a CAPTCHA is actively shown/asking on the tab.
    fn actionable_captcha_finding(record: Option<&crate::captcha::CaptchaWatchRecord>) -> Option<String> {
        let record = record?;
        Self::is_captcha_record_active(record).then(|| record.text.clone())
    }

    /// Whether the watch update indicates a CAPTCHA just cleared (solved in place or removed from the page) so any
    /// active CAPTCHA jump labels / cursor overlay on that tab should be hidden immediately.
    fn should_dismiss_captcha_hints(prev_active: bool, record: Option<&crate::captcha::CaptchaWatchRecord>) -> bool {
        match record {
            Some(r) if r.state == "solved" => true,
            Some(r) => prev_active && r.state == "none" && !r.asks_on_page(),
            None => prev_active,
        }
    }

    /// Immediately clears any active CAPTCHA-owned jump labels or cursor pad on `tab_id` (releasing any held mouse drag
    /// safely), leaving ordinary user page-jump sessions untouched.
    pub(super) fn dismiss_captcha_hints_for_tab(&self, tab_id: TabId) {
        let should_clear = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .vim
                .pages
                .get(&tab_id)
                .and_then(|p| p.page_hints.as_ref())
                .is_some_and(|session| {
                    session.staying
                        || session.captcha_owned
                        || matches!(session.kind, JumpKind::Captcha | JumpKind::Challenge)
                })
        };
        if should_clear {
            self.set_page_hints_for_tab(tab_id, None);
        }
    }

    fn captcha_update_from_record(
        record: Option<&crate::captcha::CaptchaWatchRecord>,
    ) -> crate::agent_source::CaptchaStateUpdate {
        match record {
            Some(r) => crate::agent_source::CaptchaStateUpdate {
                url: r.url.clone(),
                text: r.text.clone(),
                state: Some(r.state.clone()),
                how: r.how.clone(),
                audio: r.audio.clone(),
                asks_on_page: r.asks_on_page(),
                has_detections: !r.detections.is_empty(),
            },
            None => crate::agent_source::CaptchaStateUpdate::default(),
        }
    }

    /// Returns whether any tab currently holds a deferred subframe drop in [`crate::captcha::CaptchaWatchService`].
    pub fn has_pending_captcha_drops(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.captcha_watch.has_pending_drops()
    }

    /// Expires deferred subframe drops whose `REPLACE_WAIT_MS` window has elapsed and notifies subscribers + `AgentServer`.
    pub fn sweep_expired_captcha_drops(&self) {
        let now_ms = crate::yank_webchat_actions::now_unix_ms();
        let (published, handoffs, dismiss_tabs) = {
            let mut st = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let prev_active_by_tab: std::collections::BTreeMap<TabId, bool> = st
                .captcha_watch
                .all_last()
                .into_iter()
                .map(|(tid, rec)| (tid, Self::is_captcha_record_active(&rec)))
                .collect();
            let expired = st.captcha_watch.sweep_expired_drops(now_ms);
            let mut published = Vec::new();
            let mut handoffs = Vec::new();
            let mut dismiss_tabs = Vec::new();
            for (tab_id, record) in expired {
                let handoff = Self::captcha_update_from_record(record.as_ref());
                let next_finding = Self::actionable_captcha_finding(record.as_ref());
                let prev_finding = st.model.tab_captcha_findings.get(&tab_id).cloned();
                if next_finding != prev_finding {
                    if let Some(ref text) = next_finding {
                        st.model.tab_captcha_findings.insert(tab_id, text.clone());
                    } else {
                        st.model.tab_captcha_findings.remove(&tab_id);
                    }
                    published.push((tab_id, next_finding));
                }
                let prev_active = prev_active_by_tab.get(&tab_id).copied().unwrap_or(false);
                if Self::should_dismiss_captcha_hints(prev_active, record.as_ref()) {
                    dismiss_tabs.push(tab_id);
                }
                handoffs.push((tab_id, handoff));
            }
            (published, handoffs, dismiss_tabs)
        };
        for tab_id in dismiss_tabs {
            self.dismiss_captcha_hints_for_tab(tab_id);
        }
        for (tab_id, finding) in published {
            self.bus.publish(Event::TabCaptchaFindingChanged { tab_id, finding });
        }
        if let Some(source) = self.current_agent_source() {
            for (tab_id, handoff) in handoffs {
                source.on_captcha_state_changed(tab_id, handoff);
            }
        }
    }

    /// Current live CAPTCHA watch snapshot for `tab_id`, if any.
    pub fn captcha_watch_snapshot(&self, tab_id: TabId) -> Option<crate::agent_source::CaptchaStateUpdate> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state
            .captcha_watch
            .last_for(tab_id)
            .map(|r| Self::captcha_update_from_record(Some(r)))
    }

    /// All active tab CAPTCHA watch snapshots (used to hydrate `AgentServer` when it starts lazily).
    pub fn all_captcha_watch_snapshots(&self) -> Vec<(TabId, crate::agent_source::CaptchaStateUpdate)> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state
            .captcha_watch
            .all_last()
            .into_iter()
            .map(|(tab_id, rec)| (tab_id, Self::captcha_update_from_record(Some(&rec))))
            .collect()
    }

    /// Returns the normal-mode key sequence bound to `jump.captcha` (e.g. `gc`), or `None` when Vim mode is off.
    pub fn captcha_jump_key(&self) -> Option<String> {
        let vim_enabled = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.vim_mode_enabled
        };
        if !vim_enabled {
            return None;
        }
        let profile = crate::input_state::active_vim_profile();
        profile
            .bindings
            .iter()
            .find(|b| b.invocation.command == "jump.captcha" && (b.mode.is_none() || b.mode.as_deref() == Some("n")))
            .map(|b| b.keys.to_string())
    }

    /// Starts read-only keyboard jump labels (`jump.captcha` with `or_page: true`) over `tab_id` for the user.
    ///
    /// Returns `false` when Vim mode is disabled so callers fall back to mouse instructions.
    pub fn start_captcha_labels_for_tab(&self, tab_id: TabId) -> bool {
        let vim_enabled = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.vim_mode_enabled
        };
        if !vim_enabled {
            return false;
        }
        self.leave_chrome_mode();
        self.record_panel_focus(None);
        self.request_view(crate::events::ViewRequest::PanelFocusChanged { panel_id: None });
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let page = state.vim.pages.entry(tab_id).or_default();
            page.mode = InputMode::Normal;
            page.explicit_insert = false;
            page.editing = false;
            page.visual_caret = None;
        }
        self.sync_published_vim_state();
        self.start_jump_for_tab(tab_id, JumpKind::Captcha, true).is_ok()
    }

    /// Inspects the readiness and label kind (`captcha`, `cursor`, `page`) of an active jump session on `tab_id`.
    pub fn captcha_label_status_for_tab(&self, tab_id: TabId) -> (bool, Option<&'static str>) {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let Some(session) = state.vim.pages.get(&tab_id).and_then(|p| p.page_hints.as_ref()) else {
            return (true, None);
        };
        let ready = session.awaiting.is_none();
        let kind = if session.cursor_pad.is_some() {
            Some("cursor")
        } else if session.kind == JumpKind::Hints {
            Some("page")
        } else if matches!(session.kind, JumpKind::Captcha | JumpKind::Challenge) {
            Some("captcha")
        } else {
            None
        };
        (ready, kind)
    }

    /// Returns a cloned copy of the active [`PageHintSession`] on `tab_id`, if any (used for shot compositing).
    pub fn page_hints_for_tab(&self, tab_id: TabId) -> Option<PageHintSession> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.vim.pages.get(&tab_id).and_then(|p| p.page_hints.clone())
    }

    /// Starts a vim jump on `tab_id` for the browser subagent, independent of the active tab or vim preference.
    pub fn agent_start_vim_jump(&self, tab_id: TabId, kind: JumpKind, or_page: bool) -> Result<(), String> {
        let exists = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.tab(tab_id).is_some()
        };
        if !exists {
            return Err(format!("tab t{} is not open", tab_id.0));
        }
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let page = state.vim.pages.entry(tab_id).or_default();
            page.mode = InputMode::Normal;
            page.explicit_insert = false;
            page.editing = false;
            page.visual_caret = None;
        }
        self.sync_published_vim_state();
        let result = self.start_jump_for_tab_with_owner(
            tab_id,
            kind,
            or_page,
            matches!(kind, JumpKind::Captcha | JumpKind::Challenge),
        );
        if result.is_err() {
            self.set_page_hints_for_tab(tab_id, None);
        }
        result.map_err(|error| error.to_string())
    }

    /// Sends one key to the active vim label or cursor session on `tab_id`.
    pub fn agent_feed_page_hint_key(&self, tab_id: TabId, key: HintKey) -> CommandResult {
        self.feed_page_hint_for_tab(tab_id, key)
    }

    /// Cancels any active vim label or cursor session on `tab_id`.
    pub fn agent_cancel_page_hints(&self, tab_id: TabId) {
        self.set_page_hints_for_tab(tab_id, None);
    }

    /// Runs one poll for the active vim label or cursor session on `tab_id`.
    pub fn agent_poll_page_hints(&self, tab_id: TabId) -> CommandResult {
        self.poll_page_hints_for_tab(tab_id, None)
    }

    /// Whether `tab_id`'s page currently has a focused editable field in vim mode.
    pub fn agent_vim_editing_for_tab(&self, tab_id: TabId) -> bool {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state
            .vim
            .pages
            .get(&tab_id)
            .is_some_and(|page| page.editing || page.mode == InputMode::Insert)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::captcha::{PadLayoutKind, STAYING_PROMPT};
    use crate::tab_source::{PointerEventKind, TabSource};
    use crate::vim_keys::VimCommand;
    use std::sync::{Arc, Mutex};

    fn target(id: &str, x: f32) -> PageTarget {
        PageTarget {
            id: id.to_string(),
            x,
            y: 10.0,
            width: 40.0,
            height: 20.0,
            kind: "control".to_string(),
            nexts: Vec::new(),
            distance: 0.0,
            href: None,
            challenge: false,
            drag: false,
            slider: false,
            track: None,
            picture: false,
            purpose: None,
            axis: None,
            active: false,
        }
    }

    fn challenge_target(id: &str, x: f32, y: f32, purpose: Option<&str>) -> PageTarget {
        PageTarget {
            challenge: true,
            y,
            purpose: purpose.map(str::to_string),
            ..target(id, x)
        }
    }

    fn vim_core() -> (StubBackend, TabId) {
        let core = StubBackend::new();
        core.invoke(Command::VimSetEnabled { enabled: true }).unwrap();
        let tab_id = core.model().active_tab.unwrap();
        (core, tab_id)
    }

    fn send_hint_key(core: &StubBackend, key: &str) {
        core.invoke(Command::from_name_and_args("page_hint.input", &[("key".to_string(), key.to_string())]).unwrap())
            .unwrap();
    }

    #[test]
    fn hints_open_from_the_page_and_close_on_a_pick() {
        let (core, tab_id) = vim_core();
        core.invoke(Command::from_name_and_args("jump.hints", &[]).unwrap())
            .unwrap();
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Hints,
                pattern: String::new(),
                targets: vec![target("one", 10.0), target("two", 60.0)],
                captcha_tokens: 0,
                captcha_areas: Vec::new(),
                viewport: None,
            },
        );
        let hints = core.model().page_hints.expect("labels are up");
        assert_eq!(hints.items.len(), 2);
        let key = hints.items[1].label.clone().unwrap();
        send_hint_key(&core, &key);
        assert!(core.model().page_hints.is_none());
    }

    #[test]
    fn hints_with_nothing_to_label_end_at_once() {
        let (core, tab_id) = vim_core();
        core.invoke(Command::from_name_and_args("jump.hints", &[]).unwrap())
            .unwrap();
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Hints,
                pattern: String::new(),
                targets: Vec::new(),
                captcha_tokens: 0,
                captcha_areas: Vec::new(),
                viewport: None,
            },
        );
        assert!(core.model().page_hints.is_none());
    }

    #[test]
    fn v_lands_by_label_and_y_yanks() {
        let (core, tab_id) = vim_core();
        core.feed_automation_response(
            tab_id,
            AutomationResponse::VisualState {
                active: true,
                yanked: None,
                copied_by_page: false,
                caret: None,
                land: true,
                flash: Vec::new(),
            },
        );
        assert_eq!(core.model().input_mode, InputMode::Visual);
        assert_eq!(core.model().page_hints.map(|hints| hints.kind), Some(JumpKind::Land));

        core.feed_automation_response(
            tab_id,
            AutomationResponse::VisualState {
                active: false,
                yanked: Some("hello world".to_string()),
                copied_by_page: true,
                caret: None,
                land: false,
                flash: Vec::new(),
            },
        );
        assert_eq!(core.model().input_mode, InputMode::Normal);
        let state = core.state.lock().unwrap();
        assert_eq!(
            state.vim.yank_ring.at(0).map(|entry| entry.text.as_str()),
            Some("hello world")
        );
    }

    #[test]
    fn capital_press_forwards_ctrl_modifier_and_inflight_scroll_queues_refresh() {
        struct MockClickSource {
            clicks: Mutex<Vec<(TabId, f64, f64, bool)>>,
            scans: Mutex<usize>,
        }
        impl TabSource for MockClickSource {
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
            fn click_at_with_modifiers(&self, tab_id: TabId, x: f64, y: f64, ctrl: bool) -> CommandResult {
                self.clicks.lock().unwrap().push((tab_id, x, y, ctrl));
                Ok(())
            }
            fn run_automation(&self, _: TabId, req: AutomationRequest) -> CommandResult {
                if matches!(req, AutomationRequest::JumpScan { .. }) {
                    *self.scans.lock().unwrap() += 1;
                }
                Ok(())
            }
        }

        let (core, tab_id) = vim_core();
        let src = Arc::new(MockClickSource {
            clicks: Mutex::new(Vec::new()),
            scans: Mutex::new(0),
        });
        core.attach_tab_source(Arc::clone(&src) as Arc<dyn TabSource>);

        core.feed_automation_response(
            tab_id,
            AutomationResponse::Press {
                x: 42.0,
                y: 84.0,
                ctrl: true,
            },
        );
        assert_eq!(*src.clicks.lock().unwrap(), vec![(tab_id, 42.0, 84.0, true)]);

        core.invoke(Command::from_name_and_args("jump.hints", &[]).unwrap())
            .unwrap();
        assert_eq!(*src.scans.lock().unwrap(), 1);
        core.feed_automation_response(tab_id, AutomationResponse::PageMoved { scrolled: true });
        assert!(core.model().page_hints.as_ref().unwrap().refresh_queued);
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Hints,
                pattern: String::new(),
                targets: vec![target("one", 10.0)],
                captcha_tokens: 0,
                captcha_areas: Vec::new(),
                viewport: None,
            },
        );
        assert_eq!(*src.scans.lock().unwrap(), 2);
    }

    #[test]
    fn several_fields_are_labeled() {
        let (core, tab_id) = vim_core();
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Inputs,
                pattern: String::new(),
                targets: vec![target("f1", 0.0), target("f2", 50.0)],
                captcha_tokens: 0,
                captcha_areas: Vec::new(),
                viewport: None,
            },
        );
        assert_eq!(core.model().page_hints.map(|hints| hints.kind), Some(JumpKind::Inputs));
    }

    #[test]
    fn captcha_tiles_staying_jump_purpose_notices_and_solved_exit() {
        // Covers `CAP-03`, `CAP-04`, `CAP-08`, `CAP-09`, and the fork's Tiles test scenario (`VimParity.md:577-580`).
        struct MockCaptchaSource {
            picks: Mutex<Vec<String>>,
            pointer_steps: Mutex<Vec<PointerStep>>,
        }
        impl TabSource for MockCaptchaSource {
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
            fn dispatch_pointer_steps(&self, _: TabId, steps: &[PointerStep]) -> CommandResult {
                self.pointer_steps.lock().unwrap().extend_from_slice(steps);
                Ok(())
            }
            fn run_automation(&self, _: TabId, req: AutomationRequest) -> CommandResult {
                if let AutomationRequest::JumpPick { id, .. } = req {
                    self.picks.lock().unwrap().push(id);
                }
                Ok(())
            }
        }

        let (core, tab_id) = vim_core();
        let src = Arc::new(MockCaptchaSource {
            picks: Mutex::new(Vec::new()),
            pointer_steps: Mutex::new(Vec::new()),
        });
        core.attach_tab_source(Arc::clone(&src) as Arc<dyn TabSource>);

        // `gc` labels 3 tiles and verify (`a s d f`) and shows `STAYING_PROMPT`.
        core.invoke(Command::from_name_and_args("jump.captcha", &[]).unwrap())
            .unwrap();
        let tiles = vec![
            challenge_target("t1", 10.0, 20.0, None),
            challenge_target("t2", 60.0, 20.0, None),
            challenge_target("t3", 110.0, 20.0, None),
            challenge_target("ver", 60.0, 90.0, Some("verify")),
        ];
        let area = ViewportRect {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 150.0,
        };
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Captcha,
                pattern: String::new(),
                targets: tiles.clone(),
                captcha_tokens: 0,
                captcha_areas: vec![area],
                viewport: Some((800.0, 600.0)),
            },
        );
        let hints = core.model().page_hints.unwrap();
        let labels: Vec<&str> = hints.items.iter().filter_map(|i| i.label.as_deref()).collect();
        assert_eq!(labels, vec!["a", "s", "d", "f"]);
        assert_eq!(hints.prompt_text(), STAYING_PROMPT);

        // `a`, `s` press two tiles and keep the labels open!
        send_hint_key(&core, "a");
        send_hint_key(&core, "s");
        assert_eq!(*src.picks.lock().unwrap(), vec!["t1", "t2"]);
        assert!(core.model().page_hints.is_some());

        // `<Tab>` re-reads then flashes `"no answer field here"`; `<C-p>` flashes `"no play button here"`.
        send_hint_key(&core, "<Tab>");
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Captcha,
                pattern: String::new(),
                targets: tiles.clone(),
                captcha_tokens: 0,
                captcha_areas: vec![area],
                viewport: Some((800.0, 600.0)),
            },
        );
        assert_eq!(core.model().page_hints.unwrap().prompt_text(), "no answer field here");

        send_hint_key(&core, "<C-p>");
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Captcha,
                pattern: String::new(),
                targets: tiles.clone(),
                captcha_tokens: 0,
                captcha_areas: vec![area],
                viewport: Some((800.0, 600.0)),
            },
        );
        assert_eq!(core.model().page_hints.unwrap().prompt_text(), "no play button here");

        // `<CR>` presses verify (`ver`), and when `captcha_tokens` increments to 1, the staying jump ends!
        send_hint_key(&core, "<CR>");
        assert_eq!(src.picks.lock().unwrap().last().map(String::as_str), Some("ver"));
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Captcha,
                pattern: String::new(),
                targets: tiles,
                captcha_tokens: 1,
                captcha_areas: vec![area],
                viewport: Some((800.0, 600.0)),
            },
        );
        assert!(core.model().page_hints.is_none());
    }

    #[test]
    fn answer_field_yields_to_insert_and_esc_returns_to_staying_labels_and_board_drops_piece() {
        // Covers `CAP-06` (Board `gc, a, s`), `CAP-05` (`.` grid click), and `CAP-08` (`<Esc>` from answer field back to labels).
        struct MockSteps {
            steps: Mutex<Vec<PointerStep>>,
        }
        impl TabSource for MockSteps {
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
            fn dispatch_pointer_steps(&self, _: TabId, steps: &[PointerStep]) -> CommandResult {
                self.steps.lock().unwrap().extend_from_slice(steps);
                Ok(())
            }
        }

        let (core, tab_id) = vim_core();
        let src = Arc::new(MockSteps {
            steps: Mutex::new(Vec::new()),
        });
        core.attach_tab_source(Arc::clone(&src) as Arc<dyn TabSource>);

        // 1. Answer field `<Esc>` returns to staying labels (`CAP-08`).
        core.invoke(Command::from_name_and_args("jump.captcha", &[]).unwrap())
            .unwrap();
        let mut field = challenge_target("ans", 20.0, 40.0, Some("answer"));
        field.kind = "field".to_string();
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Captcha,
                pattern: String::new(),
                targets: vec![field, challenge_target("ver", 20.0, 90.0, Some("verify"))],
                captcha_tokens: 0,
                captcha_areas: vec![ViewportRect {
                    x: 0.0,
                    y: 0.0,
                    width: 200.0,
                    height: 150.0,
                }],
                viewport: Some((800.0, 600.0)),
            },
        );
        send_hint_key(&core, "<Tab>");
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Activated {
                mode: Some("i".to_string()),
                url: None,
                message: None,
            },
        );
        assert_eq!(core.model().input_mode, InputMode::Insert);
        assert!(core.model().page_editing);
        assert!(
            core.model().page_hints.as_ref().is_some_and(|h| h.staying),
            "staying jump stays alive while typing answer"
        );

        // Pressing `<Esc>` in Insert mode (`VimCommand::ModeNormal`) blurs the field and keeps staying labels up!
        core.invoke(Command::Vim(VimCommand::ModeNormal)).unwrap();
        assert_eq!(core.model().input_mode, InputMode::Normal);
        assert!(!core.model().page_editing);
        assert!(
            core.model().page_hints.as_ref().is_some_and(|h| h.staying),
            "labels take the keys back on <Esc>"
        );
        send_hint_key(&core, "<Esc>");
        assert!(core.model().page_hints.is_none());

        // 2. Board (`gc, a, s`): 3 pieces on a 3x3 board -> `a` holds piece 0 and labels 9 places -> `s` drops on place 1 and returns to labels!
        let piece = |id: &str, col: usize, row: usize| PageTarget {
            id: id.to_string(),
            x: 100.0 + col as f32 * 50.0,
            y: 100.0 + row as f32 * 50.0,
            width: 40.0,
            height: 40.0,
            kind: "control".to_string(),
            nexts: Vec::new(),
            distance: 0.0,
            href: None,
            challenge: true,
            drag: false,
            slider: false,
            track: None,
            picture: false,
            purpose: None,
            axis: None,
            active: false,
        };
        core.invoke(Command::from_name_and_args("jump.captcha", &[]).unwrap())
            .unwrap();
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Captcha,
                pattern: String::new(),
                targets: vec![piece("p0", 0, 0), piece("p1", 1, 1), piece("p2", 2, 2)],
                captcha_tokens: 0,
                captcha_areas: vec![ViewportRect {
                    x: 90.0,
                    y: 90.0,
                    width: 170.0,
                    height: 170.0,
                }],
                viewport: Some((800.0, 600.0)),
            },
        );
        send_hint_key(&core, "a");
        let pad = core
            .model()
            .page_hints
            .unwrap()
            .cursor_pad
            .expect("cursor opened on board");
        assert_eq!(pad.shown_layout().unwrap().kind, PadLayoutKind::Board);
        assert_eq!(pad.shown_layout().unwrap().rects.len(), 9);
        send_hint_key(&core, "s");
        assert!(
            core.model().page_hints.unwrap().cursor_pad.is_none(),
            "dropping on board place returns to labels"
        );
        assert_eq!(src.steps.lock().unwrap().last().unwrap().kind, PointerEventKind::Up);
        send_hint_key(&core, "<Esc>");

        // 3. A piece drawn in a picture: its label holds it by its middle, and the grid is the picture's alone.
        let mut one = piece("canvas:piece0", 0, 0);
        one.drag = true;
        let mut picture = challenge_target("canvas", 100.0, 100.0, None);
        (picture.x, picture.y, picture.width, picture.height) = (90.0, 90.0, 400.0, 300.0);
        picture.picture = true;
        let whole = ViewportRect {
            x: 90.0,
            y: 90.0,
            width: 400.0,
            height: 300.0,
        };
        core.invoke(Command::from_name_and_args("jump.captcha", &[]).unwrap())
            .unwrap();
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Captcha,
                pattern: String::new(),
                targets: vec![one, picture],
                captcha_tokens: 0,
                captcha_areas: vec![whole],
                viewport: Some((800.0, 600.0)),
            },
        );
        send_hint_key(&core, "s");
        let pad = core.model().page_hints.unwrap().cursor_pad.expect("the piece is held");
        assert_eq!(pad.holding, Some((120.0, 120.0)));
        assert_eq!(pad.areas, vec![whole]);
        assert_eq!(pad.shown_layout().unwrap().kind, PadLayoutKind::Grid);
    }

    #[test]
    fn live_captcha_watch_updates_model_and_on_demand_cursor_fetches_areas() {
        use zendia_automation::{CaptchaWatchDetection, CaptchaWatchStateReading};

        struct MockWatchSource {
            requests: Mutex<Vec<AutomationRequest>>,
        }
        impl TabSource for MockWatchSource {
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
            fn run_automation(&self, _: TabId, req: AutomationRequest) -> CommandResult {
                self.requests.lock().unwrap().push(req);
                Ok(())
            }
        }

        let (core, tab_id) = vim_core();
        let src = Arc::new(MockWatchSource {
            requests: Mutex::new(Vec::new()),
        });
        core.attach_tab_source(Arc::clone(&src) as Arc<dyn TabSource>);

        // 1. Unsolicited `CaptchaWatchReport` populates `model.tab_captcha_findings` live.
        core.feed_automation_response(
            tab_id,
            AutomationResponse::CaptchaWatchReport {
                frame_id: 0,
                top: true,
                url: "https://2captcha.com/demo/recaptcha-v2".to_string(),
                detections: vec![CaptchaWatchDetection {
                    signal: "frame".to_string(),
                    name: Some("reCAPTCHA".to_string()),
                    kind: Some("checkbox".to_string()),
                    challenge: false,
                    hidden: false,
                    detail: Some("https://www.google.com/recaptcha/enterprise/anchor".to_string()),
                }],
                state: CaptchaWatchStateReading::default(),
            },
        );
        assert_eq!(
            core.model().tab_captcha_findings.get(&tab_id).map(String::as_str),
            Some("reCAPTCHA (checkbox)")
        );

        // Navigating away clears live findings.
        core.on_tab_navigated(tab_id, Some("https://example.com/"));
        assert!(!core.model().tab_captcha_findings.contains_key(&tab_id));

        // 2. Pressing `.` from `s` (`JumpKind::Hints`) fetches `CaptchaAreas` on demand and scopes `PointerPad`.
        core.invoke(Command::from_name_and_args("jump.hints", &[]).unwrap())
            .unwrap();
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Hints,
                pattern: String::new(),
                targets: vec![target("btn", 40.0)],
                captcha_tokens: 0,
                captcha_areas: Vec::new(),
                viewport: Some((1000.0, 700.0)),
            },
        );
        send_hint_key(&core, ".");
        assert!(
            src.requests
                .lock()
                .unwrap()
                .iter()
                .any(|r| matches!(r, AutomationRequest::CaptchaAreas)),
            "`.` from `s` should request CaptchaAreas on demand"
        );
        let box_rect = ViewportRect {
            x: 200.0,
            y: 120.0,
            width: 300.0,
            height: 200.0,
        };
        core.feed_automation_response(
            tab_id,
            AutomationResponse::CaptchaAreas {
                areas: vec![box_rect],
                captcha_tokens: 0,
                viewport: Some((1000.0, 700.0)),
            },
        );
        let pad = core
            .model()
            .page_hints
            .unwrap()
            .cursor_pad
            .expect("PointerPad opens after CaptchaAreas arrives");
        assert_eq!(pad.areas, vec![box_rect]);

        // 3. Picking a `picture: true` challenge target opens `PointerPad` in click-order mode (`FineGrid`).
        send_hint_key(&core, "<Esc>");
        send_hint_key(&core, "<Esc>");
        core.invoke(Command::from_name_and_args("jump.captcha", &[]).unwrap())
            .unwrap();
        let mut pic = challenge_target("pic1", 100.0, 100.0, None);
        pic.width = 300.0;
        pic.height = 200.0;
        pic.picture = true;
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Captcha,
                pattern: String::new(),
                targets: vec![pic],
                captcha_tokens: 0,
                captcha_areas: vec![box_rect],
                viewport: Some((1000.0, 700.0)),
            },
        );
        send_hint_key(&core, "a");
        let pad = core
            .model()
            .page_hints
            .unwrap()
            .cursor_pad
            .expect("picking CAPTCHA picture opens PointerPad");
        assert!(
            pad.click_on_jump,
            "click-order mode should activate on CAPTCHA pictures"
        );
        assert_eq!(pad.shown_layout().unwrap().kind, PadLayoutKind::FineGrid);
    }

    #[test]
    fn scroll_focus_choose_cycle_reset_toasts_and_per_tab_isolation() {
        struct MockScrollSource {
            requests: Mutex<Vec<AutomationRequest>>,
        }
        impl TabSource for MockScrollSource {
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
            fn run_automation(&self, _: TabId, req: AutomationRequest) -> CommandResult {
                self.requests.lock().unwrap().push(req);
                Ok(())
            }
        }

        let (core, tab1) = vim_core();
        core.invoke(Command::TabNew {
            url: Some("https://example.org/second".to_string()),
            after: None,
            activate: false,
        })
        .unwrap();
        let tab2 = core.model().tabs.iter().find(|t| t.id != tab1).unwrap().id;
        let src = Arc::new(MockScrollSource {
            requests: Mutex::new(Vec::new()),
        });
        core.attach_tab_source(Arc::clone(&src) as Arc<dyn TabSource>);

        let baseline_toasts = core.model().toasts.len();

        // `z` group shows `zs`, `zz`, `zl` in which-key.
        let z_wk = crate::input_state::which_key_for_prefix(InputMode::Normal, &["z".to_string()])
            .expect("z prefix should have which-key entries");
        let z_keys: Vec<&str> = z_wk.items.iter().map(|e| e.key.as_str()).collect();
        assert!(z_keys.contains(&"s"), "expected zs in z group: {z_keys:?}");
        assert!(z_keys.contains(&"z"), "expected zz in z group: {z_keys:?}");
        assert!(z_keys.contains(&"l"), "expected zl in z group: {z_keys:?}");

        // 1. `zs` sends `ScrollChoose` and opens `JumpKind::Scrollers` labels when multiple areas exist.
        core.invoke(Command::from_name_and_args("scroll.choose", &[]).unwrap())
            .unwrap();
        assert!(matches!(
            src.requests.lock().unwrap().last(),
            Some(AutomationRequest::ScrollChoose { count: None })
        ));
        let mut s1 = target("sc1", 0.0);
        s1.kind = "scroller".to_string();
        s1.width = 240.0;
        s1.height = 600.0;
        s1.axis = Some("y".to_string());
        let mut s2 = target("sc2", 260.0);
        s2.kind = "scroller".to_string();
        s2.width = 500.0;
        s2.height = 200.0;
        s2.axis = Some("x".to_string());
        core.feed_automation_response(
            tab1,
            AutomationResponse::Targets {
                jump: JumpKind::Scrollers,
                pattern: String::new(),
                targets: vec![s1, s2],
                captcha_tokens: 0,
                captcha_areas: Vec::new(),
                viewport: Some((1000.0, 700.0)),
            },
        );
        let hints = core.model().page_hints.expect("scrollers labels open");
        assert_eq!(hints.kind, JumpKind::Scrollers);
        assert_eq!(hints.items.len(), 2);

        // Picking `a` sends `JumpPick` and receiving `ScrollFocus { reason: "lock" }` locks + toasts.
        send_hint_key(&core, "a");
        assert!(core.model().page_hints.is_none());
        assert!(matches!(
            src.requests.lock().unwrap().last(),
            Some(AutomationRequest::JumpPick { id, .. }) if id == "sc1"
        ));
        let sidebar_rect = ViewportRect {
            x: 0.0,
            y: 0.0,
            width: 240.0,
            height: 600.0,
        };
        core.feed_automation_response(
            tab1,
            AutomationResponse::ScrollFocus {
                active: true,
                rect: Some(sidebar_rect),
                axis: Some("y".to_string()),
                label: Some("sidebar".to_string()),
                reason: Some("lock".to_string()),
            },
        );
        let focus = core.model().scroll_focus.expect("scroll focus locked");
        assert_eq!(focus.tab_id, tab1);
        assert_eq!(focus.rect, sidebar_rect);
        assert_eq!(focus.axis, "y");
        let lock_seq_1 = focus.lock_seq;
        assert!(lock_seq_1 > 0);
        assert_eq!(focus.scroll_seq, 0);
        let toasts = core.model().toasts;
        assert_eq!(toasts.len(), baseline_toasts + 1);
        let latest = toasts.last().unwrap();
        assert_eq!(latest.message, "Scroll focused on sidebar");
        assert_eq!(latest.description.as_deref(), Some("Press zz or Esc to return to page"));

        // 2. Vim scrolling inside locked scroller bumps `scroll_seq` without stacking toasts or bumping `lock_seq`.
        core.feed_automation_response(
            tab1,
            AutomationResponse::ScrollFocus {
                active: true,
                rect: Some(sidebar_rect),
                axis: Some("y".to_string()),
                label: Some("sidebar".to_string()),
                reason: Some("scroll".to_string()),
            },
        );
        let focus = core.model().scroll_focus.expect("still locked");
        assert_eq!(focus.lock_seq, lock_seq_1);
        assert!(focus.scroll_seq > 0);
        assert_eq!(core.model().toasts.len(), baseline_toasts + 1);

        // 3. `]z` steps and replaces the previous scroll toast cleanly (no stacking).
        core.invoke(Command::from_name_and_args("scroll.next", &[("count".to_string(), "2".to_string())]).unwrap())
            .unwrap();
        assert!(matches!(
            src.requests.lock().unwrap().last(),
            Some(AutomationRequest::ScrollStep { delta: 2 })
        ));
        core.feed_automation_response(
            tab1,
            AutomationResponse::ScrollFocus {
                active: true,
                rect: Some(ViewportRect {
                    x: 260.0,
                    y: 40.0,
                    width: 500.0,
                    height: 200.0,
                }),
                axis: Some("x".to_string()),
                label: Some("code block".to_string()),
                reason: Some("lock".to_string()),
            },
        );
        let toasts = core.model().toasts;
        assert_eq!(
            toasts.len(),
            baseline_toasts + 1,
            "scroll toasts should replace rather than stack"
        );
        let latest = toasts.last().unwrap();
        assert_eq!(latest.message, "Scroll focused on code block");
        assert_eq!(
            latest.description.as_deref(),
            Some("Horizontal scroll · zz or Esc to reset")
        );

        // 4. Switching tabs isolates scroll focus per tab (`MD-01`), and returning restores it.
        assert!(core.scroll_focus_for_tab(tab1).is_some());
        assert!(core.scroll_focus_for_tab(tab2).is_none());
        core.feed_tab_activated(Some(tab2));
        assert!(core.model().scroll_focus.is_none());
        assert!(core.scroll_focus_for_tab(tab1).is_some());
        assert!(core.scroll_focus_for_tab(tab2).is_none());
        core.feed_tab_activated(Some(tab1));
        assert!(core.model().scroll_focus.is_some());

        // 5. `zz` resets scroll focus and informs the user via toast.
        core.invoke(Command::from_name_and_args("scroll.reset", &[]).unwrap())
            .unwrap();
        assert!(matches!(
            src.requests.lock().unwrap().last(),
            Some(AutomationRequest::ScrollReset)
        ));
        core.feed_automation_response(
            tab1,
            AutomationResponse::ScrollFocus {
                active: false,
                rect: None,
                axis: None,
                label: None,
                reason: Some("reset".to_string()),
            },
        );
        assert!(core.model().scroll_focus.is_none());
        assert!(core.scroll_focus_for_tab(tab1).is_none());
        let toasts = core.model().toasts;
        assert_eq!(toasts.len(), baseline_toasts + 1);
        assert_eq!(toasts.last().unwrap().message, "Scroll focus reset to page");

        // 6. `zl` sends `ScrollLast`, and navigation clears active scroll focus (`MD-02`).
        core.invoke(Command::from_name_and_args("scroll.last", &[]).unwrap())
            .unwrap();
        assert!(matches!(
            src.requests.lock().unwrap().last(),
            Some(AutomationRequest::ScrollLast { count: None })
        ));
        core.feed_automation_response(
            tab1,
            AutomationResponse::ScrollFocus {
                active: true,
                rect: Some(sidebar_rect),
                axis: Some("y".to_string()),
                label: Some("sidebar".to_string()),
                reason: Some("lock".to_string()),
            },
        );
        assert!(core.model().scroll_focus.is_some());
        core.on_tab_navigated(tab1, Some("https://example.org/new-page"));
        assert!(core.model().scroll_focus.is_none());
    }

    #[test]
    fn captcha_toolbar_refresh_clicks_directly_and_solve_hides_findings_and_labels() {
        use zendia_automation::{CaptchaWatchDetection, CaptchaWatchStateReading};

        struct RecordingTabSource {
            requests: Mutex<Vec<AutomationRequest>>,
        }
        impl TabSource for RecordingTabSource {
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
            fn run_automation(&self, _: TabId, req: AutomationRequest) -> CommandResult {
                self.requests.lock().unwrap().push(req);
                Ok(())
            }
        }

        let (core, tab_id) = vim_core();
        let src = Arc::new(RecordingTabSource {
            requests: Mutex::new(Vec::new()),
        });
        core.attach_tab_source(Arc::clone(&src) as Arc<dyn TabSource>);

        // 1. Invisible score script / hidden widget does NOT populate `tab_captcha_findings`.
        core.feed_automation_response(
            tab_id,
            AutomationResponse::CaptchaWatchReport {
                frame_id: 0,
                top: true,
                url: "https://shop.example/".to_string(),
                detections: vec![CaptchaWatchDetection {
                    signal: "script".to_string(),
                    name: Some("reCAPTCHA".to_string()),
                    kind: Some("score".to_string()),
                    challenge: false,
                    hidden: false,
                    detail: None,
                }],
                state: CaptchaWatchStateReading {
                    state: "none".to_string(),
                    name: None,
                    how: None,
                    audio: None,
                },
            },
        );
        assert!(
            !core.model().tab_captcha_findings.contains_key(&tab_id),
            "invisible score scripts must not show an active CAPTCHA badge"
        );

        // 2. Active challenge populates `tab_captcha_findings`.
        core.feed_automation_response(
            tab_id,
            AutomationResponse::CaptchaWatchReport {
                frame_id: 0,
                top: true,
                url: "https://shop.example/".to_string(),
                detections: vec![CaptchaWatchDetection {
                    signal: "frame".to_string(),
                    name: Some("hCaptcha".to_string()),
                    kind: Some("image".to_string()),
                    challenge: true,
                    hidden: false,
                    detail: None,
                }],
                state: CaptchaWatchStateReading {
                    state: "open".to_string(),
                    name: Some("hCaptcha".to_string()),
                    how: Some("challenge is open".to_string()),
                    audio: None,
                },
            },
        );
        assert!(core.model().tab_captcha_findings.contains_key(&tab_id));

        // 3. Pressing the hint label on a 1-row toolbar Refresh button (`purpose: reload`) clicks directly
        //    instead of opening a bogus PointerPad lattice sub-grid.
        core.invoke(Command::from_name_and_args("jump.captcha", &[]).unwrap())
            .unwrap();
        let mut menu_btn = challenge_target("menu", 16.0, 420.0, None);
        menu_btn.width = 36.0;
        menu_btn.height = 36.0;
        let mut refresh_btn = challenge_target("refresh", 62.0, 420.0, Some("reload"));
        refresh_btn.width = 36.0;
        refresh_btn.height = 36.0;
        let mut logo_btn = challenge_target("logo", 200.0, 420.0, None);
        logo_btn.width = 36.0;
        logo_btn.height = 36.0;
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Captcha,
                pattern: String::new(),
                targets: vec![menu_btn, refresh_btn, logo_btn],
                captcha_tokens: 0,
                captcha_areas: vec![ViewportRect {
                    x: 10.0,
                    y: 40.0,
                    width: 360.0,
                    height: 440.0,
                }],
                viewport: Some((1000.0, 700.0)),
            },
        );
        let refresh_label = core
            .model()
            .page_hints
            .as_ref()
            .unwrap()
            .items
            .iter()
            .find(|i| i.id == "refresh")
            .and_then(|i| i.label.clone())
            .expect("refresh button should have a label");
        for ch in refresh_label.chars() {
            send_hint_key(&core, &ch.to_string());
        }
        assert!(
            core.model().page_hints.as_ref().is_some_and(|h| h.cursor_pad.is_none()),
            "pressing Refresh label must click directly, never open PointerPad lattice"
        );
        assert!(
            src.requests
                .lock()
                .unwrap()
                .iter()
                .any(|r| matches!(r, AutomationRequest::JumpPick { id, .. } if id == "refresh")),
            "expected direct JumpPick for refresh button"
        );

        // 4. Transitioning to `solved` immediately clears `tab_captcha_findings` AND hides active CAPTCHA labels.
        core.feed_automation_response(
            tab_id,
            AutomationResponse::CaptchaWatchReport {
                frame_id: 0,
                top: true,
                url: "https://shop.example/".to_string(),
                detections: vec![CaptchaWatchDetection {
                    signal: "frame".to_string(),
                    name: Some("hCaptcha".to_string()),
                    kind: Some("checkbox".to_string()),
                    challenge: false,
                    hidden: false,
                    detail: None,
                }],
                state: CaptchaWatchStateReading {
                    state: "solved".to_string(),
                    name: Some("hCaptcha".to_string()),
                    how: Some("token filled".to_string()),
                    audio: None,
                },
            },
        );
        assert!(
            !core.model().tab_captcha_findings.contains_key(&tab_id),
            "solved CAPTCHA must clear tab_captcha_findings immediately"
        );
        assert!(
            core.model().page_hints.is_none(),
            "solved CAPTCHA must dismiss on-page CAPTCHA labels immediately"
        );

        // 5. Ordinary user `s` (`JumpKind::Hints`, not captcha-owned) is NOT dismissed by a solved watch report.
        core.invoke(Command::from_name_and_args("jump.hints", &[]).unwrap())
            .unwrap();
        core.feed_automation_response(
            tab_id,
            AutomationResponse::Targets {
                jump: JumpKind::Hints,
                pattern: String::new(),
                targets: vec![target("link1", 40.0)],
                captcha_tokens: 0,
                captcha_areas: Vec::new(),
                viewport: Some((1000.0, 700.0)),
            },
        );
        assert!(core.model().page_hints.is_some());
        core.feed_automation_response(
            tab_id,
            AutomationResponse::CaptchaWatchReport {
                frame_id: 0,
                top: true,
                url: "https://shop.example/".to_string(),
                detections: Vec::new(),
                state: CaptchaWatchStateReading {
                    state: "none".to_string(),
                    name: None,
                    how: None,
                    audio: None,
                },
            },
        );
        assert!(
            core.model().page_hints.is_some(),
            "ordinary user hints must not be dismissed by unrelated watch updates"
        );
    }
}
