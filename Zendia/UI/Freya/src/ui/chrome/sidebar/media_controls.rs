/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Media controls at the foot of the sidebar (Zen's `ZenMediaController`).
//!
//! The card follows media playing in background tabs (up to 3 stacked cards). It reserves only its collapsed height
//! in the sidebar flow and expands upward over the tab list on hover so the tab strip never shifts.

use crate::ui::chrome::sidebar::try_use_sidebar_state;
use crate::ui::core_view::use_core;
use crate::ui::kit::icon_set::{IconLayer, LayerFx};
use crate::ui::kit::icons::icon_element_with_room;
use crate::ui::kit::surface_glass;
use crate::ui::kit::{AnimatedIcon, Icon, IconSize, Pace, focus_ring_border, use_activity_loop, use_liquid_press};
use crate::ui::liquid_glass::{GlassSlider, use_glass_appearance};
use crate::ui::theme::{ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use std::rc::Rc;
use std::time::{Duration, Instant};
use zendia_browser_core::commands::Command;
use zendia_browser_core::media::{self, MediaControl};
use zendia_browser_core::model::{MediaSession, TabId};

const BUTTON: f32 = 26.0;
const COLLAPSED_SLOT_HEIGHT: f32 = 42.0;
const REST_CARD_HEIGHT: f32 = 34.0;
const COMPACT_SECONDARY_HEIGHT: f32 = 40.0;
const STACK_PEEK: f32 = 8.0;
const STACK_INSET: f32 = 8.0;
const FAN_GAP: f32 = 6.0;
const INFO_HEIGHT: f32 = 48.0;
const PROGRESS_HEIGHT: f32 = 40.0;
/// The seek slider: Zendia's liquid glass slider at its own size (40 px tall), as in the gallery, not a shrunken copy.
const SEEK_SLIDER_SCALE: f32 = 1.0;
/// How long after a drag the shown time follows the thumb rather than the page's last report.
const SEEK_HOLD: Duration = Duration::from_millis(800);
const PLAYBACK_TICK: Duration = Duration::from_secs(1);
/// How long a note takes to rise from the playing session's icon.
const NOTES_CYCLE: Duration = Duration::from_millis(2400);

#[derive(Clone, Copy, Debug, PartialEq)]
struct StackCardGeometry {
    bottom: f32,
    inset: f32,
    height: f32,
    presence: f32,
}

fn card_height_for(session: &MediaSession, card_open: f32) -> f32 {
    let progress_h = if media::has_seekable_duration(session) {
        PROGRESS_HEIGHT * card_open
    } else {
        0.0
    };
    REST_CARD_HEIGHT + INFO_HEIGHT * card_open + progress_h
}

/// Computes continuous stacked-to-fanned placement for card `level` (`0` = front card) without snapping or scaling
/// Liquid Glass borders. Only the front card expands its marquee/seek bar; secondary cards fan out as sleek compact
/// rows so 2–3 simultaneous sessions stay legible and never eat half the sidebar or clip sliders.
fn stack_card_geometry(level: usize, front_expanded_height: f32, open: f32, shown: f32) -> StackCardGeometry {
    let t = open.clamp(0.0, 1.0);
    if level == 0 {
        return StackCardGeometry {
            bottom: 0.0,
            inset: 0.0,
            height: REST_CARD_HEIGHT + (front_expanded_height - REST_CARD_HEIGHT) * t,
            presence: shown,
        };
    }
    let level_f = level as f32;
    let rest_bottom = STACK_PEEK * level_f;
    let rest_inset = STACK_INSET * level_f;
    let rest_presence = (1.0 - 0.24 * level_f).max(0.5);

    let fan_bottom = front_expanded_height + FAN_GAP + (level - 1) as f32 * (COMPACT_SECONDARY_HEIGHT + FAN_GAP);

    StackCardGeometry {
        bottom: rest_bottom + (fan_bottom - rest_bottom) * t,
        inset: rest_inset * (1.0 - t),
        height: REST_CARD_HEIGHT + (COMPACT_SECONDARY_HEIGHT - REST_CARD_HEIGHT) * t,
        presence: shown * (rest_presence + (1.0 - rest_presence) * t),
    }
}

fn stack_overlay_height(sessions: &[MediaSession], open: f32) -> f32 {
    if sessions.is_empty() {
        return 0.0;
    }
    let front_full = card_height_for(&sessions[0], 1.0);
    sessions
        .iter()
        .enumerate()
        .map(|(level, _)| {
            let g = stack_card_geometry(level, front_full, open, 1.0);
            g.bottom + g.height
        })
        .fold(0.0f32, f32::max)
}

#[derive(Clone, PartialEq)]
pub struct SidebarMediaControls {
    pub collapsed: bool,
}

impl Component for SidebarMediaControls {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let sidebar_state = try_use_sidebar_state();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let mut hovered = use_state(|| false);
        let mut cached_sessions = use_state(Vec::<MediaSession>::new);
        let initial_active = use_hook(|| core.model().peek().active_tab);
        let mut prev_active_tab = use_state(|| initial_active);
        let mut prev_active_had_media = use_state(|| false);
        let mut delayed_tab = use_state(|| None::<TabId>);
        let mut delay_gen = use_state(|| 0u64);

        let (all_live_sessions, tab_favicons, active_tab, active_tab_has_media) = {
            use crate::ui::core_view::SliceMask;
            // Subscribe only to MEDIA when no media sessions exist so tab switches do not re-render media controls.
            let media_model = core.read_slices(SliceMask::MEDIA);
            if media_model.media_sessions.is_empty() && cached_sessions.peek().is_empty() {
                (Vec::new(), Vec::new(), media_model.active_tab, false)
            } else {
                drop(media_model);
                let model = core.read_slices(SliceMask::MEDIA | SliceMask::TABS);
                let sessions: Vec<MediaSession> = media::visible_sessions(&model).into_iter().cloned().collect();
                let favicons: Vec<(TabId, Option<String>)> = sessions
                    .iter()
                    .map(|s| (s.tab_id, model.tab(s.tab_id).and_then(|t| t.favicon.clone())))
                    .collect();
                let active_has_media = model.active_tab.is_some_and(|active_id| {
                    model
                        .media_sessions
                        .iter()
                        .any(|s| !s.dismissed && s.confirmed && !s.in_pip && !s.in_fullscreen && s.tab_id == active_id)
                });
                (sessions, favicons, model.active_tab, active_has_media)
            }
        };

        // Match Zen's `ZenMediaController`: hide at once when switching TO a card's tab, and delay revealing a tab's
        // card by `MEDIA_REAPPEAR_DELAY` (500 ms) when switching AWAY from it. Initial mounts (and gallery states)
        // appear immediately.
        let prev_tab = *prev_active_tab.peek();
        let prev_had = *prev_active_had_media.peek();
        if prev_tab != active_tab {
            prev_active_tab.set(active_tab);
            prev_active_had_media.set(active_tab_has_media);
            if let Some(leaving) = prev_tab
                && prev_had
                && all_live_sessions.iter().any(|s| s.tab_id == leaving)
            {
                delayed_tab.set(Some(leaving));
                let next_gen = delay_gen.peek().wrapping_add(1);
                delay_gen.set(next_gen);
                spawn(async move {
                    timer(motion::MEDIA_REAPPEAR_DELAY).await;
                    if *delay_gen.peek() == next_gen {
                        delayed_tab.set(None);
                    }
                });
            } else if active_tab_has_media {
                let next_gen = delay_gen.peek().wrapping_add(1);
                delay_gen.set(next_gen);
                delayed_tab.set_if_modified(None);
            }
        } else if prev_had != active_tab_has_media {
            prev_active_had_media.set(active_tab_has_media);
        }

        let current_delayed = *delayed_tab.read();
        let live_sessions: Vec<MediaSession> = all_live_sessions
            .into_iter()
            .filter(|s| Some(s.tab_id) != current_delayed)
            .collect();

        if !live_sessions.is_empty() && !self.collapsed {
            if *cached_sessions.peek() != live_sessions {
                cached_sessions.set(live_sessions.clone());
            }
        } else if live_sessions.is_empty() {
            hovered.set_if_modified(false);
        }

        let target_visible = !self.collapsed && !live_sessions.is_empty();
        let appear = use_animation_with_dependencies(&target_visible, move |conf, visible| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to, duration) = if *visible {
                (
                    0.0,
                    1.0,
                    if reduce_motion {
                        Duration::from_millis(1)
                    } else {
                        motion::MEDIA_EXPAND
                    },
                )
            } else {
                // Hide at once when switching onto the media's tab or closing it.
                (
                    1.0,
                    0.0,
                    if reduce_motion || active_tab_has_media {
                        Duration::from_millis(1)
                    } else {
                        motion::MEDIA_EXIT
                    },
                )
            };
            AnimNum::new(from, to)
                .duration(duration)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });

        let pinned_open = sidebar_state.is_some_and(|state| *state.preview_media_expanded.read());
        let expanded = (*hovered.read() || pinned_open) && target_visible;
        let expand = use_animation_with_dependencies(&expanded, move |conf, open| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *open { (0.0, 1.0) } else { (1.0, 0.0) };
            let duration = if reduce_motion {
                Duration::from_millis(1)
            } else {
                motion::MEDIA_EXPAND
            };
            AnimNum::new(from, to)
                .duration(duration)
                .ease(Ease::InOut)
                .function(motion::ease_out_fn())
        });

        // Hide entirely when the sidebar is collapsed (matching Zen's `zen-media-controls.css`).
        if self.collapsed {
            return rect().into_element();
        }

        let shown = appear.get().value().clamp(0.0, 1.0);
        if !target_visible && shown <= 0.01 {
            return rect().into_element();
        }

        let sessions = if !live_sessions.is_empty() {
            live_sessions
        } else {
            cached_sessions.read().clone()
        };
        if sessions.is_empty() {
            return rect().into_element();
        }

        let open = expand.get().value().clamp(0.0, 1.0);
        let stack_count = sessions.len();
        let slot_height = COLLAPSED_SLOT_HEIGHT + STACK_PEEK * stack_count.saturating_sub(1) as f32;
        let front_expanded_height = card_height_for(&sessions[0], 1.0);
        let overlay_height = stack_overlay_height(&sessions, open);

        // Reserve only the collapsed slot height in the sidebar layout; the floating overlay expands upward from the
        // bottom over the tab list without pushing tabs upward. Every card stays mounted under a stable key and
        // interpolates smoothly from a clean inset deck to a compact fanned stack (no snap, no `.scale` glass
        // distortion, no clipped sliders). Glass materializes via `.presence(...)` (`LiquidGlassEverywhere.md`).
        let mut cards: Vec<Element> = Vec::with_capacity(stack_count);
        for (level, session) in sessions.iter().enumerate().rev() {
            let favicon = tab_favicons
                .iter()
                .find(|(tid, _)| *tid == session.tab_id)
                .and_then(|(_, fav)| fav.clone());
            let geom = stack_card_geometry(level, front_expanded_height, open, shown);
            let card_el: Element = if level == 0 {
                MediaSessionCard {
                    session: session.clone(),
                    favicon,
                    open,
                    hovered: expanded,
                    is_front: true,
                    presence: geom.presence,
                    key: DiffKey::from(&format!("media-card-{}", session.id.0)),
                }
                .into_element()
            } else {
                SecondaryMediaCard {
                    session: session.clone(),
                    favicon,
                    open,
                    height: geom.height,
                    presence: geom.presence,
                    key: DiffKey::from(&format!("media-card-{}", session.id.0)),
                }
                .into_element()
            };
            cards.push(
                rect()
                    .key(format!("media-slot-{}", session.id.0))
                    .position(
                        Position::new_absolute()
                            .bottom(geom.bottom)
                            .left(geom.inset)
                            .right(geom.inset),
                    )
                    .height(Size::px(geom.height))
                    .child(card_el)
                    .into_element(),
            );
        }

        rect()
            .width(Size::fill())
            .height(Size::px(slot_height))
            .padding(Gaps::new(4.0, 2.0, 4.0, 2.0))
            .child(
                rect()
                    .layer(Layer::Relative(12))
                    .position(Position::new_absolute().bottom(0.0).left(0.0).right(0.0))
                    .width(Size::percent(100.0))
                    .height(Size::px(overlay_height))
                    .offset_y(10.0 * (1.0 - shown))
                    .on_pointer_over(move |_| hovered.set_if_modified(true))
                    .on_pointer_out(move |_| hovered.set_if_modified(false))
                    .children(cards),
            )
            .into_element()
    }
}

/// Compact row for stacked secondary media sessions (`level >= 1`). Keeps its glass shell blank while resting in
/// the deck behind the front card and smoothly reveals focus, title, play/pause, mute, and dismiss when hovered.
#[derive(Clone, PartialEq)]
struct SecondaryMediaCard {
    session: MediaSession,
    favicon: Option<String>,
    open: f32,
    height: f32,
    presence: f32,
    key: DiffKey,
}

impl KeyExt for SecondaryMediaCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SecondaryMediaCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let session = &self.session;
        let reveal = ((self.open - 0.2) / 0.5).clamp(0.0, 1.0);
        let title = if session.title.trim().is_empty() {
            session.artist.clone()
        } else {
            session.title.clone()
        };

        let row: Element = if reveal > 0.01 {
            let focus_core = core.clone();
            let session_id = session.id;
            rect()
                .width(Size::fill())
                .height(Size::fill())
                .opacity(reveal)
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(4.0)
                .child(MediaFocusButton {
                    session_id: session.id,
                    favicon: self.favicon.clone(),
                    is_playing: session.is_playing,
                    is_muted: session.is_muted,
                    hovered: true,
                    is_front: false,
                })
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .cursor(CursorIcon::Pointer)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt("Go to the media's tab")
                        .on_press(move |_| {
                            focus_core.invoke_or_log(Command::MediaSessionControl {
                                session_id,
                                control: MediaControl::Focus,
                            });
                        })
                        .child(
                            label()
                                .width(Size::fill())
                                .text(title)
                                .font_size(12.0)
                                .font_weight(FontWeight::MEDIUM)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(theme.color(ThemeRole::Text)),
                        ),
                )
                .maybe_child(session.sharing_mic.then(|| {
                    MediaButton::new(
                        session,
                        if session.mic_muted {
                            "microphone-blocked"
                        } else {
                            "microphone"
                        },
                        if session.mic_muted {
                            "Unmute microphone"
                        } else {
                            "Mute microphone"
                        },
                        MediaControl::ToggleMic,
                    )
                    .active(session.mic_muted)
                }))
                .maybe_child(session.sharing_camera.then(|| {
                    MediaButton::new(
                        session,
                        "camera",
                        if session.camera_muted {
                            "Enable camera"
                        } else {
                            "Disable camera"
                        },
                        MediaControl::ToggleCamera,
                    )
                    .active(session.camera_muted)
                }))
                .child(play_button(session))
                .child(MediaButton::new(
                    session,
                    mute_icon(session),
                    if session.is_muted { "Unmute" } else { "Mute" },
                    MediaControl::ToggleMute,
                ))
                .child(MediaButton::new(
                    session,
                    "close",
                    "Hide media controls",
                    MediaControl::Dismiss,
                ))
                .into_element()
        } else {
            rect().width(Size::fill()).height(Size::fill()).into_element()
        };

        surface_glass(12.0)
            .elevated(false)
            .presence(self.presence)
            .width(Size::fill())
            .height(Size::px(self.height))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .padding(Gaps::new(4.0, 6.0, 4.0, 6.0))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .a11y_role(AccessibilityRole::Group)
                    .a11y_alt(format!("Media: {}", session.title))
                    .child(row),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct MediaSessionCard {
    session: MediaSession,
    favicon: Option<String>,
    open: f32,
    hovered: bool,
    is_front: bool,
    presence: f32,
    key: DiffKey,
}

impl KeyExt for MediaSessionCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for MediaSessionCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let session = &self.session;
        let open = self.open;

        let focus_button = MediaFocusButton {
            session_id: session.id,
            favicon: self.favicon.clone(),
            is_playing: session.is_playing,
            is_muted: session.is_muted,
            hovered: self.hovered,
            is_front: self.is_front,
        };

        let show_controls = self.is_front || open > 0.05;
        let controls_row: Element = if show_controls {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .main_align(Alignment::SpaceBetween)
                .cross_align(Alignment::center())
                .child(focus_button)
                .maybe_child(session.sharing_mic.then(|| {
                    MediaButton::new(
                        session,
                        if session.mic_muted {
                            "microphone-blocked"
                        } else {
                            "microphone"
                        },
                        if session.mic_muted {
                            "Unmute microphone"
                        } else {
                            "Mute microphone"
                        },
                        MediaControl::ToggleMic,
                    )
                    .active(session.mic_muted)
                }))
                .maybe_child(session.sharing_camera.then(|| {
                    MediaButton::new(
                        session,
                        "camera",
                        if session.camera_muted {
                            "Enable camera"
                        } else {
                            "Disable camera"
                        },
                        MediaControl::ToggleCamera,
                    )
                    .active(session.camera_muted)
                }))
                .child(
                    MediaButton::new(session, "previous", "Previous track", MediaControl::Previous)
                        .disabled(!session.has_previous),
                )
                .child(play_button(session))
                .child(MediaButton::new(session, "next", "Next track", MediaControl::Next).disabled(!session.has_next))
                .child(MediaButton::new(
                    session,
                    mute_icon(session),
                    if session.is_muted { "Unmute" } else { "Mute" },
                    MediaControl::ToggleMute,
                ))
                .into_element()
        } else {
            // Stacked peek cards behind the front card keep only their glass shell so buttons do not bleed through.
            rect().width(Size::fill()).height(Size::px(BUTTON)).into_element()
        };

        // Dragged by its title, the card carries its video at this moment: the frame and a link at the time go to the
        // agent or web chat; the link alone to the tab list or other applications.
        let drag_source = {
            let model = core.model().peek();
            let tab_url = model.tab(session.tab_id).map(|t| t.url.clone()).unwrap_or_default();
            let secs = f64::from(session.position_secs);
            let url = if session.is_live {
                tab_url
            } else {
                zendia_browser_core::dnd::timestamped_url(&tab_url, secs)
            };
            crate::ui::dnd::use_drag_source((!url.is_empty()).then(|| zendia_browser_core::dnd::DragPayload::Video {
                tab_id: session.tab_id,
                url,
                title: (!session.title.trim().is_empty()).then(|| session.title.clone()),
                time_ms: (!session.is_live && secs > 0.0).then(|| (secs * 1000.0) as u64),
            }))
        };
        let info = (open > 0.01).then(|| {
            let focus_core = core.clone();
            let session_id = session.id;
            rect()
                .width(Size::fill())
                .height(Size::px(INFO_HEIGHT * open))
                .opacity(open)
                .overflow(Overflow::Clip)
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .padding(Gaps::new(0.0, 0.0, 0.0, 4.0))
                .child(
                    drag_source
                        .attach(rect())
                        .width(Size::flex(1.0))
                        .spacing(2.0)
                        .cursor(CursorIcon::Pointer)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt("Go to the media's tab")
                        .on_press(move |_| {
                            focus_core.invoke_or_log(Command::MediaSessionControl {
                                session_id,
                                control: MediaControl::Focus,
                            });
                        })
                        .child(MarqueeLabel {
                            text: session.title.clone(),
                            font_size: 12.5,
                            font_weight: FontWeight::SEMI_BOLD,
                            color: theme.color(ThemeRole::Text),
                            scrolling: self.hovered,
                        })
                        .child(MarqueeLabel {
                            text: session.artist.clone(),
                            font_size: 11.0,
                            font_weight: FontWeight::NORMAL,
                            color: theme.color(ThemeRole::TextMuted),
                            scrolling: self.hovered,
                        }),
                )
                .maybe_child(session.supports_pip.then(|| {
                    MediaButton::new(
                        session,
                        if session.in_pip {
                            "picture-in-picture-exit"
                        } else {
                            "picture-in-picture"
                        },
                        if session.in_pip {
                            "Exit Picture-in-Picture"
                        } else {
                            "Picture-in-Picture"
                        },
                        MediaControl::PictureInPicture,
                    )
                    .active(session.in_pip)
                }))
                .child(MediaButton::new(
                    session,
                    "close",
                    "Hide media controls",
                    MediaControl::Dismiss,
                ))
        });

        let show_progress = open > 0.01 && media::has_seekable_duration(session);
        let progress = show_progress.then(|| MediaProgress {
            session: session.clone(),
            open,
        });

        surface_glass(12.0)
            .elevated(false)
            .presence(self.presence)
            .width(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(4.0, 6.0, 4.0, 6.0))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .a11y_role(AccessibilityRole::Group)
                    .a11y_alt(format!("Media: {}", session.title))
                    .maybe_child(info)
                    .maybe_child(progress)
                    .child(controls_row),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Single-line title or artist label that scrolls smoothly back and forth over 10 s on hover when wider than its slot
/// (matching Zen's `zen-media-controls.css`), falling back to static ellipsis when Reduce Motion is enabled.
#[derive(Clone, PartialEq)]
struct MarqueeLabel {
    text: String,
    font_size: f32,
    font_weight: FontWeight,
    color: Color,
    scrolling: bool,
}

impl Component for MarqueeLabel {
    fn render(&self) -> impl IntoElement {
        let reduce_motion = use_glass_appearance().reduce_motion;
        let mut clip_width = use_state(|| 0.0_f32);
        let mut content_width = use_state(|| 0.0_f32);

        let overflow = (*content_width.read() - *clip_width.read()).max(0.0);
        let should_scroll = self.scrolling && overflow > 2.0 && !reduce_motion;
        let scroll_anim = use_animation_with_dependencies(&should_scroll, |conf, active| {
            if *active {
                conf.on_creation(OnCreation::Run);
                conf.on_change(OnChange::Rerun);
                // 4 s glide + 1 s pause + 4 s return + 1 s pause = 10 s round-trip.
                conf.on_finish(OnFinish::reverse_with_delay(Duration::from_millis(1000)));
            } else {
                conf.on_creation(OnCreation::Finish);
                conf.on_change(OnChange::Reset);
            }
            AnimNum::new(0.0, 1.0)
                .duration(Duration::from_millis(4000))
                .ease(Ease::InOut)
                .function(Function::Sine)
        });

        let phase = if should_scroll {
            scroll_anim.get().value().clamp(0.0, 1.0)
        } else {
            0.0
        };
        let shift_x = -overflow * phase;

        rect()
            .width(Size::fill())
            .height(Size::px(self.font_size + 5.0))
            .overflow(Overflow::Clip)
            .on_sized(move |e: Event<SizedEventData>| {
                let w = e.area.width();
                if (*clip_width.peek() - w).abs() > 0.5 {
                    clip_width.set(w);
                }
            })
            .child(if should_scroll {
                rect()
                    .width(Size::px(2000.0))
                    .direction(Direction::Horizontal)
                    .child(
                        rect()
                            .width(Size::auto())
                            .offset_x(shift_x)
                            .on_sized(move |e: Event<SizedEventData>| {
                                let w = e.area.width();
                                if (*content_width.peek() - w).abs() > 0.5 {
                                    content_width.set(w);
                                }
                            })
                            .child(
                                label()
                                    .text(self.text.clone())
                                    .font_size(self.font_size)
                                    .font_weight(self.font_weight)
                                    .max_lines(1)
                                    .color(self.color),
                            ),
                    )
                    .into_element()
            } else {
                // Measure natural text width off-flow while showing clean single-line ellipsis at rest.
                rect()
                    .width(Size::fill())
                    .child(
                        label()
                            .text(self.text.clone())
                            .font_size(self.font_size)
                            .font_weight(self.font_weight)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(self.color),
                    )
                    .child(
                        rect()
                            .position(Position::new_absolute().top(-40.0).left(0.0))
                            .width(Size::px(2000.0))
                            .opacity(0.0)
                            .direction(Direction::Horizontal)
                            .child(
                                rect()
                                    .width(Size::auto())
                                    .on_sized(move |e: Event<SizedEventData>| {
                                        let w = e.area.width();
                                        if (*content_width.peek() - w).abs() > 0.5 {
                                            content_width.set(w);
                                        }
                                    })
                                    .child(
                                        label()
                                            .text(self.text.clone())
                                            .font_size(self.font_size)
                                            .font_weight(self.font_weight)
                                            .max_lines(1),
                                    ),
                            ),
                    )
                    .into_element()
            })
    }
}

/// Tab favicon focus button at the start of the media controls row (Zen's `.zen-media-focus-button`), with rising
/// musical notes while playing (obeying Reduce Motion).
#[derive(Clone, PartialEq)]
struct MediaFocusButton {
    session_id: zendia_browser_core::model::MediaSessionId,
    favicon: Option<String>,
    is_playing: bool,
    is_muted: bool,
    hovered: bool,
    is_front: bool,
}

impl Component for MediaFocusButton {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let press = use_liquid_press(true);
        let mut btn_hovered = use_state(|| false);
        let a11y_id = use_hook(AccessibilityId::new_unique);
        let focus = use_focus(a11y_id);

        let show_playing = self.is_playing && !self.is_muted && !self.hovered && self.is_front;
        let animate_notes = show_playing && !reduce_motion;
        let notes = use_activity_loop(animate_notes, NOTES_CYCLE, Pace::Calm);

        let session_id = self.session_id;
        let focus_core = core.clone();
        let key_core = core;
        let bg = if *btn_hovered.read() {
            theme.rgba(ThemeRole::Text).with_alpha(0.10).to_color()
        } else {
            Color::TRANSPARENT
        };
        let icon_name = self.favicon.as_deref().unwrap_or("sound").to_string();
        let accent = theme.color(ThemeRole::Accent);

        // NB: The notes' time is read as they are painted (see `ActivityLoop`).
        let note = Icon::new("now-playing").size(IconSize::Small).color(accent).resolve();
        let note_el = |ahead: f32, start_x: f32| {
            let notes = notes?;
            let px = IconSize::Small.px();
            // As far as a note gets from its place.
            const ROOM: f32 = 10.0;
            let rise = move |_: &IconLayer| {
                let p = (notes.phase() + ahead).fract();
                let sway = if p < 0.5 {
                    let q = p * 2.0;
                    4.0 * q * (1.0 - q)
                } else {
                    let q = (p - 0.5) * 2.0;
                    -4.0 * q * (1.0 - q)
                };
                LayerFx {
                    alpha: (4.0 * p * (1.0 - p)).clamp(0.0, 1.0) * 0.9,
                    offset: (sway * 3.0 / px, (10.0 - 16.0 * p) / px),
                    ..LayerFx::default()
                }
            };
            Some(
                rect()
                    .position(Position::new_absolute().left(start_x - ROOM).top(-ROOM))
                    .interactive(Interactive::No)
                    .child(icon_element_with_room(note.clone(), ROOM, Some(Rc::new(rise)))),
            )
        };

        let button = rect()
            .width(Size::px(BUTTON))
            .height(Size::px(BUTTON))
            .corner_radius(CornerRadius::new_all(5.0))
            .background(bg)
            .border(focus_ring_border(focus() != Focus::Not, &theme, Border::new()))
            .center()
            .cursor(CursorIcon::Pointer)
            .a11y_id(a11y_id)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("Switch to playing tab")
            .a11y_focusable(true)
            .on_pointer_over(move |_| btn_hovered.set_if_modified(true))
            .on_pointer_out(move |_| btn_hovered.set_if_modified(false))
            .on_press(move |_| {
                focus_core.invoke_or_log(Command::MediaSessionControl {
                    session_id,
                    control: MediaControl::Focus,
                });
            })
            .on_key_down(move |e: Event<KeyboardEventData>| {
                if matches!(e.key, Key::Named(NamedKey::Enter)) || e.key == Key::Character(" ".into()) {
                    e.stop_propagation();
                    e.prevent_default();
                    key_core.invoke_or_log(Command::MediaSessionControl {
                        session_id,
                        control: MediaControl::Focus,
                    });
                }
            })
            .child(crate::ui::kit::favicon_glyph(
                &icon_name,
                IconSize::Regular,
                theme.color(ThemeRole::Text),
            ))
            .maybe_child(note_el(0.0, 12.0))
            .maybe_child(note_el(0.5, 4.0))
            .maybe_child((show_playing && reduce_motion).then(|| {
                rect()
                    .position(Position::new_absolute().right(1.0).bottom(1.0))
                    .child(Icon::new("now-playing").size(IconSize::Small).color(accent))
            }));

        press.attach(button, None)
    }
}

fn mute_icon(session: &MediaSession) -> &'static str {
    if session.is_muted { "sound-off" } else { "sound" }
}

fn play_button(session: &MediaSession) -> MediaButton {
    if session.is_playing {
        MediaButton::new(session, "pause", "Pause", MediaControl::TogglePlay)
    } else {
        MediaButton::new(session, "play", "Play", MediaControl::TogglePlay)
    }
}

#[derive(Clone, PartialEq)]
struct MediaButton {
    session: MediaSession,
    icon: &'static str,
    label: &'static str,
    control: MediaControl,
    disabled: bool,
    active: bool,
}

impl MediaButton {
    fn new(session: &MediaSession, icon: &'static str, label: &'static str, control: MediaControl) -> Self {
        Self {
            session: session.clone(),
            icon,
            label,
            control,
            disabled: false,
            active: false,
        }
    }

    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }
}

impl Component for MediaButton {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let press = use_liquid_press(!self.disabled);
        let mut hovered = use_state(|| false);
        let a11y_id = use_hook(AccessibilityId::new_unique);
        let focus = use_focus(a11y_id);

        let session_id = self.session.id;
        let control = self.control;
        let disabled = self.disabled;
        let run = move || {
            if !disabled {
                core.invoke_or_log(Command::MediaSessionControl { session_id, control });
            }
        };
        let run_key = run.clone();

        let bg = if self.active && !disabled {
            theme.rgba(ThemeRole::Accent).with_alpha(0.22).to_color()
        } else if *hovered.read() && !disabled {
            theme.rgba(ThemeRole::Text).with_alpha(0.10).to_color()
        } else {
            Color::TRANSPARENT
        };
        let icon_role = if self.active && !disabled {
            ThemeRole::Accent
        } else {
            ThemeRole::Text
        };

        let button = rect()
            .width(Size::px(BUTTON))
            .height(Size::px(BUTTON))
            .corner_radius(CornerRadius::new_all(5.0))
            .background(bg)
            .border(focus_ring_border(focus() != Focus::Not, &theme, Border::new()))
            .center()
            .opacity(if disabled { 0.4 } else { 1.0 })
            .cursor(if disabled {
                CursorIcon::Default
            } else {
                CursorIcon::Pointer
            })
            .a11y_id(a11y_id)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(self.label)
            .a11y_focusable(!disabled)
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| hovered.set_if_modified(false))
            .on_press(move |_| run())
            .on_key_down(move |e: Event<KeyboardEventData>| {
                if matches!(e.key, Key::Named(NamedKey::Enter)) || e.key == Key::Character(" ".into()) {
                    e.stop_propagation();
                    e.prevent_default();
                    run_key();
                }
            })
            // Play and pause, sound and muted, morph into each other (IconGuide.md, section 6).
            .child(AnimatedIcon::new(self.icon).size(IconSize::Regular).role(icon_role));

        press.attach(button, None)
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.control.command_name())
    }
}

/// Current time, a draggable seek bar with animated hover thumb, and the duration.
#[derive(Clone, PartialEq)]
struct MediaProgress {
    session: MediaSession,
    open: f32,
}

impl Component for MediaProgress {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        // Where the user last dragged the seek slider, and when: the time shown follows the thumb, and the local clock
        // holds still, until the page reports the new position.
        let mut drag_preview = use_state(|| None::<(f32, Instant)>);
        let mut elapsed_offset = use_state(|| 0.0f32);
        let mut tick_key = use_state(|| (0u64, 0u32, false));
        let mut tick_gen = use_state(|| 0u64);

        let duration = self.session.duration_secs.unwrap_or(0.0);
        let current_tick_key = (
            self.session.id.0,
            self.session.position_secs.to_bits(),
            self.session.is_playing,
        );
        if *tick_key.peek() != current_tick_key {
            tick_key.set(current_tick_key);
            elapsed_offset.set_if_modified(0.0);
            let next_gen = tick_gen.peek().wrapping_add(1);
            tick_gen.set(next_gen);
            if self.session.is_playing && duration > 0.0 {
                let base_pos = self.session.position_secs;
                spawn(async move {
                    loop {
                        timer(PLAYBACK_TICK).await;
                        if *tick_gen.peek() != next_gen {
                            break;
                        }
                        if drag_preview.peek().is_some_and(|(_, at)| at.elapsed() < SEEK_HOLD) {
                            continue;
                        }
                        let next_offset = *elapsed_offset.peek() + 1.0;
                        if base_pos + next_offset >= duration {
                            elapsed_offset.set((duration - base_pos).max(0.0));
                            break;
                        }
                        elapsed_offset.set(next_offset);
                    }
                });
            }
        }

        let dragged = (*drag_preview.read()).and_then(|(pos, at)| (at.elapsed() < SEEK_HOLD).then_some(pos));
        let displayed_pos = dragged
            .unwrap_or(self.session.position_secs + *elapsed_offset.read())
            .clamp(0.0, duration.max(0.0));
        let session_id = self.session.id;

        let time_label = |text: String| {
            label()
                .text(text)
                .font_size(10.5)
                .font_weight(FontWeight::MEDIUM)
                .color(theme.faded(ThemeRole::Text, 0.7))
        };

        rect()
            .width(Size::fill())
            .height(Size::px(PROGRESS_HEIGHT * self.open))
            .opacity(self.open)
            .overflow(Overflow::Clip)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .padding(Gaps::new(0.0, 4.0, 0.0, 4.0))
            .child(time_label(media::format_media_time(displayed_pos)))
            .child(
                rect().width(Size::flex(1.0)).a11y_alt("Seek").child(
                    GlassSlider::new(displayed_pos)
                        .range(0.0, duration.max(0.01))
                        .step(0.0)
                        .scale(SEEK_SLIDER_SCALE)
                        .disabled(duration <= 0.0)
                        .on_change(move |pos: f32| {
                            drag_preview.set(Some((pos, Instant::now())));
                            core.invoke_or_log(Command::MediaSessionControl {
                                session_id,
                                control: MediaControl::Seek(pos),
                            });
                        }),
                ),
            )
            .child(time_label(media::format_media_time(duration)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_browser_core::model::MediaSessionId;

    #[test]
    fn stacked_cards_interpolate_continuously_without_overlapping_or_snapping() {
        let sessions = vec![
            media::sample_session(MediaSessionId(1), TabId(1)),
            media::sample_session(MediaSessionId(2), TabId(2)),
            media::sample_session(MediaSessionId(3), TabId(3)),
        ];
        let front_full = card_height_for(&sessions[0], 1.0);
        assert_eq!(front_full, REST_CARD_HEIGHT + INFO_HEIGHT + PROGRESS_HEIGHT);

        // Resting deck: uniform peek steps and horizontal insets, no negative heights.
        let r0 = stack_card_geometry(0, front_full, 0.0, 1.0);
        let r1 = stack_card_geometry(1, front_full, 0.0, 1.0);
        let r2 = stack_card_geometry(2, front_full, 0.0, 1.0);
        assert_eq!((r0.bottom, r0.inset, r0.height), (0.0, 0.0, REST_CARD_HEIGHT));
        assert_eq!(
            (r1.bottom, r1.inset, r1.height),
            (STACK_PEEK, STACK_INSET, REST_CARD_HEIGHT)
        );
        assert_eq!(
            (r2.bottom, r2.inset, r2.height),
            (STACK_PEEK * 2.0, STACK_INSET * 2.0, REST_CARD_HEIGHT)
        );
        assert_eq!(
            stack_overlay_height(&sessions, 0.0),
            REST_CARD_HEIGHT + STACK_PEEK * 2.0
        );

        // Expanded stack: full front card + compact secondary rows with exact FAN_GAP spacing and zero inset.
        let e0 = stack_card_geometry(0, front_full, 1.0, 1.0);
        let e1 = stack_card_geometry(1, front_full, 1.0, 1.0);
        let e2 = stack_card_geometry(2, front_full, 1.0, 1.0);
        assert_eq!((e0.bottom, e0.height), (0.0, front_full));
        assert_eq!(
            (e1.bottom, e1.inset, e1.height),
            (front_full + FAN_GAP, 0.0, COMPACT_SECONDARY_HEIGHT)
        );
        assert_eq!(
            (e2.bottom, e2.inset, e2.height),
            (
                front_full + FAN_GAP + COMPACT_SECONDARY_HEIGHT + FAN_GAP,
                0.0,
                COMPACT_SECONDARY_HEIGHT
            )
        );
        let expanded_total = stack_overlay_height(&sessions, 1.0);
        assert_eq!(expanded_total, e2.bottom + e2.height);
        assert!(
            expanded_total < 220.0,
            "3 stacked expanded cards should stay compact, got {expanded_total}"
        );

        // Continuous across open == 0.0..=1.0 (no jump at 0.05).
        let before = stack_overlay_height(&sessions, 0.04);
        let after = stack_overlay_height(&sessions, 0.06);
        assert!(
            (after - before).abs() < 6.0,
            "overlay height jumped from {before} to {after}"
        );
    }

    #[test]
    fn livestream_front_card_reduces_expanded_stack_height() {
        let mut live = media::sample_session(MediaSessionId(1), TabId(1));
        live.is_live = true;
        live.duration_secs = None;
        let sessions = vec![live, media::sample_session(MediaSessionId(2), TabId(2))];
        let expected_front = REST_CARD_HEIGHT + INFO_HEIGHT;
        assert_eq!(
            stack_overlay_height(&sessions, 1.0),
            expected_front + FAN_GAP + COMPACT_SECONDARY_HEIGHT
        );
    }
}
