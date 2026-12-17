/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Native Compositor Layers inspector secondary OS window (`CompositorLayersWindow` port) showing the live layer tree,
//! RGB outline swatches, visibility toggles, spatial/effect visual context chips, tile raster counters, and highlight
//! legend.

use crate::ui::core_view::{use_core, use_provide_core_with_observer};
use crate::ui::devtools::{GlassActionButton, GlassActionTone};
use crate::ui::kit::{Icon, IconSize, KitCheckbox, use_provide_text_focus};
use crate::ui::liquid_glass::{WindowGlass, use_glass_tokens};
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_provide_theme, use_theme};
use freya::prelude::*;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::devtools::{CompositorLayersSnapshot, DevToolsAction, VisualContextNodeKind};
use zendia_browser_core::model::TabId;

const WINDOW_WIDTH: f64 = 740.0;
const WINDOW_HEIGHT: f64 = 560.0;

fn rgb_u32_to_color(rgb: u32) -> Color {
    let r = ((rgb >> 16) & 0xFF) as u8;
    let g = ((rgb >> 8) & 0xFF) as u8;
    let b = (rgb & 0xFF) as u8;
    Color::from_rgb(r, g, b)
}

/// Shared handle managing the secondary Compositor Layers OS window opened from the browser.
#[derive(Clone, Default)]
pub struct CompositorLayersWindowHost {
    window_id: Arc<Mutex<Option<freya::winit::window::WindowId>>>,
    target_tab: Arc<Mutex<Option<TabId>>>,
}

impl CompositorLayersWindowHost {
    pub fn open_os_window(&self, core: Arc<dyn BrowserCore>, tab_id: Option<TabId>) {
        *self.target_tab.lock().unwrap_or_else(|e| e.into_inner()) = tab_id;
        if let Some(win_id) = *self.window_id.lock().unwrap_or_else(|e| e.into_inner()) {
            Platform::get().focus_window(win_id);
            return;
        }
        let slot = Arc::clone(&self.window_id);
        let on_close_slot = Arc::clone(&self.window_id);
        let close_core = Arc::clone(&core);
        let target_tab_slot = Arc::clone(&self.target_tab);
        spawn_global(async move {
            let app = CompositorLayersOsWindowApp {
                core,
                target_tab: target_tab_slot,
            };
            let glass = crate::ui::chrome::window_glass_enabled();
            let config = crate::ui::identity::window_config(app)
                .with_transparency(glass)
                .with_background(if glass { Color::TRANSPARENT } else { Color::WHITE })
                .with_title("Compositor Layers — Zendia")
                .with_size(WINDOW_WIDTH, WINDOW_HEIGHT)
                .with_min_size(560.0, 380.0)
                .with_on_close(move |_, _| {
                    *on_close_slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    let _ = close_core.invoke(Command::DevTools(DevToolsAction::CompositorLayerHover {
                        tab_id: None,
                        layer_id: None,
                    }));
                    let _ = close_core.invoke(Command::DevTools(DevToolsAction::CompositorLayerSelect {
                        tab_id: None,
                        layer_ids: Vec::new(),
                    }));
                    CloseDecision::Close
                });
            let launched = Platform::get().launch_window(config).await;
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(launched);
        });
    }

    pub fn close_os_window(&self) {
        if let Some(win_id) = self.window_id.lock().unwrap_or_else(|e| e.into_inner()).take() {
            Platform::get().close_window(win_id);
        }
    }
}

/// Installs [`CompositorLayersWindowHost`] into Freya context for the main browser window.
pub fn use_provide_compositor_layers_host() -> CompositorLayersWindowHost {
    let host = use_hook(CompositorLayersWindowHost::default);
    use_provide_context({
        let host = host.clone();
        move || host
    })
}

struct CompositorLayersOsWindowApp {
    core: Arc<dyn BrowserCore>,
    target_tab: Arc<Mutex<Option<TabId>>>,
}

impl App for CompositorLayersOsWindowApp {
    fn render(&self) -> impl IntoElement {
        let core = use_provide_core_with_observer(Arc::clone(&self.core), |_| {});
        let _theme = use_provide_theme(&core);
        let _appearance = crate::ui::theme::use_browser_glass_appearance(&core);
        let _text_focus = use_provide_text_focus();

        let tab_id = *self.target_tab.lock().unwrap_or_else(|e| e.into_inner());
        CompositorLayersView::new().target_tab(tab_id).in_os_window(true)
    }
}

/// Compositor Layers inspector UI usable both inside its own glass OS window and embedded in `zendia-gallery`.
#[derive(Clone, PartialEq)]
pub struct CompositorLayersView {
    snapshot_override: Option<CompositorLayersSnapshot>,
    target_tab: Option<TabId>,
    in_os_window: bool,
    key: DiffKey,
}

impl KeyExt for CompositorLayersView {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Default for CompositorLayersView {
    fn default() -> Self {
        Self::new()
    }
}

impl CompositorLayersView {
    pub fn new() -> Self {
        Self {
            snapshot_override: None,
            target_tab: None,
            in_os_window: false,
            key: DiffKey::None,
        }
    }

    pub fn with_snapshot(mut self, snapshot: CompositorLayersSnapshot) -> Self {
        self.snapshot_override = Some(snapshot);
        self
    }

    pub fn target_tab(mut self, tab_id: Option<TabId>) -> Self {
        self.target_tab = tab_id;
        self
    }

    pub fn in_os_window(mut self, in_window: bool) -> Self {
        self.in_os_window = in_window;
        self
    }
}

impl Component for CompositorLayersView {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut selected_ids = use_state(BTreeSet::<u64>::new);
        let mut local_hidden = use_state(BTreeSet::<u64>::new);
        let is_override = self.snapshot_override.is_some();

        let (resolved_tab_id, snapshot) = if let Some(snap) = &self.snapshot_override {
            let mut patched = snap.clone();
            let hidden_override = local_hidden.read();
            if !hidden_override.is_empty() {
                for layer in &mut patched.layers {
                    if hidden_override.contains(&layer.id) {
                        layer.hidden = !layer.hidden;
                    }
                }
            }
            (None, Some(patched))
        } else {
            let model = core.model().read();
            let tab_id = self.target_tab.or(model.active_tab);
            let snap = tab_id.and_then(|id| model.compositor_layers.get(&id).cloned());
            (tab_id, snap)
        };

        let glass_appearance = crate::ui::liquid_glass::use_glass_appearance();
        let pane_alpha = if self.in_os_window && crate::ui::chrome::window_glass_enabled() {
            (crate::ui::liquid_glass::window_pane_alpha(&glass_appearance) * 255.0).round() as u8
        } else {
            238
        };
        let bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(pane_alpha, 22, 24, 30),
            ResolvedScheme::Light => Color::from_argb(pane_alpha, 246, 247, 250),
        };
        let header_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(20, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(14, 0, 0, 0),
        };
        let divider = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(26, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(22, 0, 0, 0),
        };
        let row_sel_bg = theme.rgba(ThemeRole::Accent).with_alpha(0.20).to_color();
        let row_alt_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(10, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(8, 0, 0, 0),
        };
        let chip_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(24, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(16, 0, 0, 0),
        };

        let sel_snapshot: Vec<u64> = selected_ids.read().iter().copied().collect();
        let has_selection = !sel_snapshot.is_empty();
        let has_layers = snapshot.as_ref().is_some_and(|s| !s.layers.is_empty());

        let show_only_core = core.clone();
        let show_only_ids = sel_snapshot.clone();
        let show_all_core = core.clone();
        let reset_core = core.clone();

        let body_element: Element = if let Some(snap) = &snapshot {
            if snap.layers.is_empty() {
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .center()
                    .spacing(8.0)
                    .child(
                        Icon::new("compositor-layers")
                            .size(IconSize::Large)
                            .role(ThemeRole::TextMuted),
                    )
                    .child(
                        label()
                            .text("No compositor layers reported for this tab yet.")
                            .font_size(13.0)
                            .color(theme.color(ThemeRole::TextMuted)),
                    )
                    .into_element()
            } else {
                let rows: Vec<Element> = snap
                    .layers
                    .iter()
                    .enumerate()
                    .map(|(idx, layer)| {
                        let layer_id = layer.id;
                        let is_selected = selected_ids.read().contains(&layer_id);
                        let is_hidden = layer.hidden;
                        let outline_color = rgb_u32_to_color(layer.rgb_of_outline);

                        let toggle_core = core.clone();
                        let select_core = core.clone();
                        let hover_in_core = core.clone();
                        let hover_out_core = core.clone();

                        let row_bg = if is_selected {
                            row_sel_bg
                        } else if idx % 2 == 1 {
                            row_alt_bg
                        } else {
                            Color::TRANSPARENT
                        };

                        let (rx, ry, rw, rh) = layer.visible_rect;
                        let rect_str = format!("({rx}, {ry}) {rw}×{rh}");

                        let node_chips: Vec<Element> = layer
                            .nodes
                            .iter()
                            .take(4)
                            .enumerate()
                            .map(|(nidx, node)| {
                                let prefix = node.kind.prefix();
                                let kind_color = match node.kind {
                                    VisualContextNodeKind::Spatial => theme.color(ThemeRole::Accent),
                                    VisualContextNodeKind::Effect => theme.color(ThemeRole::Warning),
                                };
                                let tag = if node.element.trim().is_empty() {
                                    format!("{prefix}{}", node.index)
                                } else {
                                    format!("{prefix}{} · {}", node.index, node.element.trim())
                                };
                                rect()
                                    .key(("node", nidx))
                                    .padding(Gaps::new(1.0, 6.0, 1.0, 6.0))
                                    .corner_radius(CornerRadius::new_all(5.0))
                                    .background(chip_bg)
                                    .child(
                                        label()
                                            .text(tag)
                                            .font_size(10.5)
                                            .font_family("monospace")
                                            .color(kind_color)
                                            .max_lines(1),
                                    )
                                    .into_element()
                            })
                            .collect();

                        let raster_text = if layer.tiles_rastered_since_reset == 0 {
                            "0 tiles".to_string()
                        } else if layer.raster_causes_since_reset.is_empty() {
                            format!("{} tiles", layer.tiles_rastered_since_reset)
                        } else {
                            format!(
                                "{} tiles ({})",
                                layer.tiles_rastered_since_reset, layer.raster_causes_since_reset
                            )
                        };

                        rect()
                            .key(("layer", layer_id))
                            .width(Size::fill())
                            .padding(Gaps::new(8.0, 14.0, 8.0, 14.0))
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(10.0)
                            .background(row_bg)
                            .opacity(if is_hidden { 0.55 } else { 1.0 })
                            .cursor(CursorIcon::Pointer)
                            .on_pointer_over(move |_| {
                                if !is_override {
                                    hover_in_core.invoke_or_log(Command::DevTools(
                                        DevToolsAction::CompositorLayerHover {
                                            tab_id: resolved_tab_id,
                                            layer_id: Some(layer_id),
                                        },
                                    ));
                                }
                            })
                            .on_pointer_out(move |_| {
                                if !is_override {
                                    hover_out_core.invoke_or_log(Command::DevTools(
                                        DevToolsAction::CompositorLayerHover {
                                            tab_id: resolved_tab_id,
                                            layer_id: None,
                                        },
                                    ));
                                }
                            })
                            .on_press(move |_| {
                                let next_vec = {
                                    let mut set = selected_ids.write();
                                    if set.contains(&layer_id) && set.len() == 1 {
                                        set.clear();
                                    } else {
                                        set.clear();
                                        set.insert(layer_id);
                                    }
                                    set.iter().copied().collect::<Vec<_>>()
                                };
                                if !is_override {
                                    select_core.invoke_or_log(Command::DevTools(
                                        DevToolsAction::CompositorLayerSelect {
                                            tab_id: resolved_tab_id,
                                            layer_ids: next_vec,
                                        },
                                    ));
                                }
                            })
                            // Visibility checkbox (checked == visible)
                            .child(KitCheckbox::new(!is_hidden).on_toggle(move |visible: bool| {
                                if is_override {
                                    let mut set = local_hidden.write();
                                    if !set.remove(&layer_id) {
                                        set.insert(layer_id);
                                    }
                                } else {
                                    toggle_core.invoke_or_log(Command::DevTools(
                                        DevToolsAction::CompositorLayerSetHidden {
                                            tab_id: resolved_tab_id,
                                            layer_id,
                                            hidden: !visible,
                                        },
                                    ));
                                }
                            }))
                            // RGB outline color swatch
                            .child(
                                rect()
                                    .width(Size::px(12.0))
                                    .height(Size::px(12.0))
                                    .corner_radius(CornerRadius::new_all(3.0))
                                    .background(outline_color)
                                    .border(
                                        Border::new()
                                            .width(1.0)
                                            .alignment(BorderAlignment::Inner)
                                            .fill(Color::from_argb(90, 255, 255, 255)),
                                    ),
                            )
                            // Main layer details
                            .child(
                                rect()
                                    .width(Size::flex(1.0))
                                    .spacing(3.0)
                                    .child(
                                        rect()
                                            .width(Size::fill())
                                            .direction(Direction::Horizontal)
                                            .content(Content::Flex)
                                            .cross_align(Alignment::center())
                                            .spacing(8.0)
                                            .child(
                                                label()
                                                    .text(layer.name.clone())
                                                    .font_size(12.5)
                                                    .font_weight(FontWeight::SEMI_BOLD)
                                                    .color(theme.color(ThemeRole::Text))
                                                    .max_lines(1),
                                            )
                                            .child(
                                                label()
                                                    .text(layer.details.clone())
                                                    .width(Size::flex(1.0))
                                                    .font_size(11.5)
                                                    .color(theme.color(ThemeRole::TextMuted))
                                                    .max_lines(1)
                                                    .text_overflow(TextOverflow::Ellipsis),
                                            )
                                            .child(
                                                label()
                                                    .text(rect_str)
                                                    .font_size(11.0)
                                                    .font_family("monospace")
                                                    .color(theme.color(ThemeRole::TextMuted))
                                                    .max_lines(1),
                                            ),
                                    )
                                    .child(
                                        rect()
                                            .width(Size::fill())
                                            .direction(Direction::Horizontal)
                                            .content(Content::Flex)
                                            .cross_align(Alignment::center())
                                            .spacing(6.0)
                                            .children(node_chips)
                                            .child(rect().width(Size::flex(1.0)))
                                            .child(
                                                label()
                                                    .text(raster_text)
                                                    .font_size(11.0)
                                                    .font_family("monospace")
                                                    .color(if layer.tiles_rastered_since_reset > 0 {
                                                        theme.color(ThemeRole::Text)
                                                    } else {
                                                        theme.color(ThemeRole::TextMuted)
                                                    })
                                                    .max_lines(1),
                                            ),
                                    ),
                            )
                            .into_element()
                    })
                    .collect();

                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .child(rect().width(Size::fill()).children(rows))
                    .into_element()
            }
        } else {
            rect()
                .width(Size::fill())
                .height(Size::flex(1.0))
                .center()
                .spacing(8.0)
                .child(
                    Icon::new("compositor-layers")
                        .size(IconSize::Large)
                        .role(ThemeRole::TextMuted),
                )
                .child(
                    label()
                        .text("Enable Compositor Layers from the Developer menu to inspect live layers.")
                        .font_size(12.5)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .into_element()
        };

        let footer_summary = snapshot
            .as_ref()
            .map(|s| {
                let mut parts = Vec::new();
                if !s.summary_of_last_frame.is_empty() {
                    parts.push(s.summary_of_last_frame.clone());
                }
                if !s.summary_since_reset.is_empty() {
                    parts.push(s.summary_since_reset.clone());
                }
                parts.join("  ·  ")
            })
            .unwrap_or_default();

        let highlight_chips: Vec<Element> = snapshot
            .as_ref()
            .map(|s| {
                s.tile_highlights
                    .iter()
                    .enumerate()
                    .map(|(idx, hl)| {
                        rect()
                            .key(("hl", idx))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(5.0)
                            .child(
                                rect()
                                    .width(Size::px(10.0))
                                    .height(Size::px(10.0))
                                    .corner_radius(CornerRadius::new_all(3.0))
                                    .background(rgb_u32_to_color(hl.rgb)),
                            )
                            .child(
                                label()
                                    .text(hl.raster_cause.clone())
                                    .font_size(11.0)
                                    .color(theme.color(ThemeRole::TextMuted))
                                    .max_lines(1),
                            )
                            .into_element()
                    })
                    .collect()
            })
            .unwrap_or_default();

        let notes_text = snapshot
            .as_ref()
            .filter(|s| !s.notes.is_empty())
            .map(|s| s.notes.join(" · "));

        let content = rect()
            .width(Size::fill())
            .height(Size::fill())
            .background(bg)
            .content(Content::Flex)
            // Toolbar header
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(12.0, 16.0, 12.0, 16.0))
                    .background(header_bg)
                    .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(divider))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        Icon::new("compositor-layers")
                            .size(IconSize::Regular)
                            .role(ThemeRole::Accent),
                    )
                    .child(
                        label()
                            .text("Compositor Layers")
                            .font_size(14.5)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1),
                    )
                    .child(rect().width(Size::flex(1.0)))
                    .child(
                        GlassActionButton::new("Show Only Selected")
                            .tone(GlassActionTone::Secondary)
                            .compact(true)
                            .enabled(has_selection)
                            .on_press(move |_| {
                                if !is_override {
                                    show_only_core.invoke_or_log(Command::DevTools(
                                        DevToolsAction::CompositorLayerShowOnly {
                                            tab_id: resolved_tab_id,
                                            layer_ids: show_only_ids.clone(),
                                        },
                                    ));
                                }
                            }),
                    )
                    .child(
                        GlassActionButton::new("Show All")
                            .tone(GlassActionTone::Secondary)
                            .compact(true)
                            .enabled(has_layers)
                            .on_press(move |_| {
                                if is_override {
                                    local_hidden.write().clear();
                                } else {
                                    show_all_core.invoke_or_log(Command::DevTools(
                                        DevToolsAction::CompositorLayerShowAll {
                                            tab_id: resolved_tab_id,
                                        },
                                    ));
                                }
                            }),
                    )
                    .child(
                        GlassActionButton::new("Reset Raster Counts")
                            .tone(GlassActionTone::Secondary)
                            .compact(true)
                            .enabled(has_layers)
                            .on_press(move |_| {
                                if !is_override {
                                    reset_core.invoke_or_log(Command::DevTools(
                                        DevToolsAction::CompositorLayerResetRasterCounts {
                                            tab_id: resolved_tab_id,
                                        },
                                    ));
                                }
                            }),
                    ),
            )
            // Scrollable layer list
            .child(body_element)
            // Summary + highlight legend footer
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(8.0, 16.0, 10.0, 16.0))
                    .background(header_bg)
                    .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(divider))
                    .spacing(6.0)
                    .maybe_child((!footer_summary.is_empty()).then(|| {
                        label()
                            .text(footer_summary)
                            .font_size(11.5)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(2)
                    }))
                    .maybe_child((!highlight_chips.is_empty() || notes_text.is_some()).then(|| {
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(12.0)
                            .children(highlight_chips)
                            .child(rect().width(Size::flex(1.0)))
                            .maybe_child(notes_text.map(|note| {
                                label()
                                    .text(note)
                                    .font_size(11.0)
                                    .color(theme.color(ThemeRole::TextMuted))
                                    .max_lines(1)
                            }))
                    })),
            );

        let glass_tokens = use_glass_tokens();
        content
            .maybe_child(self.in_os_window.then(|| WindowGlass::new(glass_tokens)))
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
