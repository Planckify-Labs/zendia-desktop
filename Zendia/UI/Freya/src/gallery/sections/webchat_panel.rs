/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Phase 8 gallery section: Web chat side panel, site strip, accounts menu, add custom site, Ask submenu, and
//! dictation listening indicator.

use crate::gallery::registry::GalleryCore;
use crate::ui::chrome::WindowShell;
use crate::ui::chrome::menus::{OpenContextMenu, try_use_menu_state};
use crate::ui::core_view::use_core;
use crate::ui::dnd::{
    ActiveDragSession, DragSourceOrigin, RectBounds, ResolvedDropHit, WebChatDropHint, try_use_drag_context,
};
use crate::ui::kit::{KitChip, Pill};
use crate::ui::page::{PageArea, PaneMode};
use crate::ui::panels::try_use_dock_state;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::path::PathBuf;
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::agent::SidePanelPrefs;
use zendia_browser_core::commands::Command;
use zendia_browser_core::contributions::{SidePanelId, SidePanelLayout, SidePanelSide};
use zendia_browser_core::dnd::{DragPayload, DropTarget, WebChatAttachHintKind};
use zendia_browser_core::menus::build_tab_context_menu;
use zendia_browser_core::model::{BrowserModel, ChatSiteId};
use zendia_browser_core::webchat::{
    WEBCHAT_DEFAULT_WIDTH, WEBCHAT_PANEL_ID, WebChatPutBackTarget, WebChatSiteStatus, drop_hint_files, drop_hint_image,
};
use zendia_module_api::ui::UiTone;

/// Gallery section showcasing all Phase 8 Web chat states.
#[derive(Clone)]
pub struct WebChatSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for WebChatSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for WebChatSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl WebChatSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

fn build_fixture_model(state_id: &str) -> BrowserModel {
    let mut model = super::gallery_sample_model();
    model.active_chat_site_id = Some(ChatSiteId::new(if state_id == "drop-image" {
        "claude"
    } else {
        "chatgpt"
    }));
    model.webchat_dictating = state_id == "dictation";
    if state_id == "dictation" {
        model.webchat_pending_prompt = Some((ChatSiteId::new("chatgpt"), "Summarize this page in English".to_string()));
    }
    if state_id == "replying-put-back" {
        model.webchat_site_status.insert(
            ChatSiteId::new("chatgpt"),
            WebChatSiteStatus {
                replying: true,
                unseen: false,
            },
        );
        model.webchat_site_status.insert(
            ChatSiteId::new("claude"),
            WebChatSiteStatus {
                replying: false,
                unseen: true,
            },
        );
        if let Some(tab_id) = model.active_tab {
            model.webchat_put_back = Some(WebChatPutBackTarget {
                tab_id,
                site_id: ChatSiteId::new("chatgpt"),
                ready: true,
            });
        }
    } else if state_id == "unseen-toolbar" {
        model.layout.toolbar_layout = zendia_browser_core::model::ToolbarLayout::Multiple;
        model.webchat_site_status.insert(
            ChatSiteId::new("claude"),
            WebChatSiteStatus {
                replying: false,
                unseen: true,
            },
        );
    }

    let prefs = SidePanelPrefs {
        width: WEBCHAT_DEFAULT_WIDTH,
        side: SidePanelSide::Right,
        layout: if state_id == "panel-split" {
            SidePanelLayout::Split
        } else {
            SidePanelLayout::Float
        },
        ..Default::default()
    };
    model.side_panel_prefs.insert(SidePanelId::new(WEBCHAT_PANEL_ID), prefs);
    model
}

impl Component for WebChatSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let dock_state = try_use_dock_state();
        let menu_state = try_use_menu_state();
        let drag_ctx = try_use_drag_context();
        let location = use_state(|| "https://zendia.local/docs".to_string());
        let location_a11y_id = use_hook(AccessibilityId::new_unique);
        let mut applied_state = use_state(String::new);
        let mut shell_bounds = use_state(|| RectBounds {
            x: 268.0,
            y: 120.0,
            width: 960.0,
            height: 672.0,
        });

        use_drop({
            let drag_ctx = drag_ctx.clone();
            move || {
                if let Some(ref dnd) = drag_ctx {
                    dnd.set_gallery_preview(None);
                    dnd.set_gallery_webchat_hint(None);
                }
            }
        });

        if *applied_state.peek() != self.state_id {
            applied_state.set(self.state_id.clone());
            let mut fixture = build_fixture_model(&self.state_id);
            fixture.theme = self.gallery_core.model().theme;
            let active_tab = fixture.active_tab;
            let tab_menu_items = active_tab.map(|tid| build_tab_context_menu(&fixture, tid, None));
            self.gallery_core.stub().replace_model(fixture);

            if let Some(mut ds) = dock_state {
                let webchat_id = SidePanelId::new(WEBCHAT_PANEL_ID);
                if self.state_id == "ask-submenu" || self.state_id == "unseen-toolbar" {
                    ds.open_panels.set(Vec::new());
                    ds.focused_panel.set(None);
                } else {
                    ds.open_panels.set(vec![webchat_id.clone()]);
                    ds.focused_panel.set(Some(webchat_id));
                }
                ds.model_card_open.set(false);
                ds.instructions_open.set(false);
                ds.webchat_accounts_open.set(self.state_id == "account-menu");
                ds.webchat_add_site_open.set(self.state_id == "add-site");
            }

            if let Some(ms) = menu_state {
                if self.state_id == "ask-submenu"
                    && let Some(items) = tab_menu_items
                {
                    ms.open_context_menu(OpenContextMenu {
                        position: (310.0, 290.0),
                        items,
                        tab_id: active_tab,
                        open_submenu: Some("zendia.tab.ask".to_string()),
                    });
                } else {
                    ms.close_all();
                }
            }

            if let Some(ref dnd) = drag_ctx
                && self.state_id != "drop-files"
                && self.state_id != "drop-image"
                && self.state_id != "drop-actions"
            {
                dnd.set_gallery_preview(None);
                dnd.set_gallery_webchat_hint(None);
            }
        }

        // Text from a page hovering the drop actions card's Summarize row (the card lists the prompts that fit, and
        // "Add to every site").
        if let Some(ref dnd) = drag_ctx
            && self.state_id == "drop-actions"
        {
            let stage = *shell_bounds.read();
            let panel_x = stage.x + (stage.width - 256.0 - WEBCHAT_DEFAULT_WIDTH).max(0.0);
            let measured_stage = RectBounds {
                x: panel_x,
                y: stage.y + 104.0,
                width: WEBCHAT_DEFAULT_WIDTH,
                height: (stage.height - 116.0).max(200.0),
            };
            let row = dnd
                .rects_snapshot()
                .drop_actions
                .into_iter()
                .find(|r| r.action == crate::ui::dnd::DropAction::Prompt("summarize".into()));
            let preview = ActiveDragSession {
                source: DragSourceOrigin::Internal,
                payload: DragPayload::Text {
                    text: "Liquid glass bends light through a curved rim, so what is behind it shifts at the edges."
                        .to_string(),
                },
                extra_urls: Vec::new(),
                is_pending_external: false,
                pointer_x: row
                    .as_ref()
                    .map(|r| r.bounds.x + 40.0)
                    .unwrap_or(measured_stage.x + 60.0),
                pointer_y: row
                    .as_ref()
                    .map(|r| r.bounds.y + 17.0)
                    .unwrap_or(measured_stage.y + measured_stage.height - 120.0),
                hovered: Some(ResolvedDropHit {
                    target: DropTarget::WebChat {
                        site_id: Some(ChatSiteId::new("chatgpt")),
                    },
                    highlight_rect: row.as_ref().map(|r| r.bounds).unwrap_or(measured_stage),
                    insertion_line_y: None,
                    page_view_id: None,
                    action: Some(crate::ui::dnd::DropAction::Prompt("summarize".into())),
                    hint: "Summarize".to_string(),
                }),
                external_target_accepted: false,
                outside_source_window: false,
                is_gallery_preview: true,
                source_view_id: None,
                inside_by_compositor: false,
            };
            if dnd.session.peek().as_ref() != Some(&preview) {
                dnd.set_gallery_preview(Some(preview));
            }
        }

        // Pin deterministic drag-drop overlay and ghost pill for Web Chat drop states.
        if let Some(ref dnd) = drag_ctx
            && (self.state_id == "drop-files" || self.state_id == "drop-image")
        {
            let stage = *shell_bounds.read();
            // Gallery's sample model docks the 240px sidebar on the right; compute settled float panel rect directly
            // so the ghost pill never captures a mid-slide coordinate on the first layout frame.
            let panel_x = stage.x + (stage.width - 256.0 - WEBCHAT_DEFAULT_WIDTH).max(0.0);
            let measured_stage = RectBounds {
                x: panel_x,
                y: stage.y + 104.0,
                width: WEBCHAT_DEFAULT_WIDTH,
                height: (stage.height - 116.0).max(200.0),
            };
            let (hint, preview) = if self.state_id == "drop-files" {
                let site_id = ChatSiteId::new("chatgpt");
                let site_name = "ChatGPT".to_string();
                let hint = WebChatDropHint {
                    kind: WebChatAttachHintKind::Files,
                    site_name: site_name.clone(),
                };
                let preview = ActiveDragSession {
                    source: DragSourceOrigin::External,
                    payload: DragPayload::Files {
                        paths: vec![
                            PathBuf::from("/home/demo/Documents/architecture-notes.pdf"),
                            PathBuf::from("/home/demo/Pictures/diagram.png"),
                        ],
                    },
                    extra_urls: Vec::new(),
                    is_pending_external: false,
                    pointer_x: measured_stage.x + 28.0,
                    pointer_y: measured_stage.y + 34.0,
                    hovered: Some(ResolvedDropHit {
                        target: DropTarget::WebChat { site_id: Some(site_id) },
                        highlight_rect: measured_stage,
                        insertion_line_y: None,
                        page_view_id: None,
                        action: None,
                        hint: drop_hint_files(&site_name),
                    }),
                    external_target_accepted: false,
                    outside_source_window: false,
                    is_gallery_preview: true,
                    source_view_id: None,
                    inside_by_compositor: false,
                };
                (hint, preview)
            } else {
                let site_id = ChatSiteId::new("claude");
                let site_name = "Claude".to_string();
                let hint = WebChatDropHint {
                    kind: WebChatAttachHintKind::Image,
                    site_name: site_name.clone(),
                };
                let preview = ActiveDragSession {
                    source: DragSourceOrigin::Internal,
                    payload: DragPayload::Image {
                        url: Some("https://cdn.zendia.dev/hero-diagram.png".to_string()),
                        path: None,
                        title: Some("hero-diagram.png".to_string()),
                        source_tab_id: None,
                        bytes: None,
                        mime: Some("image/png".to_string()),
                    },
                    extra_urls: Vec::new(),
                    is_pending_external: false,
                    pointer_x: measured_stage.x + 28.0,
                    pointer_y: measured_stage.y + 34.0,
                    hovered: Some(ResolvedDropHit {
                        target: DropTarget::WebChat { site_id: Some(site_id) },
                        highlight_rect: measured_stage,
                        insertion_line_y: None,
                        page_view_id: None,
                        action: None,
                        hint: drop_hint_image(&site_name),
                    }),
                    external_target_accepted: false,
                    outside_source_window: false,
                    is_gallery_preview: true,
                    source_view_id: None,
                    inside_by_compositor: false,
                };
                (hint, preview)
            };
            if dnd.webchat_drop_hint_peek().as_ref() != Some(&hint) {
                dnd.set_gallery_webchat_hint(Some(hint));
            }
            if dnd.session.peek().as_ref() != Some(&preview) {
                dnd.set_gallery_preview(Some(preview));
            }
        }

        let core_toggle = core.clone();
        let core_ask = core.clone();
        let core_dict = core.clone();
        let is_open = dock_state.is_some_and(|ds| ds.is_webchat_open());
        let is_dictating = core.model().read().webchat_dictating;
        let status_label = match self.state_id.as_str() {
            "panel-split" => "Split layout · site strip beside page",
            "account-menu" => "Accounts menu · shared browser cookies",
            "add-site" => "Add custom site · inline URL input",
            "ask-submenu" => "Tab context menu · Ask ChatGPT submenu",
            "dictation" => "Voice dictation · listening indicator",
            "replying-put-back" => "Replying pulse · unseen badge · put-back ready",
            "unseen-toolbar" => "Closed panel · unseen Claude reply dot on toolbar",
            "drop-files" => "Drop files · site-tinted frame + Liquid Glass attach hint",
            "drop-image" => "Drop image · image icon + attach-to-Claude Liquid Glass hint",
            "drop-actions" => "Drop text · actions card, Summarize row hovered",
            _ => "Float layout · 8-site strip + waiting emblem",
        };

        let controls = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .child(Pill::new(status_label).tone(UiTone::Accent))
            .child(
                KitChip::new(if is_open { "Close Web Chat" } else { "Open Web Chat" })
                    .icon("web-chat")
                    .selected(is_open)
                    .on_press(move |_| {
                        core_toggle.invoke_or_log(Command::WebChatToggle);
                    }),
            )
            .child(KitChip::new("Send Ask Prompt").icon("sparkles").on_press(move |_| {
                core_ask.invoke_or_log(Command::WebChatAsk {
                    site_id: ChatSiteId::new("chatgpt"),
                    prompt: "Summarize this page in English".to_string(),
                });
            }))
            .child(
                KitChip::new(if is_dictating {
                    "Stop Dictation"
                } else {
                    "Toggle Dictation"
                })
                .icon("microphone")
                .selected(is_dictating)
                .on_press(move |_| {
                    core_dict.invoke_or_log(Command::WebChatSetDictating {
                        listening: !is_dictating,
                    });
                }),
            );

        let shell = rect()
            .width(Size::fill())
            .height(Size::px(672.0))
            .corner_radius(CornerRadius::new_all(theme.radii.card))
            .overflow(Overflow::Clip)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::BorderSubtle)),
            )
            .on_sized(move |e: Event<SizedEventData>| {
                let next = RectBounds::from_area(e.area);
                if *shell_bounds.peek() != next && next.width > 100.0 && next.height > 100.0 {
                    shell_bounds.set(next);
                }
            })
            .child(
                WindowShell::new(location, location_a11y_id, PageArea::new(PaneMode::Placeholder))
                    .interactive_window_controls(false),
            );

        rect().width(Size::fill()).spacing(12.0).child(controls).child(shell)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
