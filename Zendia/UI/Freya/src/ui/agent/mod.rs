/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! AI agent panel, Markdown renderer, working motion, interactive tables, declared UI cards, confirmation card,
//! model & effort popover, and instructions editor.

pub mod agents_panel;
pub mod attachments;
pub mod confirm_card;
pub mod dictation_ui;
pub mod follow;
pub mod home;
pub mod instructions;
pub mod markdown;
pub mod mentions;
pub mod model_card;
pub mod motion;
pub mod panel;
pub mod ui_view;

pub use agents_panel::AgentsPanel;
pub use confirm_card::AgentConfirmCard;
pub use dictation_ui::{
    DictationDebugOverlay, DictationUiContext, PermissionPromptOverlay, try_use_dictation_ui, use_provide_dictation_ui,
};
pub use instructions::AgentInstructionsPage;
pub use markdown::MarkdownView;
pub use model_card::AgentModelCard;
pub use motion::{
    AgentAvatarOrbit, AgentPageControlGlow, RollingText, StepCardLiveOverlay, StreamingCursorOrb,
    OrbPhase, WorkingComposerAura, WorkingHeaderBeam, WorkingOrb, WorkingRow, user_bubble_fill,
};
pub use panel::AgentPanel;
pub use ui_view::{
    AgentDeclaredPageCard, AgentHtmlPageCard, AgentTableCard, AgentUiViewRegistry, try_use_agent_ui_views,
    use_provide_agent_ui_views,
};

use crate::ui::kit::{Icon, IconSize};
use crate::ui::theme::{ResolvedScheme, ResolvedTheme, ThemeRole};
use crate::ui::vim::picker::agent_emblem_svg;
use freya::prelude::*;

pub fn chevron_down_icon(size: IconSize, color: Color) -> Element {
    Icon::new("chevron-down").size(size).color(color).into_element()
}

pub fn chevron_right_icon(size: IconSize, color: Color) -> Element {
    Icon::new("chevron-right").size(size).color(color).into_element()
}

pub fn chevron_left_icon(size: IconSize, color: Color) -> Element {
    Icon::new("chevron-left").size(size).color(color).into_element()
}

pub fn paperclip_icon(size: IconSize, color: Color) -> Element {
    Icon::new("attach").size(size).color(color).into_element()
}

/// An icon in an explicit [`Color`] (for example white over a dark media tile).
pub fn colored_icon(name: &'static str, size: IconSize, color: Color) -> Element {
    Icon::new(name).size(size).color(color).into_element()
}

/// Builds Zendia-themed colors for Freya [`Input`] controls inside the agent panel so dark and light themes never
/// fall back to Freya's bright white default box.
pub fn agent_input_colors(theme: &ResolvedTheme, transparent: bool) -> InputColorsThemePartial {
    let bg = if transparent {
        Color::TRANSPARENT
    } else {
        match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(18, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(10, 20, 24, 38),
        }
    };
    let border = Color::TRANSPARENT;
    let focus_border = if transparent {
        Color::TRANSPARENT
    } else {
        theme.rgba(ThemeRole::Accent).with_alpha(0.45).to_color()
    };
    InputColorsThemePartial {
        background: Some(Preference::Specific(bg)),
        focus_background: Some(Preference::Specific(bg)),
        border_fill: Some(Preference::Specific(border)),
        focus_border_fill: Some(Preference::Specific(focus_border)),
        color: Some(Preference::Specific(theme.color(ThemeRole::Text))),
        placeholder_color: Some(Preference::Specific(theme.color(ThemeRole::TextMuted))),
    }
}

/// Builds compact padding and corner radius overrides for Freya [`Input`] controls inside the agent panel.
pub fn agent_input_layout(padding: Gaps, radius: f32) -> InputLayoutThemePartial {
    InputLayoutThemePartial {
        corner_radius: Some(Preference::Specific(CornerRadius::new_all(radius))),
        padding: Some(Preference::Specific(padding)),
    }
}

/// Maps an [`zendia_browser_core::model::AgentId`] string to its embedded emblem identifier in `agent_emblem_svg`.
pub fn agent_emblem_id(agent_id: &str) -> &'static str {
    match agent_id {
        "claude-code" | "claude" | "agent-claude" => "agent-claude",
        "codex" | "agent-codex" => "agent-codex",
        "cursor" | "agent-cursor" => "agent-cursor",
        "antigravity" | "agent-antigravity" => "agent-antigravity",
        "opencode" | "agent-opencode" => "agent-opencode",
        "kiro" | "agent-kiro" => "agent-kiro",
        _ => "agent-unknown",
    }
}

/// Renders an agent's vector emblem at `size` logical pixels, falling back to the unknown agent's icon.
pub fn agent_logo_element(agent_id: &str, size: f32, dimmed: bool) -> Element {
    let emblem = agent_emblem_id(agent_id);
    if let Some((key, bytes)) = agent_emblem_svg(emblem, dimmed) {
        SvgViewer::new((key, bytes))
            .width(Size::px(size))
            .height(Size::px(size))
            .into_element()
    } else {
        Icon::new("unknown-agent")
            .size(IconSize::fit(size))
            .role(if dimmed {
                ThemeRole::TextMuted
            } else {
                ThemeRole::Accent
            })
            .into_element()
    }
}

/// Renders an agent emblem centered inside a crisp white badge (circular or squircle) matching Zendia's chrome.
pub fn agent_badge_emblem(agent_id: &str, badge_size: f32, logo_size: f32, radius: f32, glow: bool) -> Element {
    agent_badge_emblem_with_glow(
        agent_id,
        badge_size,
        logo_size,
        radius,
        glow.then_some(Color::from_argb(46, 255, 220, 235)),
    )
}

/// Renders an agent emblem centered inside a crisp white badge with an optional custom glow color.
pub fn agent_badge_emblem_with_glow(
    agent_id: &str,
    badge_size: f32,
    logo_size: f32,
    radius: f32,
    glow_color: Option<Color>,
) -> Element {
    let mut badge = rect()
        .width(Size::px(badge_size))
        .height(Size::px(badge_size))
        .corner_radius(CornerRadius::new_all(radius))
        .background(Color::WHITE)
        .center()
        .child(agent_logo_element(agent_id, logo_size, false));
    if let Some(gc) = glow_color {
        badge = badge.shadow(Shadow::new().y(4.0).blur(12.0).color(gc));
    } else {
        badge = badge.shadow(
            Shadow::new()
                .y(0.0)
                .blur(0.0)
                .spread(0.5)
                .color(Color::from_argb(36, 0, 0, 0)),
        );
    }
    badge.into_element()
}

/// Paints a dashed rounded-rectangle border with an optional fill, matching CSS `border: W dashed C`.
pub fn dashed_rounded_box_fill(
    bg: Color,
    stroke: Color,
    stroke_width: f32,
    radius: f32,
    dash_on: f32,
    dash_off: f32,
) -> Fill {
    use freya::engine::prelude::{Paint, PaintStyle, PathEffect, RRect, Rect, SkColor};
    let sk_bg = SkColor::from_argb(bg.a(), bg.r(), bg.g(), bg.b());
    let sk_stroke = SkColor::from_argb(stroke.a(), stroke.r(), stroke.g(), stroke.b());
    Fill::Callback(RenderCallback::new(move |ctx| {
        if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
            let w = ctx.size.width;
            let h = ctx.size.height;
            if w <= 0.0 || h <= 0.0 {
                return;
            }
            let inset = stroke_width * 0.5;
            let r = (radius - inset).max(0.0);
            let rrect = RRect::new_rect_xy(
                Rect::from_xywh(inset, inset, (w - stroke_width).max(0.0), (h - stroke_width).max(0.0)),
                r,
                r,
            );
            if bg.a() > 0 {
                let mut fill_paint = Paint::default();
                fill_paint.set_anti_alias(true);
                fill_paint.set_style(PaintStyle::Fill);
                fill_paint.set_color(sk_bg);
                canvas.draw_rrect(rrect, &fill_paint);
            }
            let mut stroke_paint = Paint::default();
            stroke_paint.set_anti_alias(true);
            stroke_paint.set_style(PaintStyle::Stroke);
            stroke_paint.set_stroke_width(stroke_width);
            stroke_paint.set_color(sk_stroke);
            if let Some(effect) = PathEffect::dash(&[dash_on, dash_off], 0.0) {
                stroke_paint.set_path_effect(effect);
            }
            canvas.draw_rrect(rrect, &stroke_paint);
        }
    }))
}
