/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Liquid Glass tab-level DRM notification bars matching old Zendia / Firefox's Widevine prompts:
//! - Installing: `"Installing components needed to play the audio or video on this page"`
//! - Enable DRM: `"To play video/audio on this page, you need to enable DRM"` + **Enable DRM** + **Learn more**
//! - Crashed: `"The Widevine Content Decryption Module provided by Google Inc. has crashed."` + **Reload**
//!
//! Never shows a `"Playing DRM content"` doorhanger (matches old Zendia's Zen patch).

use crate::ui::core_view::use_core;
use crate::ui::devtools::{GlassActionButton, GlassActionTone};
use crate::ui::kit::{Icon, IconButton, IconSize, Spinner, surface_glass, use_surface_theme};
use crate::ui::theme::ThemeRole;
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::drm::DrmBarKind;
use zendia_browser_core::model::TabId;

/// Liquid Glass DRM notification bar displayed directly above the page surface for the active tab.
#[derive(Clone, PartialEq)]
pub struct DrmNotificationBar {
    /// Optional static preview override used by gallery states; reads active tab's live core state when `None`.
    preview_override: Option<DrmBarKind>,
    key: DiffKey,
}

impl KeyExt for DrmNotificationBar {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Default for DrmNotificationBar {
    fn default() -> Self {
        Self::new()
    }
}

impl DrmNotificationBar {
    pub fn new() -> Self {
        Self {
            preview_override: None,
            key: DiffKey::None,
        }
    }

    pub fn with_preview(kind: DrmBarKind) -> Self {
        Self {
            preview_override: Some(kind),
            key: DiffKey::None,
        }
    }
}

impl Component for DrmNotificationBar {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();

        let (tab_id, kind) = if let Some(override_kind) = &self.preview_override {
            (TabId(1), Some(override_kind.clone()))
        } else {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(SliceMask::PAGE | SliceMask::TABS);
            let active = model.active_tab;
            let bar = active.and_then(|tid| model.drm.bar_for_tab(tid).cloned());
            (active.unwrap_or(TabId(0)), bar)
        };

        let Some(kind) = kind else {
            return rect().width(Size::px(0.0)).height(Size::px(0.0)).into_element();
        };

        let accent_color = theme.color(ThemeRole::Accent);
        let text_color = theme.color(ThemeRole::Text);

        let (leading_icon, message, actions): (Element, String, Vec<Element>) = match &kind {
            DrmBarKind::Installing => (
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .child(Spinner::new(14.0, accent_color))
                    .child(Icon::new("drm").size(IconSize::Regular).role(ThemeRole::Accent))
                    .into_element(),
                "Installing components needed to play the audio or video on this page".to_string(),
                Vec::new(),
            ),
            DrmBarKind::EnableDrm => {
                let enable_core = core.clone();
                let learn_core = core.clone();
                (
                    Icon::new("drm")
                        .size(IconSize::Regular)
                        .role(ThemeRole::Accent)
                        .into_element(),
                    "To play video/audio on this page, you need to enable DRM".to_string(),
                    vec![
                        GlassActionButton::new("Enable DRM")
                            .tone(GlassActionTone::Primary)
                            .compact(true)
                            .on_press(move |_| {
                                enable_core.invoke_or_log(Command::DrmEnableFromBar { tab_id });
                            })
                            .into_element(),
                        GlassActionButton::new("Learn more")
                            .tone(GlassActionTone::Secondary)
                            .compact(true)
                            .on_press(move |_| {
                                learn_core.invoke_or_log(Command::DrmOpenLearnMore);
                            })
                            .into_element(),
                    ],
                )
            }
            DrmBarKind::Crashed { .. } => {
                let reload_core = core.clone();
                (
                    Icon::new("warning")
                        .size(IconSize::Regular)
                        .role(ThemeRole::Warning)
                        .into_element(),
                    "The Widevine Content Decryption Module provided by Google Inc. has crashed.".to_string(),
                    vec![
                        GlassActionButton::new("Reload")
                            .tone(GlassActionTone::Primary)
                            .compact(true)
                            .on_press(move |_| {
                                reload_core.invoke_or_log(Command::DrmReloadAfterCrash { tab_id });
                            })
                            .into_element(),
                    ],
                )
            }
        };

        let dismiss_core = core.clone();
        let dismiss_btn = IconButton::new("close", "Dismiss DRM notice")
            .size(24.0)
            .icon_size(IconSize::Small)
            .on_press(move |_| {
                dismiss_core.invoke_or_log(Command::DrmDismissBar { tab_id });
            });

        rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 8.0, 2.0, 8.0))
            .child(
                surface_glass(10.0).elevated(false).width(Size::fill()).child(
                    rect()
                        .width(Size::fill())
                        .min_height(Size::px(36.0))
                        .padding(Gaps::new(4.0, 8.0, 4.0, 12.0))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(leading_icon)
                        .child(
                            label()
                                .text(message)
                                .width(Size::flex(1.0))
                                .font_size(12.5)
                                .font_weight(FontWeight::MEDIUM)
                                .color(text_color)
                                .max_lines(2)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .children(actions)
                        .child(dismiss_btn),
                ),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
