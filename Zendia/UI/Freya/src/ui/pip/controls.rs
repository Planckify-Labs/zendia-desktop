/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Picture-in-Picture player surface and Liquid Glass hover controls.
//!
//! Shared by the live floating PiP OS window (`PipWindowApp`) and `zendia-gallery` (`media-pip` section). Controls
//! appear on hover over the video in `GlassVariant::Clear`, dimming bright video frames so crisp white icons and text
//! stay legible (`LiquidGlassResearch.md`, section 3).

use crate::ui::core_view::use_core;
use crate::ui::kit::use_interactive_feedback;
use crate::ui::kit::{AnimatedIcon, Icon, IconSize, focus_ring_border, surface_glass, use_liquid_press};
use crate::ui::liquid_glass::{GlassVariant, use_glass_appearance};
use crate::ui::theme::{ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::elements::image::ImageHandle;
use freya::prelude::*;
use std::time::{Duration, Instant};
use zendia_browser_core::commands::Command;
use zendia_browser_core::media::format_media_time;
use zendia_browser_core::pip::{
    PIP_PLAYBACK_RATES, PipControlAction, PipResizeEdge, PipSession, PipSubtitleSize, resize_edge_for,
};

const EDGE_MARGIN: f32 = 8.0;
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(350);
const CONTROL_BTN_SIZE: f32 = 30.0;
const PLAY_BTN_SIZE: f32 = 34.0;

/// Which floating settings popover (if any) is open above the bottom control bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PipPopover {
    #[default]
    None,
    Speed,
    Subtitles,
}

/// Complete Picture-in-Picture player surface with video frame, edge-resize/drag interaction, keyboard shortcuts, and
/// Liquid Glass hover controls.
#[derive(Clone, PartialEq)]
pub struct PipPlayerSurface {
    pub session: PipSession,
    pub frame: Option<ImageHandle>,
    /// Live Compositor frame signal read only by the leaf video component so high-FPS video frames never re-render
    /// the hover controls or interrupt button press tracking.
    pub live_frame: Option<State<(Option<ImageHandle>, u64)>>,
    /// True inside the real floating OS PiP window; false when previewed inside `zendia-gallery`.
    pub live_window: bool,
    /// Forces the hover controls visible (used by gallery states).
    pub force_controls_visible: bool,
    /// Initial open popover (used by gallery states).
    pub initial_popover: PipPopover,
    /// Corner radius of the outer video frame (`12.0` normally, `0.0` in fullscreen).
    pub corner_radius: f32,
}

impl PipPlayerSurface {
    pub fn new(session: PipSession, frame: Option<ImageHandle>) -> Self {
        Self {
            session,
            frame,
            live_frame: None,
            live_window: false,
            force_controls_visible: false,
            initial_popover: PipPopover::None,
            corner_radius: 12.0,
        }
    }

    pub fn live_frame(mut self, frame: State<(Option<ImageHandle>, u64)>) -> Self {
        self.live_frame = Some(frame);
        self
    }

    pub fn live_window(mut self, live: bool) -> Self {
        self.live_window = live;
        self
    }

    pub fn force_controls_visible(mut self, force: bool) -> Self {
        self.force_controls_visible = force;
        self
    }

    pub fn initial_popover(mut self, popover: PipPopover) -> Self {
        self.initial_popover = popover;
        self
    }

    pub fn corner_radius(mut self, radius: f32) -> Self {
        self.corner_radius = radius;
        self
    }
}

fn cursor_for_edge(edge: Option<PipResizeEdge>) -> CursorIcon {
    match edge {
        Some(PipResizeEdge::NorthWest | PipResizeEdge::SouthEast) => CursorIcon::NwseResize,
        Some(PipResizeEdge::NorthEast | PipResizeEdge::SouthWest) => CursorIcon::NeswResize,
        Some(PipResizeEdge::East | PipResizeEdge::West) => CursorIcon::EwResize,
        Some(PipResizeEdge::North | PipResizeEdge::South) => CursorIcon::NsResize,
        None => CursorIcon::Default,
    }
}

fn winit_resize_direction(edge: PipResizeEdge) -> freya::winit::window::ResizeDirection {
    use freya::winit::window::ResizeDirection;
    match edge {
        PipResizeEdge::North => ResizeDirection::North,
        PipResizeEdge::South => ResizeDirection::South,
        PipResizeEdge::East => ResizeDirection::East,
        PipResizeEdge::West => ResizeDirection::West,
        PipResizeEdge::NorthEast => ResizeDirection::NorthEast,
        PipResizeEdge::NorthWest => ResizeDirection::NorthWest,
        PipResizeEdge::SouthEast => ResizeDirection::SouthEast,
        PipResizeEdge::SouthWest => ResizeDirection::SouthWest,
    }
}

fn toggle_pip_os_fullscreen(core: &crate::ui::core_view::CoreView, live_window: bool) {
    core.invoke_or_log(Command::PipControl {
        action: PipControlAction::ToggleFullscreen,
    });
    if live_window {
        Platform::get().with_window(Platform::window_id(), |window| {
            let next = if window.fullscreen().is_some() {
                None
            } else {
                Some(freya::winit::window::Fullscreen::Borderless(None))
            };
            window.set_fullscreen(next);
        });
    }
}

impl Component for PipPlayerSurface {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let mut hovered = use_state(|| self.force_controls_visible);
        let mut popover = use_state(|| self.initial_popover);
        let mut surface_size = use_state(|| (480.0_f32, 270.0_f32));
        let mut hover_edge = use_state(|| None::<PipResizeEdge>);
        let mut last_click = use_state(|| None::<Instant>);

        // Sync gallery/prop overrides when switching gallery states in the same tree.
        let initial_popover = self.initial_popover;
        let mut last_initial_popover = use_state(|| initial_popover);
        if *last_initial_popover.peek() != initial_popover {
            last_initial_popover.set(initial_popover);
            popover.set(initial_popover);
        }

        let controls_shown = self.force_controls_visible || *hovered.read() || *popover.read() != PipPopover::None;
        let controls_anim = use_animation_with_dependencies(&controls_shown, move |conf, shown| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *shown { (0.0, 1.0) } else { (1.0, 0.0) };
            let duration = if reduce_motion {
                Duration::from_millis(1)
            } else {
                motion::FLOAT_IN
            };
            AnimNum::new(from, to)
                .duration(duration)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });

        let controls_t = controls_anim.get().value().clamp(0.0, 1.0);
        let session = &self.session;
        let (width, height) = *surface_size.read();
        let live_window = self.live_window;
        let is_fullscreen = session.is_fullscreen;
        let radius = if is_fullscreen { 0.0 } else { self.corner_radius };

        let key_core = core.clone();
        let on_key_down = move |e: Event<KeyboardEventData>| {
            if e.modifiers.contains(Modifiers::CONTROL)
                && e.modifiers.contains(Modifiers::SHIFT)
                && matches!(e.code, Code::BracketRight)
            {
                e.stop_propagation();
                e.prevent_default();
                key_core.invoke_or_log(Command::PipBackToTab);
                return;
            }
            match e.code {
                Code::Space | Code::KeyK => {
                    e.stop_propagation();
                    e.prevent_default();
                    key_core.invoke_or_log(Command::PipControl {
                        action: PipControlAction::TogglePlay,
                    });
                }
                Code::ArrowLeft | Code::KeyJ => {
                    e.stop_propagation();
                    e.prevent_default();
                    let action = if e.code == Code::KeyJ || e.modifiers.contains(Modifiers::CONTROL) {
                        let cur = key_core.model().peek().pip.as_ref().map_or(0.0, |p| p.position_secs);
                        PipControlAction::Seek((cur - 10.0).max(0.0))
                    } else {
                        PipControlAction::SeekBack
                    };
                    key_core.invoke_or_log(Command::PipControl { action });
                }
                Code::ArrowRight | Code::KeyL => {
                    e.stop_propagation();
                    e.prevent_default();
                    let action = if e.code == Code::KeyL || e.modifiers.contains(Modifiers::CONTROL) {
                        let cur = key_core.model().peek().pip.as_ref().map_or(0.0, |p| p.position_secs);
                        PipControlAction::Seek(cur + 10.0)
                    } else {
                        PipControlAction::SeekForward
                    };
                    key_core.invoke_or_log(Command::PipControl { action });
                }
                Code::ArrowUp => {
                    e.stop_propagation();
                    e.prevent_default();
                    let current = key_core.model().peek().pip.as_ref().map_or(1.0, |p| p.volume);
                    key_core.invoke_or_log(Command::PipControl {
                        action: PipControlAction::SetVolume((current + 0.1).clamp(0.0, 1.0)),
                    });
                }
                Code::ArrowDown => {
                    e.stop_propagation();
                    e.prevent_default();
                    let current = key_core.model().peek().pip.as_ref().map_or(1.0, |p| p.volume);
                    key_core.invoke_or_log(Command::PipControl {
                        action: PipControlAction::SetVolume((current - 0.1).clamp(0.0, 1.0)),
                    });
                }
                Code::KeyM => {
                    e.stop_propagation();
                    e.prevent_default();
                    key_core.invoke_or_log(Command::PipControl {
                        action: PipControlAction::ToggleMute,
                    });
                }
                Code::KeyF => {
                    e.stop_propagation();
                    e.prevent_default();
                    toggle_pip_os_fullscreen(&key_core, live_window);
                }
                Code::Escape => {
                    e.stop_propagation();
                    e.prevent_default();
                    if *popover.peek() != PipPopover::None {
                        popover.set(PipPopover::None);
                    } else if is_fullscreen {
                        toggle_pip_os_fullscreen(&key_core, live_window);
                    } else {
                        key_core.invoke_or_log(Command::PipClose { keep_playing: false });
                    }
                }
                _ => {}
            }
        };

        let backdrop_core = core.clone();
        let on_backdrop_down = move |e: Event<MouseEventData>| {
            if e.button != Some(MouseButton::Left) {
                return;
            }
            if *popover.peek() != PipPopover::None {
                popover.set(PipPopover::None);
                return;
            }
            let size = *surface_size.peek();
            let edge = if live_window && !is_fullscreen {
                resize_edge_for(
                    e.element_location.x as f32,
                    e.element_location.y as f32,
                    size.0,
                    size.1,
                    EDGE_MARGIN,
                )
            } else {
                None
            };
            if let Some(edge) = edge {
                let dir = winit_resize_direction(edge);
                Platform::get().with_window(Platform::window_id(), move |window| {
                    let _ = window.drag_resize_window(dir);
                });
                return;
            }
            let now = Instant::now();
            let is_double = last_click
                .peek()
                .is_some_and(|prev| now.duration_since(prev) <= DOUBLE_CLICK_WINDOW);
            if is_double {
                last_click.set(None);
                toggle_pip_os_fullscreen(&backdrop_core, live_window);
                return;
            }
            last_click.set(Some(now));
            if live_window && !is_fullscreen {
                Platform::get().with_window(Platform::window_id(), |window| {
                    freya_winit::backdrop::start_windows_drag_window(window);
                });
            }
        };

        let video_layer = if let Some(live_frame) = self.live_frame {
            PipLiveVideoLayer { frame: live_frame }.into_element()
        } else if let Some(frame) = self.frame.clone() {
            rect()
                .width(Size::fill())
                .height(Size::fill())
                .background(Color::BLACK)
                .child(image(frame).width(Size::fill()).height(Size::fill()))
                .into_element()
        } else if live_window {
            // Solid black until the first Compositor video frame arrives; never flash the gallery sample gradient.
            rect()
                .width(Size::fill())
                .height(Size::fill())
                .background(Color::BLACK)
                .into_element()
        } else {
            // Gallery preview backdrop: cinematic gradient with high- and low-key areas so Clear glass legibility is
            // clearly exercised in both light and dark themes.
            PipPreviewBackdrop {
                title: session.title.clone(),
                is_live: session.is_live,
                subtitles_enabled: session.subtitles_enabled,
                subtitle_size: session.subtitle_font_size,
            }
            .into_element()
        };

        let show_overlay = controls_t > 0.01;
        let show_title_chip = width >= 350.0 && !session.title.is_empty();
        // The volume slider takes the room the control row leaves (its buttons and margins take 316 px), up to 112 px,
        // and shows only with enough travel for the slider's thumb.
        // In a narrow window the ±5 s buttons give way first: the seek bar and the window's arrow keys still seek.
        let room = width - 316.0;
        let drop_seek_buttons = room < 72.0 && !session.is_live;
        let volume_slider_w = (if drop_seek_buttons { room + 64.0 } else { room }).min(112.0);
        let show_volume_slider = volume_slider_w >= 72.0;
        let show_scrubber = !session.is_live && session.duration_secs.is_some_and(|d| d > 0.0);

        let overlay_w = (width - 20.0).max(0.0);
        let top_bar = show_overlay.then(|| {
            let close_core = core.clone();
            let back_core = core.clone();
            rect()
                .position(Position::new_absolute().top(10.0).left(10.0))
                .width(Size::px(overlay_w))
                .direction(Direction::Horizontal)
                .main_align(Alignment::SpaceBetween)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .child(
                    surface_glass(999.0)
                        .variant(GlassVariant::Clear)
                        .presence(controls_t)
                        .child(
                            rect()
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::center())
                                .padding(Gaps::new(3.0, 4.0, 3.0, 4.0))
                                .spacing(2.0)
                                .child(PipIconButton {
                                    icon: "close",
                                    label: "Close",
                                    size: CONTROL_BTN_SIZE,
                                    active: false,
                                    animated: false,
                                    on_click: Callback::new(move |_| {
                                        close_core.invoke_or_log(Command::PipClose { keep_playing: false });
                                    }),
                                })
                                .child(PipIconButton {
                                    icon: "minimize",
                                    label: "Minimize",
                                    size: CONTROL_BTN_SIZE,
                                    active: false,
                                    animated: false,
                                    on_click: Callback::new(move |_| {
                                        if live_window {
                                            Platform::get().with_window(Platform::window_id(), |window| {
                                                window.set_minimized(true);
                                            });
                                        }
                                    }),
                                }),
                        ),
                )
                .maybe_child(show_title_chip.then(|| {
                    surface_glass(999.0)
                        .variant(GlassVariant::Clear)
                        .presence(controls_t)
                        .child(
                            rect()
                                .max_width(Size::px((width - 210.0).max(96.0)))
                                .padding(Gaps::new(6.0, 12.0, 6.0, 12.0))
                                .overflow(Overflow::Clip)
                                .child(
                                    label()
                                        .text(session.title.clone())
                                        .font_size(12.0)
                                        .font_weight(FontWeight::MEDIUM)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis)
                                        .color(Color::WHITE),
                                ),
                        )
                }))
                .child(
                    surface_glass(999.0)
                        .variant(GlassVariant::Clear)
                        .presence(controls_t)
                        .child(
                            rect()
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::center())
                                .padding(Gaps::new(3.0, 4.0, 3.0, 4.0))
                                .child(PipIconButton {
                                    icon: "back-to-tab",
                                    label: "Back to tab",
                                    size: CONTROL_BTN_SIZE,
                                    active: false,
                                    animated: false,
                                    on_click: Callback::new(move |_| {
                                        back_core.invoke_or_log(Command::PipBackToTab);
                                    }),
                                }),
                        ),
                )
        });

        // The live video's captions: above the control bar while it shows, near the bottom edge otherwise, and larger
        // in a larger window (fullscreen), as players scale them.
        let caption = (live_window && session.subtitles_enabled && !session.subtitle_text.is_empty()).then(|| {
            let bar = if show_scrubber { 88.0 } else { 62.0 };
            let scale = (height / 196.0).clamp(1.0, 2.4);
            pip_caption(
                &session.subtitle_text,
                caption_font(session.subtitle_font_size, scale),
                14.0 + (bar - 14.0) * controls_t,
            )
        });

        let active_popover = *popover.read();
        let popover_layer = (show_overlay && active_popover != PipPopover::None).then(|| {
            let bottom_offset = if show_scrubber { 88.0 } else { 62.0 };
            // The room between the window's top edge and the control bar: a menu taller than that scrolls.
            let max_height = (height - bottom_offset - 8.0).max(56.0);
            rect()
                .position(Position::new_absolute().bottom(bottom_offset).right(10.0))
                // Over the title chip and the window buttons, which it may reach in a small window (they sit deeper in
                // the tree, and a deeper element paints higher).
                .layer(Layer::Overlay)
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .child(match active_popover {
                    PipPopover::Speed => PipSpeedPopover {
                        current_rate: session.playback_rate,
                        presence: controls_t,
                        max_height,
                        on_close: Callback::new(move |_| popover.set(PipPopover::None)),
                    }
                    .into_element(),
                    PipPopover::Subtitles => PipSubtitlesPopover {
                        enabled: session.subtitles_enabled,
                        size: session.subtitle_font_size,
                        presence: controls_t,
                        max_height,
                        on_close: Callback::new(move |_| popover.set(PipPopover::None)),
                    }
                    .into_element(),
                    PipPopover::None => rect().into_element(),
                })
        });

        let bottom_bar = show_overlay.then(|| {
            let play_core = core.clone();
            let back_seek_core = core.clone();
            let fwd_seek_core = core.clone();
            let mute_core = core.clone();
            let fs_core = core.clone();
            let rate_label = format_rate(session.playback_rate);
            let show_rate_badge = (session.playback_rate - 1.0).abs() > 0.01;

            rect()
                .position(Position::new_absolute().bottom(10.0).left(10.0))
                .width(Size::px(overlay_w))
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .child(
                    surface_glass(14.0)
                        .variant(GlassVariant::Clear)
                        .presence(controls_t)
                        .width(Size::fill())
                        .child(
                            rect()
                                .width(Size::fill())
                                .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
                                .spacing(4.0)
                                .maybe_child(show_scrubber.then(|| PipScrubber {
                                    position_secs: session.position_secs,
                                    duration_secs: session.duration_secs.unwrap_or(0.0),
                                }))
                                .child(
                                    rect()
                                        .width(Size::fill())
                                        .direction(Direction::Horizontal)
                                        .main_align(Alignment::SpaceBetween)
                                        .cross_align(Alignment::center())
                                        .spacing(4.0)
                                        .child(
                                            rect()
                                                .direction(Direction::Horizontal)
                                                .cross_align(Alignment::center())
                                                .spacing(2.0)
                                                .maybe_child((!session.is_live && !drop_seek_buttons).then(|| {
                                                    PipIconButton {
                                                        icon: "seek-back",
                                                        label: "Seek back 5 seconds",
                                                        size: CONTROL_BTN_SIZE,
                                                        active: false,
                                                        animated: false,
                                                        on_click: Callback::new(move |_| {
                                                            back_seek_core.invoke_or_log(Command::PipControl {
                                                                action: PipControlAction::SeekBack,
                                                            });
                                                        }),
                                                    }
                                                }))
                                                .child(PipIconButton {
                                                    icon: if session.is_playing { "pause" } else { "play" },
                                                    label: if session.is_playing { "Pause" } else { "Play" },
                                                    size: PLAY_BTN_SIZE,
                                                    active: false,
                                                    animated: true,
                                                    on_click: Callback::new(move |_| {
                                                        play_core.invoke_or_log(Command::PipControl {
                                                            action: PipControlAction::TogglePlay,
                                                        });
                                                    }),
                                                })
                                                .maybe_child((!session.is_live && !drop_seek_buttons).then(|| {
                                                    PipIconButton {
                                                        icon: "seek-forward",
                                                        label: "Seek forward 5 seconds",
                                                        size: CONTROL_BTN_SIZE,
                                                        active: false,
                                                        animated: false,
                                                        on_click: Callback::new(move |_| {
                                                            fwd_seek_core.invoke_or_log(Command::PipControl {
                                                                action: PipControlAction::SeekForward,
                                                            });
                                                        }),
                                                    }
                                                }))
                                                .child(PipIconButton {
                                                    icon: if session.is_muted || session.volume <= 0.001 {
                                                        "sound-off"
                                                    } else {
                                                        "sound"
                                                    },
                                                    label: if session.is_muted { "Unmute" } else { "Mute" },
                                                    size: CONTROL_BTN_SIZE,
                                                    active: session.is_muted,
                                                    animated: true,
                                                    on_click: Callback::new(move |_| {
                                                        mute_core.invoke_or_log(Command::PipControl {
                                                            action: PipControlAction::ToggleMute,
                                                        });
                                                    }),
                                                })
                                                .maybe_child(show_volume_slider.then_some(PipVolumeSlider {
                                                    width: volume_slider_w,
                                                    volume: if session.is_muted { 0.0 } else { session.volume },
                                                }))
                                                .maybe_child(session.is_live.then(|| {
                                                    rect()
                                                        .direction(Direction::Horizontal)
                                                        .cross_align(Alignment::center())
                                                        .spacing(5.0)
                                                        .padding(Gaps::new(0.0, 4.0, 0.0, 6.0))
                                                        .child(
                                                            rect()
                                                                .width(Size::px(7.0))
                                                                .height(Size::px(7.0))
                                                                .corner_radius(CornerRadius::new_all(999.0))
                                                                .background(Color::from_rgb(239, 68, 68)),
                                                        )
                                                        .child(
                                                            label()
                                                                .text("LIVE")
                                                                .font_size(10.5)
                                                                .font_weight(FontWeight::BOLD)
                                                                .color(Color::WHITE),
                                                        )
                                                })),
                                        )
                                        .child(
                                            rect()
                                                .direction(Direction::Horizontal)
                                                .cross_align(Alignment::center())
                                                .spacing(2.0)
                                                .child(PipSpeedTrigger {
                                                    rate_label,
                                                    show_badge: show_rate_badge,
                                                    active: active_popover == PipPopover::Speed,
                                                    on_click: Callback::new(move |_| {
                                                        let next = if *popover.peek() == PipPopover::Speed {
                                                            PipPopover::None
                                                        } else {
                                                            PipPopover::Speed
                                                        };
                                                        popover.set(next);
                                                    }),
                                                })
                                                .maybe_child(session.has_subtitles.then(|| PipIconButton {
                                                    icon: if session.subtitles_enabled {
                                                        "captions"
                                                    } else {
                                                        "captions-off"
                                                    },
                                                    label: "Subtitles",
                                                    size: CONTROL_BTN_SIZE,
                                                    active: active_popover == PipPopover::Subtitles
                                                        || session.subtitles_enabled,
                                                    animated: false,
                                                    on_click: Callback::new(move |_| {
                                                        let next = if *popover.peek() == PipPopover::Subtitles {
                                                            PipPopover::None
                                                        } else {
                                                            PipPopover::Subtitles
                                                        };
                                                        popover.set(next);
                                                    }),
                                                }))
                                                .child(PipIconButton {
                                                    icon: if is_fullscreen { "fullscreen-exit" } else { "fullscreen" },
                                                    label: if is_fullscreen { "Exit fullscreen" } else { "Fullscreen" },
                                                    size: CONTROL_BTN_SIZE,
                                                    active: is_fullscreen,
                                                    animated: false,
                                                    on_click: Callback::new(move |_| {
                                                        toggle_pip_os_fullscreen(&fs_core, live_window);
                                                    }),
                                                }),
                                        ),
                                ),
                        ),
                )
        });

        let cursor = if live_window && !is_fullscreen {
            cursor_for_edge(*hover_edge.read())
        } else {
            CursorIcon::Default
        };

        let root = rect()
            .width(Size::fill())
            .height(Size::fill())
            .corner_radius(CornerRadius::new_all(radius))
            .overflow(Overflow::Clip)
            .background(Color::BLACK)
            .border(if is_fullscreen {
                Border::new()
            } else {
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(Color::from_argb(56, 255, 255, 255))
            })
            .cursor(cursor)
            .a11y_role(AccessibilityRole::Group)
            .a11y_alt("Picture-in-Picture player")
            .a11y_focusable(true)
            .on_sized(move |e: Event<SizedEventData>| {
                let next = (e.area.width(), e.area.height());
                if (*surface_size.peek() != next) && next.0 > 0.0 && next.1 > 0.0 {
                    surface_size.set(next);
                }
            })
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_leave(move |_| {
                hovered.set_if_modified(false);
                hover_edge.set_if_modified(None);
            })
            .on_mouse_move(move |e: Event<MouseEventData>| {
                if live_window && !is_fullscreen {
                    let size = *surface_size.peek();
                    let next = resize_edge_for(
                        e.element_location.x as f32,
                        e.element_location.y as f32,
                        size.0,
                        size.1,
                        EDGE_MARGIN,
                    );
                    hover_edge.set_if_modified(next);
                }
            })
            .on_mouse_down(on_backdrop_down)
            .child(video_layer)
            .maybe_child(caption)
            .maybe_child(top_bar)
            .maybe_child(popover_layer)
            .maybe_child(bottom_bar);

        if live_window {
            root.on_global_key_down(on_key_down)
        } else {
            root.on_key_down(on_key_down)
        }
    }
}

/// Leaf video-frame renderer isolated from [`PipPlayerSurface`] so 30–60 fps Compositor frames never re-render the
/// hover controls, animations, or button press states.
#[derive(Clone, PartialEq)]
struct PipLiveVideoLayer {
    frame: State<(Option<ImageHandle>, u64)>,
}

impl Component for PipLiveVideoLayer {
    fn render(&self) -> impl IntoElement {
        let (frame, _seq) = self.frame.read().clone();
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .background(Color::BLACK)
            .maybe_child(frame.map(|img| image(img).width(Size::fill()).height(Size::fill())))
    }
}

fn format_rate(rate: f32) -> String {
    if (rate - rate.round()).abs() < 0.01 {
        format!("{}×", rate.round() as i32)
    } else if (rate * 10.0 - (rate * 10.0).round()).abs() < 0.01 {
        format!("{rate:.1}×")
    } else {
        format!("{rate:.2}×")
    }
}

#[derive(Clone, PartialEq)]
struct PipIconButton {
    icon: &'static str,
    label: &'static str,
    size: f32,
    active: bool,
    animated: bool,
    on_click: Callback<(), ()>,
}

impl Component for PipIconButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let hovered_fb = use_interactive_feedback(true);
        let press = use_liquid_press(true);
        let a11y_id = use_hook(AccessibilityId::new_unique);
        let focus = use_focus(a11y_id);

        let bg = if self.active {
            Color::from_argb(66, 255, 255, 255)
        } else if hovered_fb.is_hovered() {
            Color::from_argb(44, 255, 255, 255)
        } else {
            Color::TRANSPARENT
        };
        let on_click = self.on_click.clone();
        let on_key_click = self.on_click.clone();

        let icon_el: Element = if self.animated {
            AnimatedIcon::new(self.icon)
                .size(IconSize::Regular)
                .color(Color::WHITE)
                .into_element()
        } else {
            Icon::new(self.icon)
                .size(IconSize::Regular)
                .color(Color::WHITE)
                .into_element()
        };

        let base = rect()
            .width(Size::px(self.size))
            .height(Size::px(self.size))
            .corner_radius(CornerRadius::new_all(999.0))
            .background(bg)
            .border(focus_ring_border(focus() != Focus::Not, &theme, Border::new()))
            .center()
            .cursor(CursorIcon::Pointer)
            .a11y_id(a11y_id)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(self.label)
            .a11y_focusable(true)
            .on_pointer_over(hovered_fb.on_pointer_over())
            .on_pointer_out(hovered_fb.on_pointer_out())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_click.call(());
            })
            .on_key_down(move |e: Event<KeyboardEventData>| {
                if matches!(e.key, Key::Named(NamedKey::Enter)) || e.key == Key::Character(" ".into()) {
                    e.stop_propagation();
                    e.prevent_default();
                    on_key_click.call(());
                }
            })
            .child(icon_el);

        press.attach(base, Some(hovered_fb))
    }
}

#[derive(Clone, PartialEq)]
struct PipSpeedTrigger {
    rate_label: String,
    show_badge: bool,
    active: bool,
    on_click: Callback<(), ()>,
}

impl Component for PipSpeedTrigger {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let hovered_fb = use_interactive_feedback(true);
        let press = use_liquid_press(true);
        let a11y_id = use_hook(AccessibilityId::new_unique);
        let focus = use_focus(a11y_id);

        let bg = if self.active {
            Color::from_argb(66, 255, 255, 255)
        } else if hovered_fb.is_hovered() {
            Color::from_argb(44, 255, 255, 255)
        } else {
            Color::TRANSPARENT
        };
        let on_click = self.on_click.clone();
        let on_key = self.on_click.clone();

        let base = rect()
            .height(Size::px(CONTROL_BTN_SIZE))
            .min_width(Size::px(CONTROL_BTN_SIZE))
            .padding(Gaps::new(
                0.0,
                if self.show_badge { 8.0 } else { 0.0 },
                0.0,
                if self.show_badge { 8.0 } else { 0.0 },
            ))
            .corner_radius(CornerRadius::new_all(999.0))
            .background(bg)
            .border(focus_ring_border(focus() != Focus::Not, &theme, Border::new()))
            .direction(Direction::Horizontal)
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .spacing(4.0)
            .cursor(CursorIcon::Pointer)
            .a11y_id(a11y_id)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("Playback speed")
            .a11y_focusable(true)
            .on_pointer_over(hovered_fb.on_pointer_over())
            .on_pointer_out(hovered_fb.on_pointer_out())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_click.call(());
            })
            .on_key_down(move |e: Event<KeyboardEventData>| {
                if matches!(e.key, Key::Named(NamedKey::Enter)) || e.key == Key::Character(" ".into()) {
                    e.stop_propagation();
                    e.prevent_default();
                    on_key.call(());
                }
            })
            .child(Icon::new("playback-speed").size(IconSize::Regular).color(Color::WHITE))
            .maybe_child(self.show_badge.then(|| {
                label()
                    .text(self.rate_label.clone())
                    .font_size(11.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(Color::WHITE)
            }));

        press.attach(base, Some(hovered_fb))
    }
}

/// How big the Picture-in-Picture window's sliders are drawn: Zendia's liquid glass slider at its own size, the same as
/// everywhere else (the gallery's Liquid Glass → Slider), not a shrunken copy.
const PIP_SLIDER_SCALE: f32 = 1.0;

/// The seek bar: the elapsed time, a liquid glass slider over the video's length, and the length.
#[derive(Clone, PartialEq)]
struct PipScrubber {
    position_secs: f32,
    duration_secs: f32,
}

impl Component for PipScrubber {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        // While dragged, the time shown is where the thumb is, not where the video was when last reported.
        let mut dragged_to = use_state(|| None::<(f32, Instant)>);
        let duration = self.duration_secs.max(0.01);
        let shown_pos = match *dragged_to.read() {
            Some((secs, at)) if at.elapsed() < Duration::from_millis(800) => secs,
            _ => self.position_secs,
        };

        rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .child(
                label()
                    .text(format_media_time(shown_pos))
                    .font_size(11.0)
                    .font_weight(FontWeight::MEDIUM)
                    .color(Color::from_argb(230, 255, 255, 255)),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .a11y_alt("Seek")
                    // A press here seeks; it never starts a window drag.
                    .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                    .child(
                        crate::ui::liquid_glass::GlassSlider::new(self.position_secs.clamp(0.0, duration))
                            .range(0.0, duration)
                            .step(0.0)
                            .scale(PIP_SLIDER_SCALE)
                            .on_change(move |secs: f32| {
                                dragged_to.set(Some((secs, Instant::now())));
                                core.invoke_or_log(Command::PipControl {
                                    action: PipControlAction::Seek(secs),
                                });
                            }),
                    ),
            )
            .child(
                label()
                    .text(format_media_time(duration))
                    .font_size(11.0)
                    .font_weight(FontWeight::MEDIUM)
                    .color(Color::from_argb(200, 255, 255, 255)),
            )
    }
}

/// The volume: a small liquid glass slider beside the mute button.
#[derive(Clone, PartialEq)]
struct PipVolumeSlider {
    width: f32,
    volume: f32,
}

impl Component for PipVolumeSlider {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        rect()
            .width(Size::px(self.width))
            .a11y_alt("Volume")
            .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
            .child(
                crate::ui::liquid_glass::GlassSlider::new(self.volume.clamp(0.0, 1.0))
                    .range(0.0, 1.0)
                    .step(0.01)
                    .scale(PIP_SLIDER_SCALE)
                    .on_change(move |volume: f32| {
                        core.invoke_or_log(Command::PipControl {
                            action: PipControlAction::SetVolume(volume),
                        });
                    }),
            )
    }
}

/// A row of a popover menu with the spacing after it, px.
const POPOVER_ROW: f32 = 28.0;
/// The heading of a popover menu, px.
const POPOVER_HEADING: f32 = 22.0;

/// A popover menu of the Picture-in-Picture window: Clear glass, `width` px wide, with a heading over `body`, which is
/// `body_height` px tall. It never grows taller than `max_height`, the room above the control bar: in a window too
/// small for all of it, the heading is left out and the rows scroll.
fn popover_glass(
    presence: f32,
    width: f32,
    max_height: f32,
    heading: &str,
    body_height: f32,
    body: Rect,
) -> impl IntoElement {
    let show_heading = 12.0 + POPOVER_HEADING + body_height <= max_height;
    let room = max_height - 12.0 - if show_heading { POPOVER_HEADING } else { 0.0 };
    surface_glass(12.0)
        .variant(GlassVariant::Clear)
        .presence(presence)
        .child(
            rect()
                .width(Size::px(width))
                .padding(Gaps::new_all(6.0))
                .maybe_child(show_heading.then(|| {
                    label()
                        .text(heading.to_string())
                        .font_size(11.0)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(Color::from_argb(185, 255, 255, 255))
                        .padding(Gaps::new(2.0, 8.0, 4.0, 8.0))
                }))
                .child(
                    ScrollView::new()
                        .width(Size::fill())
                        .height(Size::px(body_height.min(room.max(POPOVER_ROW))))
                        .child(body),
                ),
        )
}

/// The caption's font size, px, for the chosen size in a window `scale` times the smallest.
fn caption_font(size: PipSubtitleSize, scale: f32) -> f32 {
    let base = match size {
        PipSubtitleSize::Small => 12.0,
        PipSubtitleSize::Medium => 14.0,
        PipSubtitleSize::Large => 17.0,
    };
    base * scale
}

/// The video's captions over the Picture-in-Picture frames, centred, `bottom` px above the window's bottom edge: white
/// text on a dark rounded backing, as players draw them, one cue a line.
fn pip_caption(text: &str, font_size: f32, bottom: f32) -> Rect {
    rect()
        // An absolute child doesn't stretch between `left` and `right`: it spans the window and centres its backing.
        .position(Position::new_absolute().bottom(bottom).left(0.0))
        .width(Size::percent(100.0))
        .padding(Gaps::new(0.0, 24.0, 0.0, 24.0))
        .main_align(Alignment::center())
        .cross_align(Alignment::center())
        .interactive(false)
        .child(
            rect()
                .padding(Gaps::new(4.0, 10.0, 4.0, 10.0))
                .corner_radius(CornerRadius::new_all(6.0))
                .background(Color::from_argb(176, 10, 12, 18))
                .child(
                    label()
                        .text(text.to_string())
                        .font_size(font_size)
                        .text_align(TextAlign::Center)
                        .color(Color::WHITE),
                ),
        )
}

#[derive(Clone, PartialEq)]
struct PipSpeedPopover {
    current_rate: f32,
    presence: f32,
    max_height: f32,
    on_close: Callback<(), ()>,
}

impl Component for PipSpeedPopover {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let accent = theme.color(ThemeRole::Accent);

        let rows: Vec<Element> = PIP_PLAYBACK_RATES
            .iter()
            .map(|&rate| {
                let selected = (self.current_rate - rate).abs() < 0.01;
                let row_core = core.clone();
                let close = self.on_close.clone();
                let label_text = if (rate - 1.0).abs() < 0.01 {
                    "Normal (1×)".to_string()
                } else {
                    format_rate(rate)
                };
                PipPopoverRow {
                    label: label_text,
                    selected,
                    accent,
                    on_click: Callback::new(move |_| {
                        row_core.invoke_or_log(Command::PipControl {
                            action: PipControlAction::SetPlaybackRate(rate),
                        });
                        close.call(());
                    }),
                }
                .into_element()
            })
            .collect();

        popover_glass(
            self.presence,
            142.0,
            self.max_height,
            "Playback speed",
            rows.len() as f32 * POPOVER_ROW,
            rect().width(Size::fill()).spacing(2.0).children(rows),
        )
    }
}

#[derive(Clone, PartialEq)]
struct PipSubtitlesPopover {
    enabled: bool,
    size: PipSubtitleSize,
    presence: f32,
    max_height: f32,
    on_close: Callback<(), ()>,
}

impl Component for PipSubtitlesPopover {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let accent = theme.color(ThemeRole::Accent);
        let toggle_core = core.clone();

        let size_rows: Vec<Element> = [
            (PipSubtitleSize::Small, "Small"),
            (PipSubtitleSize::Medium, "Medium"),
            (PipSubtitleSize::Large, "Large"),
        ]
        .into_iter()
        .map(|(sz, text)| {
            let row_core = core.clone();
            let close = self.on_close.clone();
            PipPopoverRow {
                label: text.to_string(),
                selected: self.size == sz,
                accent,
                on_click: Callback::new(move |_| {
                    row_core.invoke_or_log(Command::PipControl {
                        action: PipControlAction::SetSubtitleSize(sz),
                    });
                    close.call(());
                }),
            }
            .into_element()
        })
        .collect();

        let body = rect()
            .width(Size::fill())
            .spacing(2.0)
            .child(PipPopoverRow {
                label: if self.enabled {
                    "Subtitles: On".to_string()
                } else {
                    "Subtitles: Off".to_string()
                },
                selected: self.enabled,
                accent,
                on_click: Callback::new(move |_| {
                    toggle_core.invoke_or_log(Command::PipControl {
                        action: PipControlAction::ToggleSubtitles,
                    });
                }),
            })
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(1.0))
                    .margin(Gaps::new(3.0, 6.0, 3.0, 6.0))
                    .background(Color::from_argb(46, 255, 255, 255)),
            )
            .child(
                label()
                    .text("Font size")
                    .font_size(10.5)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(Color::from_argb(165, 255, 255, 255))
                    .padding(Gaps::new(2.0, 8.0, 2.0, 8.0)),
            )
            .children(size_rows);
        // The on/off row, the divider, the "Font size" label and the three sizes.
        let body_height = POPOVER_ROW + 9.0 + 21.0 + 3.0 * POPOVER_ROW;
        popover_glass(self.presence, 156.0, self.max_height, "Subtitles", body_height, body)
    }
}

#[derive(Clone, PartialEq)]
struct PipPopoverRow {
    label: String,
    selected: bool,
    accent: Color,
    on_click: Callback<(), ()>,
}

impl Component for PipPopoverRow {
    fn render(&self) -> impl IntoElement {
        let hovered_fb = use_interactive_feedback(true);
        let press = use_liquid_press(true);
        let on_click = self.on_click.clone();
        let bg = if self.selected {
            self.accent.with_a(96)
        } else if hovered_fb.is_hovered() {
            Color::from_argb(42, 255, 255, 255)
        } else {
            Color::TRANSPARENT
        };

        let row = rect()
            .width(Size::fill())
            .padding(Gaps::new(5.0, 8.0, 5.0, 8.0))
            .corner_radius(CornerRadius::new_all(7.0))
            .background(bg)
            .direction(Direction::Horizontal)
            .main_align(Alignment::SpaceBetween)
            .cross_align(Alignment::center())
            .cursor(CursorIcon::Pointer)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(self.label.clone())
            .on_pointer_over(hovered_fb.on_pointer_over())
            .on_pointer_out(hovered_fb.on_pointer_out())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_click.call(());
            })
            .child(
                label()
                    .text(self.label.clone())
                    .font_size(12.0)
                    .font_weight(if self.selected {
                        FontWeight::SEMI_BOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .color(Color::WHITE),
            )
            .maybe_child(
                self.selected
                    .then(|| Icon::new("check").size(IconSize::Small).color(Color::WHITE)),
            );

        press.attach(row, Some(hovered_fb))
    }
}

#[derive(Clone, PartialEq)]
struct PipPreviewBackdrop {
    title: String,
    is_live: bool,
    subtitles_enabled: bool,
    subtitle_size: PipSubtitleSize,
}

impl Component for PipPreviewBackdrop {
    fn render(&self) -> impl IntoElement {
        let subtitle_font = caption_font(self.subtitle_size, 1.0);
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .background(
                LinearGradient::new()
                    .angle(145.0)
                    .stop((Color::from_rgb(18, 28, 48), 0.0))
                    .stop((Color::from_rgb(56, 40, 84), 48.0))
                    .stop((Color::from_rgb(190, 112, 74), 100.0)),
            )
            .child(
                rect()
                    .position(Position::new_absolute().top(32.0).left(42.0))
                    .width(Size::px(140.0))
                    .height(Size::px(140.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(Color::from_argb(48, 255, 224, 160)),
            )
            .child(
                rect()
                    .position(Position::new_absolute().bottom(24.0).right(36.0))
                    .width(Size::px(170.0))
                    .height(Size::px(90.0))
                    .corner_radius(CornerRadius::new_all(28.0))
                    .background(Color::from_argb(46, 92, 198, 255)),
            )
            .maybe_child(
                self.subtitles_enabled
                    .then(|| pip_caption("The ridge glows gold just after sunrise.", subtitle_font, 78.0)),
            )
            .maybe_child((self.is_live && !self.subtitles_enabled).then(|| {
                rect()
                    .position(Position::new_absolute().top(52.0).left(20.0))
                    .padding(Gaps::new(3.0, 8.0, 3.0, 8.0))
                    .corner_radius(CornerRadius::new_all(6.0))
                    .background(Color::from_argb(135, 10, 12, 18))
                    .child(
                        label()
                            .text(format!("LIVE · {}", self.title))
                            .font_size(11.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(Color::WHITE),
                    )
            }))
    }
}
