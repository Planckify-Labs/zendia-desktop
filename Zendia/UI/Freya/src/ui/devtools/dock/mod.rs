/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Native Liquid Glass docked Developer Tools shell (`Inspector`, `Console`, `Debugger`, `Network`, `Style Editor`,
//! `Storage`, `Accessibility`) with Element Picker, Bottom/Right/Left docking, drag resize, and Split Console drawer.

mod accessibility;
mod console;
mod debugger;
mod inspector;
mod network;
mod storage;
mod style_editor;

use crate::devtools_client::{
    ConsoleLevel, DevToolsClientCommand, DevToolsConnectionState, DevToolsSessionController, DevToolsSnapshot,
    StorageKind,
};
use crate::ui::core_view::use_core;
use crate::ui::devtools::{GlassActionButton, GlassActionTone};
use crate::ui::kit::{Icon, IconSize, surface_glass};
use crate::ui::page::screenshot::try_use_screenshot_tool;
use crate::ui::theme::{ResolvedScheme, ResolvedTheme, ThemeRole, use_theme};
use freya::prelude::*;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::devtools::{
    DevToolsAction, DevToolsDockSide, DevToolsPanelTab, MAX_DEVTOOLS_DOCK_SIZE, MIN_DEVTOOLS_DOCK_SIZE,
};

/// Installs [`DevToolsSessionController`] into Freya context for the browser window.
pub fn use_provide_devtools_session(controller: Arc<DevToolsSessionController>) -> Arc<DevToolsSessionController> {
    use_provide_context({
        let c = Arc::clone(&controller);
        move || c
    })
}

/// Consumes the active window's [`DevToolsSessionController`], if installed.
pub fn try_use_devtools_session() -> Option<Arc<DevToolsSessionController>> {
    try_consume_context::<Arc<DevToolsSessionController>>()
}

/// Copies `text` to the system clipboard cleanly.
pub(crate) fn copy_to_clipboard(text: impl Into<String>) {
    let _ = freya::clipboard::Clipboard::set(text.into());
}

/// Native docked Developer Tools pane rendered at the bottom, right, or left of the page card.
#[derive(Clone, PartialEq)]
pub struct DevToolsDockPane {
    snapshot_override: Option<DevToolsSnapshot>,
    panel_override: Option<DevToolsPanelTab>,
    side_override: Option<DevToolsDockSide>,
    key: DiffKey,
}

impl KeyExt for DevToolsDockPane {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Default for DevToolsDockPane {
    fn default() -> Self {
        Self::new()
    }
}

impl DevToolsDockPane {
    pub fn new() -> Self {
        Self {
            snapshot_override: None,
            panel_override: None,
            side_override: None,
            key: DiffKey::None,
        }
    }

    pub fn with_snapshot(mut self, snapshot: DevToolsSnapshot) -> Self {
        self.snapshot_override = Some(snapshot);
        self
    }

    pub fn with_panel(mut self, panel: DevToolsPanelTab) -> Self {
        self.panel_override = Some(panel);
        self
    }

    pub fn with_side(mut self, side: DevToolsDockSide) -> Self {
        self.side_override = Some(side);
        self
    }
}

impl Component for DevToolsDockPane {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let session = try_use_devtools_session();
        let screenshot_tool = try_use_screenshot_tool();

        let (dock_open, dock_side, dock_size, active_panel, split_console, port, active_view_id, pending_inspect_tab) = {
            let model = core.model().read();
            let view_id = model.active_tab.and_then(|tid| model.tab(tid)).and_then(|t| t.view_id);
            (
                model.devtools.dock_open,
                self.side_override.unwrap_or(model.devtools.dock_side),
                model.devtools.dock_size,
                self.panel_override.unwrap_or(model.devtools.active_panel),
                model.devtools.split_console,
                model.devtools.port,
                view_id,
                model.devtools.pending_inspect_tab,
            )
        };

        let is_preview = self.snapshot_override.is_some();
        let visible = is_preview || dock_open;

        // Reactive version tick polling the background RDP thread snapshot while docked.
        let mut snap_version = use_state(|| 0u64);
        let mut last_attached = use_state(|| None::<(u16, u64)>);
        let mut last_inspected_seq = use_state(|| 0u64);

        use_hook({
            let session = session.clone();
            move || {
                if let Some(session) = session {
                    spawn(async move {
                        loop {
                            timer(Duration::from_millis(70)).await;
                            let v = session.version();
                            if *snap_version.peek() != v {
                                snap_version.set(v);
                            }
                        }
                    });
                }
            }
        });

        // Attach/detach the RDP session when visibility, port, or active tab changes.
        if !is_preview && let Some(session) = &session {
            let target = if visible { port.zip(active_view_id) } else { None };
            if *last_attached.peek() != target {
                last_attached.set(target);
                match target {
                    Some((p, vid)) => session.attach(p, vid),
                    None => session.detach(),
                }
            }
            // Dispatch any queued right-click "Inspect Element" ONLY after WalkerActor + FrameActor are ready!
            if let Some(tab_id) = pending_inspect_tab
                && session.is_ready_for_inspect()
            {
                core.invoke_or_log(Command::DevTools(DevToolsAction::TriggerInspectElement {
                    tab_id: Some(tab_id),
                }));
            }
        }

        // Unconditional panel UI state hooks (Freya hook order rule).
        // Inspector
        let dom_filter = use_state(String::new);
        let style_subtab = use_state(|| 0u8); // 0=Rules, 1=Computed, 2=Layout, 3=Fonts
        let style_filter = use_state(String::new);
        let show_edit_bar = use_state(|| false);
        let inline_style_prop = use_state(String::new);
        let inline_style_val = use_state(String::new);
        let attr_name_input = use_state(String::new);
        let attr_val_input = use_state(String::new);
        let html_editor_open = use_state(|| false);
        let html_editor_buf = use_state(String::new);

        // Console
        let console_input = use_state(String::new);
        let console_filter = use_state(|| None::<ConsoleLevel>);
        let console_search = use_state(String::new);
        let console_history = use_state(Vec::<String>::new);
        let console_hist_idx = use_state(|| None::<usize>);
        let expanded_obj_set = use_state(HashSet::<String>::new);

        // Debugger
        let source_filter = use_state(String::new);

        // Network
        let network_filter = use_state(String::new);
        let network_cat = use_state(|| "all".to_string());
        let network_detail_tab = use_state(|| 0u8); // 0=Headers, 1=Request, 2=Response, 3=Timings
        let network_scroll = use_scroll_controller(ScrollConfig::default);
        let network_viewport_height = use_state(|| 360.0f32);

        // Style Editor
        let style_sheet_filter = use_state(String::new);

        // Storage
        let storage_kind = use_state(|| StorageKind::Cookies);
        let storage_filter = use_state(String::new);
        let storage_selected = use_state(|| None::<(String, String)>); // (name, value)
        let storage_add_name = use_state(String::new);
        let storage_add_val = use_state(String::new);
        let storage_add_open = use_state(|| false);
        let storage_scroll = use_scroll_controller(ScrollConfig::default);
        let storage_viewport_height = use_state(|| 360.0f32);

        // Resize drag state
        let mut dragging = use_state(|| false);
        let mut drag_start_pos = use_state(|| 0.0f32);
        let mut drag_start_size = use_state(|| dock_size as f32);

        if !visible {
            return rect().width(Size::px(0.0)).height(Size::px(0.0)).into_element();
        }

        let _ver = *snap_version.read();
        let snapshot = if let Some(ref ov) = self.snapshot_override {
            ov.clone()
        } else if let Some(ref sess) = session {
            sess.snapshot()
        } else {
            DevToolsSnapshot::default()
        };

        // Auto-switch to Inspector whenever a node is picked or inspected via context menu / Accessibility jump.
        if !is_preview && snapshot.last_inspected_seq > *last_inspected_seq.peek() {
            last_inspected_seq.set(snapshot.last_inspected_seq);
            if active_panel != DevToolsPanelTab::Inspector {
                core.invoke_or_log(Command::DevTools(DevToolsAction::SelectPanel {
                    panel: DevToolsPanelTab::Inspector,
                }));
            }
        }

        let is_bottom = dock_side == DevToolsDockSide::Bottom;
        let is_left = dock_side == DevToolsDockSide::Left;
        let is_narrow = dock_side.is_side_dock();

        let pane_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(236, 20, 22, 30),
            ResolvedScheme::Light => Color::from_argb(242, 246, 247, 251),
        };
        let divider_col = theme.color(ThemeRole::Border);

        let resize_core = core.clone();
        let resize_handle = rect()
            .width(if is_bottom { Size::fill() } else { Size::px(6.0) })
            .height(if is_bottom { Size::px(6.0) } else { Size::fill() })
            .cursor(if is_bottom {
                CursorIcon::NsResize
            } else {
                CursorIcon::EwResize
            })
            .background(if *dragging.read() {
                theme.rgba(ThemeRole::Accent).with_alpha(0.35).to_color()
            } else {
                Color::TRANSPARENT
            })
            .on_pointer_down(move |e: Event<PointerEventData>| {
                e.stop_propagation();
                let loc = e.global_location();
                dragging.set(true);
                drag_start_pos.set(if is_bottom { loc.y as f32 } else { loc.x as f32 });
                drag_start_size.set(dock_size as f32);
            })
            .on_global_pointer_move(move |e: Event<PointerEventData>| {
                if !*dragging.peek() {
                    return;
                }
                let loc = e.global_location();
                let cur = if is_bottom { loc.y as f32 } else { loc.x as f32 };
                let delta = if is_left {
                    cur - *drag_start_pos.peek()
                } else {
                    *drag_start_pos.peek() - cur
                };
                let next = (*drag_start_size.peek() + delta)
                    .round()
                    .clamp(MIN_DEVTOOLS_DOCK_SIZE as f32, MAX_DEVTOOLS_DOCK_SIZE as f32)
                    as u32;
                resize_core.invoke_or_log(Command::DevTools(DevToolsAction::SetDockSize { size: next }));
            })
            .on_global_pointer_up(move |_| {
                if *dragging.peek() {
                    dragging.set(false);
                }
            });

        let header = render_header(
            &core,
            &theme,
            active_panel,
            dock_side,
            split_console,
            &snapshot,
            session.clone(),
        );

        let body: Element = match active_panel {
            DevToolsPanelTab::Inspector => inspector::render(
                &theme,
                &snapshot,
                session.clone(),
                inspector::InspectorUiState {
                    dom_filter,
                    style_subtab,
                    style_filter,
                    show_edit_bar,
                    inline_style_prop,
                    inline_style_val,
                    attr_name_input,
                    attr_val_input,
                    html_editor_open,
                    html_editor_buf,
                },
                screenshot_tool.zip(active_view_id).map(|(tool, view_id)| {
                    let core = core.clone();
                    Callback::new(move |(path, tag): (Vec<i32>, String)| {
                        tool.save_element_as_svg(&core, view_id, path, tag);
                    })
                }),
                is_narrow,
            ),
            DevToolsPanelTab::Console => console::render(
                &theme,
                &snapshot,
                session.clone(),
                console::ConsoleUiState {
                    input: console_input,
                    filter: console_filter,
                    search: console_search,
                    history: console_history,
                    hist_idx: console_hist_idx,
                    expanded_objects: expanded_obj_set,
                },
                false,
            ),
            DevToolsPanelTab::Debugger => {
                debugger::render(&theme, &snapshot, session.clone(), source_filter, is_narrow)
            }
            DevToolsPanelTab::Network => network::render(
                &theme,
                &snapshot,
                session.clone(),
                network::NetworkUiState {
                    filter: network_filter,
                    category: network_cat,
                    detail_tab: network_detail_tab,
                    scroll: network_scroll,
                    viewport_height: network_viewport_height,
                },
                is_narrow,
            ),
            DevToolsPanelTab::StyleEditor => {
                style_editor::render(&theme, &snapshot, session.clone(), style_sheet_filter, is_narrow)
            }
            DevToolsPanelTab::Storage => storage::render(
                &theme,
                &snapshot,
                session.clone(),
                storage::StorageUiState {
                    selected_kind: storage_kind,
                    filter: storage_filter,
                    selected_row: storage_selected,
                    add_name: storage_add_name,
                    add_val: storage_add_val,
                    add_open: storage_add_open,
                    scroll: storage_scroll,
                    viewport_height: storage_viewport_height,
                },
                is_narrow,
            ),
            DevToolsPanelTab::Accessibility => accessibility::render(&theme, &snapshot, session.clone(), is_narrow),
        };

        let show_split_drawer = split_console && active_panel != DevToolsPanelTab::Console;
        let split_drawer = show_split_drawer.then(|| {
            rect()
                .width(Size::fill())
                .height(Size::px(170.0))
                .overflow(Overflow::Clip)
                .content(Content::Flex)
                .direction(Direction::Vertical)
                .child(rect().width(Size::fill()).height(Size::px(1.0)).background(divider_col))
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::flex(1.0))
                        .overflow(Overflow::Clip)
                        .child(console::render(
                            &theme,
                            &snapshot,
                            session.clone(),
                            console::ConsoleUiState {
                                input: console_input,
                                filter: console_filter,
                                search: console_search,
                                history: console_history,
                                hist_idx: console_hist_idx,
                                expanded_objects: expanded_obj_set,
                            },
                            true,
                        )),
                )
        });

        let esc_core = core.clone();
        let esc_sess = session.clone();
        let picker_is_on = snapshot.picker_active;
        let container = surface_glass(12.0)
            .elevated(false)
            .width(Size::fill())
            .height(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .background(pane_bg)
                    .corner_radius(CornerRadius::new_all(12.0))
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(divider_col),
                    )
                    .content(Content::Flex)
                    .direction(Direction::Vertical)
                    .on_key_down(move |e: Event<KeyboardEventData>| {
                        if matches!(e.key, Key::Named(NamedKey::Escape)) {
                            e.stop_propagation();
                            if picker_is_on {
                                if let Some(ref s) = esc_sess {
                                    s.send(DevToolsClientCommand::CancelPicker);
                                }
                            } else {
                                esc_core.invoke_or_log(Command::DevTools(DevToolsAction::ToggleSplitConsole));
                            }
                        }
                    })
                    .child(header)
                    .child(rect().width(Size::fill()).height(Size::px(1.0)).background(divider_col))
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::flex(1.0))
                            .overflow(Overflow::Clip)
                            .child(body),
                    )
                    .maybe_child(split_drawer),
            );

        if is_preview {
            return container.into_element();
        }

        let pane_slot = rect()
            .width(if is_bottom { Size::fill() } else { Size::flex(1.0) })
            .height(if is_bottom { Size::flex(1.0) } else { Size::fill() })
            .child(container);

        let outer = rect()
            .width(if is_bottom {
                Size::fill()
            } else {
                Size::px(dock_size as f32 + 6.0)
            })
            .height(if is_bottom {
                Size::px(dock_size as f32 + 6.0)
            } else {
                Size::fill()
            })
            .content(Content::Flex)
            .direction(if is_bottom {
                Direction::Vertical
            } else {
                Direction::Horizontal
            });

        if is_left {
            outer.child(pane_slot).child(resize_handle).into_element()
        } else {
            outer.child(resize_handle).child(pane_slot).into_element()
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

fn render_header(
    core: &crate::ui::core_view::CoreView,
    theme: &ResolvedTheme,
    active_panel: DevToolsPanelTab,
    dock_side: DevToolsDockSide,
    split_console: bool,
    snapshot: &DevToolsSnapshot,
    session: Option<Arc<DevToolsSessionController>>,
) -> Element {
    let status_text = match &snapshot.connection {
        DevToolsConnectionState::Connected => {
            if snapshot.debug_paused {
                "Paused".to_string()
            } else if let Some(p) = snapshot.port {
                format!(":{p}")
            } else {
                "Connected".to_string()
            }
        }
        DevToolsConnectionState::Connecting => "Connecting…".to_string(),
        DevToolsConnectionState::Disconnected => "Offline".to_string(),
        DevToolsConnectionState::Error(msg) => format!("Err: {msg}"),
    };
    let status_color = match &snapshot.connection {
        DevToolsConnectionState::Connected => {
            if snapshot.debug_paused {
                theme.color(ThemeRole::Warning)
            } else {
                theme.color(ThemeRole::Success)
            }
        }
        DevToolsConnectionState::Error(_) => theme.color(ThemeRole::Danger),
        _ => theme.color(ThemeRole::TextMuted),
    };

    let dock_core = core.clone();
    let split_core = core.clone();
    let ext_core = core.clone();
    let close_core = core.clone();
    let picker_sess = session;
    let picker_active = snapshot.picker_active;
    let is_narrow = dock_side.is_side_dock();

    let picker_btn = rect()
        .padding(Gaps::new(4.0, 7.0, 4.0, 7.0))
        .corner_radius(CornerRadius::new_all(6.0))
        .background(if picker_active {
            theme.color(ThemeRole::Accent)
        } else {
            Color::TRANSPARENT
        })
        .cursor(CursorIcon::Pointer)
        .on_press(move |_| {
            if let Some(ref s) = picker_sess {
                s.send(DevToolsClientCommand::TogglePicker);
            }
        })
        .child(
            label()
                .text("⌖")
                .font_size(14.0)
                .font_weight(FontWeight::BOLD)
                .color(if picker_active {
                    theme.color(ThemeRole::TextOnAccent)
                } else {
                    theme.color(ThemeRole::Text)
                })
                .max_lines(1),
        );

    let mut tab_strip = rect()
        .direction(Direction::Horizontal)
        .cross_align(Alignment::center())
        .spacing(2.0);

    for &panel in DevToolsPanelTab::ALL {
        let selected = panel == active_panel;
        let tab_core = core.clone();
        let tab_label = if is_narrow { panel.short_label() } else { panel.label() };
        let badge = match panel {
            DevToolsPanelTab::Console => {
                let errs = snapshot
                    .console_entries
                    .iter()
                    .filter(|e| e.level == ConsoleLevel::Error)
                    .count();
                (errs > 0).then(|| format!(" {errs}"))
            }
            DevToolsPanelTab::Debugger if snapshot.debug_paused => Some(" ⏸".to_string()),
            _ => None,
        };
        tab_strip = tab_strip.child(
            rect()
                .key(format!("dt-tab-{}", panel.as_str()))
                .padding(Gaps::new(
                    4.0,
                    if is_narrow { 6.0 } else { 8.0 },
                    4.0,
                    if is_narrow { 6.0 } else { 8.0 },
                ))
                .corner_radius(CornerRadius::new_all(6.0))
                .background(if selected {
                    theme.color(ThemeRole::Selection)
                } else {
                    Color::TRANSPARENT
                })
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| {
                    tab_core.invoke_or_log(Command::DevTools(DevToolsAction::SelectPanel { panel }));
                })
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .child(
                    label()
                        .text(tab_label)
                        .font_size(if is_narrow { 11.0 } else { 12.0 })
                        .font_weight(if selected {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .color(if selected {
                            theme.color(ThemeRole::Text)
                        } else {
                            theme.color(ThemeRole::TextMuted)
                        })
                        .max_lines(1),
                )
                .maybe_child(badge.map(|b| {
                    label()
                        .text(b)
                        .font_size(10.5)
                        .font_weight(FontWeight::BOLD)
                        .color(if panel == DevToolsPanelTab::Console {
                            theme.color(ThemeRole::Danger)
                        } else {
                            theme.color(ThemeRole::Warning)
                        })
                        .max_lines(1)
                })),
        );
    }

    let split_btn = GlassActionButton::new(if split_console { "Console ✓" } else { "Split" })
        .tone(if split_console {
            GlassActionTone::Primary
        } else {
            GlassActionTone::Ghost
        })
        .compact(true)
        .on_press(move |_| {
            split_core.invoke_or_log(Command::DevTools(DevToolsAction::ToggleSplitConsole));
        });

    let dock_label = match dock_side {
        DevToolsDockSide::Bottom => "Right",
        DevToolsDockSide::Right => "Left",
        DevToolsDockSide::Left => "Bottom",
    };
    let dock_btn = GlassActionButton::new(dock_label)
        .tone(GlassActionTone::Ghost)
        .compact(true)
        .on_press(move |_| {
            dock_core.invoke_or_log(Command::DevTools(DevToolsAction::SetDockSide {
                side: dock_side.toggle(),
            }));
        });

    let firefox_btn = GlassActionButton::new("Firefox")
        .tone(GlassActionTone::Secondary)
        .compact(true)
        .on_press(move |_| {
            ext_core.invoke_or_log(Command::DevTools(DevToolsAction::LaunchClient { tab_id: None }));
        });

    let close_btn = GlassActionButton::new("✕")
        .tone(GlassActionTone::Ghost)
        .compact(true)
        .on_press(move |_| {
            close_core.invoke_or_log(Command::DevTools(DevToolsAction::DockClose));
        });

    if is_narrow {
        return rect()
            .width(Size::fill())
            .padding(Gaps::new(5.0, 8.0, 5.0, 8.0))
            .spacing(4.0)
            .overflow(Overflow::Clip)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(4.0)
                    .child(picker_btn)
                    .child(
                        label()
                            .text(status_text)
                            .font_size(11.0)
                            .color(status_color)
                            .max_lines(1),
                    )
                    .child(rect().width(Size::flex(1.0)))
                    .child(dock_btn)
                    .child(firefox_btn)
                    .child(close_btn),
            )
            .child(
                ScrollView::new()
                    .direction(Direction::Horizontal)
                    .width(Size::fill())
                    .height(Size::px(26.0))
                    .child(tab_strip),
            )
            .into_element();
    }

    rect()
        .width(Size::fill())
        .height(Size::px(36.0))
        .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(5.0)
        .overflow(Overflow::Clip)
        .child(picker_btn)
        .child(
            Icon::new("developer-tools")
                .size(IconSize::Small)
                .role(ThemeRole::Accent),
        )
        .child(tab_strip)
        .child(rect().width(Size::flex(1.0)))
        .child(
            label()
                .text(status_text)
                .font_size(11.0)
                .color(status_color)
                .max_lines(1),
        )
        .child(split_btn)
        .child(dock_btn)
        .child(firefox_btn)
        .child(close_btn)
        .into_element()
}

pub(crate) fn subtab_pill(
    theme: &ResolvedTheme,
    title: impl Into<String>,
    selected: bool,
    on_press: impl FnMut(Event<PressEventData>) + 'static,
) -> Element {
    rect()
        .padding(Gaps::new(3.0, 8.0, 3.0, 8.0))
        .corner_radius(CornerRadius::new_all(6.0))
        .background(if selected {
            theme.color(ThemeRole::Selection)
        } else {
            Color::TRANSPARENT
        })
        .cursor(CursorIcon::Pointer)
        .on_press(on_press)
        .child(
            label()
                .text(title.into())
                .font_size(11.5)
                .font_weight(if selected {
                    FontWeight::SEMI_BOLD
                } else {
                    FontWeight::NORMAL
                })
                .color(if selected {
                    theme.color(ThemeRole::Text)
                } else {
                    theme.color(ThemeRole::TextMuted)
                })
                .max_lines(1),
        )
        .into_element()
}
