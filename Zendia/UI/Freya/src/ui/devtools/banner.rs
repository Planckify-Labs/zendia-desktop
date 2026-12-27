/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Liquid Glass DevTools banner rendered under the toolbar when Ladybird's DevTools server is enabled
//! (mirrors upstream `UI/Qt/DevToolsBanner.cpp`: `"DevTools is enabled on port N"`, `"Launch client"`, `"Disable"`).

use crate::ui::core_view::use_core;
use crate::ui::devtools::{GlassActionButton, GlassActionTone};
use crate::ui::kit::{Icon, IconSize, surface_glass, use_surface_theme};
use crate::ui::theme::ThemeRole;
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::devtools::DevToolsAction;

/// Slim glass banner shown under the browser toolbar while DevTools is active.
#[derive(Clone, PartialEq)]
pub struct DevToolsBanner {
    /// Optional static port override used by gallery previews; reads live core state when `None`.
    port_override: Option<u16>,
    key: DiffKey,
}

impl KeyExt for DevToolsBanner {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Default for DevToolsBanner {
    fn default() -> Self {
        Self::new()
    }
}

impl DevToolsBanner {
    pub fn new() -> Self {
        Self {
            port_override: None,
            key: DiffKey::None,
        }
    }

    pub fn with_port(port: u16) -> Self {
        Self {
            port_override: Some(port),
            key: DiffKey::None,
        }
    }
}

impl Component for DevToolsBanner {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();

        let (enabled, port, dock_open, show_external_banner) = if let Some(port) = self.port_override {
            (true, Some(port), false, true)
        } else {
            let model = core.read_slices(crate::ui::core_view::SliceMask::DEVTOOLS);
            (
                model.devtools.enabled,
                model.devtools.port,
                model.devtools.dock_open,
                model.devtools.show_external_banner,
            )
        };

        if !enabled || dock_open || !show_external_banner {
            return rect().width(Size::px(0.0)).height(Size::px(0.0)).into_element();
        }

        let status_text = match port {
            Some(p) => format!("DevTools is enabled on port {p}"),
            None => "DevTools is enabled".to_string(),
        };

        let dock_core = core.clone();
        let launch_core = core.clone();
        let disable_core = core.clone();

        rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 8.0, 2.0, 8.0))
            .child(
                surface_glass(10.0).elevated(false).width(Size::fill()).child(
                    rect()
                        .width(Size::fill())
                        .height(Size::px(34.0))
                        .padding(Gaps::new(0.0, 10.0, 0.0, 12.0))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(
                            Icon::new("developer-tools")
                                .size(IconSize::Regular)
                                .role(ThemeRole::Accent),
                        )
                        .child(
                            label()
                                .text(status_text)
                                .width(Size::flex(1.0))
                                .font_size(12.5)
                                .font_weight(FontWeight::MEDIUM)
                                .color(theme.color(ThemeRole::Text))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .child(
                            GlassActionButton::new("Open Dock")
                                .tone(GlassActionTone::Primary)
                                .compact(true)
                                .on_press(move |_| {
                                    dock_core
                                        .invoke_or_log(Command::DevTools(DevToolsAction::DockOpen { panel: None }));
                                }),
                        )
                        .child(
                            GlassActionButton::new("Firefox")
                                .tone(GlassActionTone::Secondary)
                                .compact(true)
                                .on_press(move |_| {
                                    launch_core.invoke_or_log(Command::DevTools(DevToolsAction::LaunchClient {
                                        tab_id: None,
                                    }));
                                }),
                        )
                        .child(
                            GlassActionButton::new("Disable")
                                .tone(GlassActionTone::Secondary)
                                .compact(true)
                                .on_press(move |_| {
                                    disable_core.invoke_or_log(Command::DevTools(DevToolsAction::Toggle));
                                }),
                        ),
                ),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
