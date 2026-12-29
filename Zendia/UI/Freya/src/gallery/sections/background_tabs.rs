/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! UI gallery states for the Glance-style floating Liquid Glass Background Tabs workspace.

use crate::gallery::registry::GalleryCore;
use crate::ui::background_tabs::overlay::paint_backdrop_veil;
use crate::ui::background_tabs::{BackgroundTabsShell, use_provide_background_tabs_state};
use crate::ui::chrome::layout::PAGE_CARD_RADIUS;
use crate::ui::core_view::use_provide_core;
use crate::ui::page::page_area::PaneMode;
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::background_tabs::{BackgroundTabOwner, BackgroundTabsScope};
use zendia_browser_core::model::{
    Agent, AgentId, Conversation, ConversationId, ConversationStatus, ConversationStep, ModelId, StepId, StepKind,
    StepStatus, Tab, TabId, TabKind,
};
use zendia_browser_core::stub::StubBackend;

fn make_bg_tab(id: u64, title: &str, url: &str, icon: &str, audible: bool, muted: bool) -> Tab {
    Tab {
        id: TabId(id),
        view_id: Some(id),
        space_id: None,
        folder_id: None,
        split_group_id: None,
        kind: TabKind::Background,
        title: title.to_string(),
        custom_title: None,
        url: url.to_string(),
        favicon: Some(icon.to_string()),
        favicon_image: None,
        is_loading: false,
        can_navigate_back: true,
        can_navigate_forward: false,
        can_undo: false,
        can_redo: false,
        is_node_picker_active: false,
        is_audible: audible,
        is_muted: muted,
        closing: false,
    }
}

fn fixture_backend(state_id: &str, gallery_core: &Arc<GalleryCore>) -> Arc<StubBackend> {
    let backend = Arc::new(StubBackend::new());
    let scheme = gallery_core.model().theme.scheme;
    let _ = backend.invoke(zendia_browser_core::commands::Command::ThemeSet {
        scheme: Some(scheme),
        overrides: None,
    });
    if state_id == "empty" {
        return backend;
    }

    let claude = Agent {
        id: AgentId::new("claude-code"),
        name: "Claude Code".to_string(),
        description: "Anthropic coding agent".to_string(),
        icon: "agent-claude".to_string(),
        accent_rgb: (217, 119, 87),
        available: true,
    };
    let codex = Agent {
        id: AgentId::new("codex"),
        name: "Codex".to_string(),
        description: "OpenAI coding agent".to_string(),
        icon: "agent-codex".to_string(),
        accent_rgb: (122, 157, 255),
        available: true,
    };
    let antigravity = Agent {
        id: AgentId::new("antigravity"),
        name: "Antigravity".to_string(),
        description: "Google DeepMind agent".to_string(),
        icon: "agent-antigravity".to_string(),
        accent_rgb: (49, 134, 255),
        available: true,
    };

    backend.feed_agents_catalog(
        vec![claude, codex, antigravity],
        Default::default(),
        Default::default(),
        Default::default(),
        Some(AgentId::new("claude-code")),
        Default::default(),
    );

    let conv_claude = Conversation {
        id: ConversationId(101),
        agent_id: AgentId::new("claude-code"),
        tab_id: Some(TabId(501)),
        title: "Compare GPU prices across retailers".to_string(),
        model_id: ModelId::new("claude-sonnet-4"),
        status: ConversationStatus::Working,
        steps: Vec::new(),
        unseen: false,
        elapsed_secs: 28,
    };
    let conv_codex = Conversation {
        id: ConversationId(102),
        agent_id: AgentId::new("codex"),
        tab_id: Some(TabId(503)),
        title: "Check CI release build logs".to_string(),
        model_id: ModelId::new("codex-o3"),
        status: ConversationStatus::WaitingForUser,
        steps: vec![ConversationStep::simple(
            StepId(1),
            StepKind::Confirmation {
                prompt: "Approve verification on GitHub Actions".to_string(),
                resolved: None,
            },
            "Waiting for confirmation",
            StepStatus::WaitingForUser,
        )],
        unseen: true,
        elapsed_secs: 14,
    };
    let conv_ag = Conversation {
        id: ConversationId(103),
        agent_id: AgentId::new("antigravity"),
        tab_id: Some(TabId(504)),
        title: "Verify Wayland compositor docs".to_string(),
        model_id: ModelId::new("gemini-3"),
        status: ConversationStatus::Finished,
        steps: Vec::new(),
        unseen: false,
        elapsed_secs: 42,
    };
    backend.feed_conversation_updated(conv_claude);
    backend.feed_conversation_updated(conv_codex);
    backend.feed_conversation_updated(conv_ag);

    let wid = backend.model().windows[0].id;
    backend.feed_background_tab_opened(
        wid,
        make_bg_tab(
            501,
            "PCPartPicker: Saved RTX 5080 List",
            "https://pcpartpicker.com/list/rtx5080",
            "globe",
            false,
            false,
        ),
        BackgroundTabOwner::agent(
            AgentId::new("claude-code"),
            ConversationId(101),
            "Compare GPU prices across retailers",
        ),
    );
    backend.feed_background_tab_opened(
        wid,
        make_bg_tab(
            502,
            "Newegg: GeForce RTX 5080 Listings",
            "https://www.newegg.com/p/pl?d=rtx+5080",
            "globe",
            false,
            false,
        ),
        BackgroundTabOwner::agent(
            AgentId::new("claude-code"),
            ConversationId(101),
            "Compare GPU prices across retailers",
        ),
    );
    backend.feed_background_tab_opened(
        wid,
        make_bg_tab(
            503,
            "GitHub Actions · Release Build #418",
            "https://github.com/Planckify-Labs/zendia-desktop/actions",
            "globe",
            false,
            false,
        ),
        BackgroundTabOwner::agent(
            AgentId::new("codex"),
            ConversationId(102),
            "Check CI release build logs",
        ),
    );
    backend.feed_background_tab_opened(
        wid,
        make_bg_tab(
            504,
            "Wayland Book · Surface Commit Protocol",
            "https://wayland-book.com/surfaces/commit.html",
            "globe",
            false,
            false,
        ),
        BackgroundTabOwner::agent(
            AgentId::new("antigravity"),
            ConversationId(103),
            "Verify Wayland compositor docs",
        ),
    );

    // User-created background tabs (strictly separated from Agent Tabs).
    backend.feed_background_tab_opened(
        wid,
        make_bg_tab(
            601,
            "YouTube Music: Late Night Synth Mix",
            "https://music.youtube.com/watch?v=synth",
            "sound",
            true,
            false,
        ),
        BackgroundTabOwner::User,
    );
    backend.feed_background_tab_opened(
        wid,
        make_bg_tab(
            602,
            "Localhost Dev Server (localhost:3000)",
            "http://localhost:3000/dashboard",
            "globe",
            false,
            false,
        ),
        BackgroundTabOwner::User,
    );

    let mut driving = std::collections::BTreeMap::new();
    driving.insert(TabId(501), AgentId::new("claude-code"));
    backend.feed_agent_driving_tabs(driving);
    backend.feed_background_tab_pinned(TabId(601), true);
    let _ = backend.invoke(zendia_browser_core::commands::Command::BackgroundTabSleep { tab_id: TabId(602) });

    backend
}

/// Paints a Glance-style recessed underlying browser page (`0.97` scale, `0.30` opacity) over a soft Space gradient
/// and subtle dot/hex atmosphere so `zendia-gallery` matches the real untinted Glance backdrop and exercises genuine
/// Liquid Glass refraction in both dark and light themes.
fn paint_simulated_underlying_page(canvas: &skia_safe::Canvas, w: f32, h: f32, is_dark: bool) {
    use skia_safe::{Color, Paint, RRect, Rect};

    let full = Rect::from_wh(w, h);
    let page_bg = if is_dark {
        Color::from_rgb(20, 22, 30)
    } else {
        Color::from_rgb(246, 247, 250)
    };
    let mut p = Paint::default();
    p.set_anti_alias(true);
    p.set_color(page_bg);
    canvas.draw_rect(full, &p);

    // Subtle simulated opaque web page header + neutral content cards (no Space color or texture).
    let bar_col = if is_dark {
        Color::from_argb(230, 28, 32, 42)
    } else {
        Color::from_argb(245, 255, 255, 255)
    };
    let mut header_p = Paint::default();
    header_p.set_anti_alias(true);
    header_p.set_color(bar_col);
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, w, 48.0), &header_p);

    let blocks: &[(f32, f32, f32, f32, Color)] = if is_dark {
        &[
            (0.05, 0.11, 0.43, 0.34, Color::from_argb(95, 72, 118, 212)),
            (0.53, 0.11, 0.42, 0.30, Color::from_argb(90, 198, 108, 82)),
            (0.05, 0.50, 0.47, 0.42, Color::from_argb(85, 58, 148, 134)),
            (0.56, 0.46, 0.39, 0.46, Color::from_argb(90, 138, 92, 196)),
        ]
    } else {
        &[
            (0.05, 0.11, 0.43, 0.34, Color::from_argb(68, 96, 154, 246)),
            (0.53, 0.11, 0.42, 0.30, Color::from_argb(68, 245, 162, 118)),
            (0.05, 0.50, 0.47, 0.42, Color::from_argb(64, 118, 210, 178)),
            (0.56, 0.46, 0.39, 0.46, Color::from_argb(66, 182, 138, 240)),
        ]
    };
    for &(rx, ry, rw, rh, col) in blocks {
        let mut bp = Paint::default();
        bp.set_anti_alias(true);
        bp.set_color(col);
        let r = Rect::from_xywh(rx * w, ry * h, rw * w, rh * h);
        canvas.draw_rrect(RRect::new_rect_xy(r, 24.0, 24.0), &bp);
    }
}

/// Gallery section for the floating Background Tabs workspace.
#[derive(Clone)]
pub struct BackgroundTabsSection {
    state_id: String,
    gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for BackgroundTabsSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for BackgroundTabsSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl BackgroundTabsSection {
    pub fn new(state_id: &str, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.to_string(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

impl Component for BackgroundTabsSection {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let state_id = self.state_id.clone();
        let gallery_core = Arc::clone(&self.gallery_core);
        let backend = use_hook(move || fixture_backend(&state_id, &gallery_core));
        let _core = use_provide_core(backend as Arc<dyn BrowserCore>);
        let bg_state = use_provide_background_tabs_state();

        let state_id_init = self.state_id.clone();
        use_hook(move || match state_id_init.as_str() {
            "agent-driving" => {
                bg_state.open(Some(TabId(501)), Some(BackgroundTabsScope::All), false);
            }
            "user-tab" => {
                bg_state.open(Some(TabId(601)), Some(BackgroundTabsScope::All), false);
            }
            "sleeping-tab" => {
                bg_state.open(Some(TabId(602)), Some(BackgroundTabsScope::All), false);
            }
            "rail-collapsed" => {
                bg_state.open(Some(TabId(501)), Some(BackgroundTabsScope::All), true);
            }
            "empty" => {
                bg_state.open(None, Some(BackgroundTabsScope::All), false);
            }
            _ => {
                bg_state.open(Some(TabId(501)), Some(BackgroundTabsScope::All), false);
            }
        });

        let underlying_paint = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_simulated_underlying_page(canvas, ctx.size.width, ctx.size.height, is_dark);
            }
        });
        let veil_paint = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_backdrop_veil(canvas, ctx.size.width, ctx.size.height, 1.0, is_dark, 14.0);
            }
        });

        // Simulated underlying Zendia browser window behind the atmospheric blurred backdrop and separated Liquid Glass
        // floating Background Tabs workspace.
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .padding(Gaps::new_all(8.0))
            .background(theme.color(ThemeRole::Surface))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .corner_radius(CornerRadius::new_all(PAGE_CARD_RADIUS))
                    .overflow(Overflow::Clip)
                    .background(Fill::Callback(underlying_paint))
                    .child(
                        rect()
                            .position(Position::new_absolute().left(0.0).top(0.0))
                            .width(Size::percent(100.0))
                            .height(Size::percent(100.0))
                            .padding(Gaps::new_all(16.0))
                            .background(Fill::Callback(veil_paint))
                            .child(BackgroundTabsShell {
                                state: bg_state,
                                mode: PaneMode::Placeholder,
                                static_snapshot: true,
                                viewport_w: 1220.0,
                                presence: 1.0,
                            }),
                    ),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
