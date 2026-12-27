/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Gallery section for real Media Controls, Picture-in-Picture player & controls, video hover toggle, and
//! Reduced Motion fidelity.

use crate::gallery::registry::GalleryCore;
use crate::gallery::sections::{demo_card, state_caption};
use crate::ui::chrome::WindowShell;
use crate::ui::chrome::sidebar::{SidebarViewState, try_use_sidebar_state};
use crate::ui::core_view::use_core;
use crate::ui::liquid_glass::{GlassAppearance, use_provide_glass_appearance};
use crate::ui::page::pip_toggle::PipVideoToggle;
use crate::ui::page::{PageArea, PaneMode};
use crate::ui::pip::{PipPlayerSurface, PipPopover};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::media;
use zendia_browser_core::model::{BrowserModel, MediaSessionId, SpaceId, TabId};
use zendia_browser_core::pip::{PipHoverToggle, PipSubtitleSize, TabVideoInfo, sample_pip_session};

const DOCS: TabId = TabId(12);
const RELEASES: TabId = TabId(9);
const TAB_SECOND: TabId = TabId(10);
const TAB_THIRD: TabId = TabId(11);

#[derive(Clone)]
pub struct MediaPipSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
}

impl PartialEq for MediaPipSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

fn configure_fixture(state_id: &str, gallery_core: &GalleryCore, sidebar_state: Option<SidebarViewState>) {
    if let Some(state) = sidebar_state {
        state.reset();
    }
    let mut model: BrowserModel = super::gallery_sample_model();
    model.active_tab = Some(DOCS);
    if let Some(window) = model.windows.first_mut() {
        window.active_tab = Some(DOCS);
    }
    if let Some(space) = model.spaces.iter_mut().find(|s| s.id == SpaceId(1)) {
        space.last_active_tab = Some(DOCS);
    }
    model.media_sessions.clear();
    model.tab_videos.clear();
    model.pip = None;
    model.pip_hover_toggle = None;

    let mut media_expanded = false;
    match state_id {
        "sidebar-playing" => {
            let session = media::sample_session(MediaSessionId(1), RELEASES);
            model.media_sessions.push(session);
            model.tab_videos.insert(
                DOCS,
                TabVideoInfo {
                    eligible_pip_count: 1,
                    has_playing_video: true,
                    has_unmuted_playing_video: true,
                    has_visible_playing_video: true,
                    duration_secs: Some(184.0),
                    video_size: Some((1280, 720)),
                    ..Default::default()
                },
            );
        }
        "sidebar-expanded" | "sidebar-reduced-motion" => {
            let mut session = media::sample_session(MediaSessionId(1), RELEASES);
            session.title = "Symphony No. 9 in D Minor, Op. 125 — IV. Presto / Allegro Assai".to_string();
            session.artist = "Vienna Philharmonic Orchestra & Chorus — Live Concert Hall Recording".to_string();
            session.position_secs = 112.0;
            session.duration_secs = Some(268.0);
            model.media_sessions.push(session);
            media_expanded = true;
        }
        "sidebar-stacked" => {
            let mut first = media::sample_session(MediaSessionId(1), TAB_THIRD);
            first.title = "Ambient Rain & Distant Thunder".to_string();
            first.artist = "Soundscapes · 3h Mix".to_string();
            first.is_playing = false;

            let mut second = media::sample_session(MediaSessionId(2), TAB_SECOND);
            second.title = "Rust Async Internals — Deep Dive".to_string();
            second.artist = "Systems Conference 2026".to_string();
            second.is_playing = false;

            let mut front = media::sample_session(MediaSessionId(3), RELEASES);
            front.title = "Alpine Sunrise — 4K HDR Timelapse".to_string();
            front.artist = "Mountain Cinema".to_string();
            front.is_playing = true;
            front.position_secs = 84.0;
            front.duration_secs = Some(240.0);

            model.media_sessions = vec![first, second, front];
        }
        "sidebar-livestream" => {
            let mut live = media::sample_session(MediaSessionId(1), RELEASES);
            live.title = "24/7 Orbital Earth View — Live Telemetry Feed".to_string();
            live.artist = "Space Station Live".to_string();
            live.is_live = true;
            live.duration_secs = None;
            live.can_seek = false;
            live.has_previous = false;
            live.has_next = false;
            model.media_sessions.push(live);
            media_expanded = true;
        }
        "pip-player" => {
            model.pip = Some(sample_pip_session(RELEASES));
        }
        "pip-player-clean" => {
            model.pip = Some(sample_pip_session(RELEASES));
        }
        "pip-player-popovers" => {
            let mut pip = sample_pip_session(RELEASES);
            pip.playback_rate = 1.25;
            pip.has_subtitles = true;
            pip.subtitles_enabled = true;
            pip.subtitle_font_size = PipSubtitleSize::Medium;
            model.pip = Some(pip);
        }
        "pip-player-livestream" => {
            let mut pip = sample_pip_session(RELEASES);
            pip.title = "Orbital Earth View — Live Feed".to_string();
            pip.is_live = true;
            pip.duration_secs = None;
            model.pip = Some(pip);
        }
        "pip-hover-toggle" => {
            model.tab_videos.insert(
                DOCS,
                TabVideoInfo {
                    eligible_pip_count: 1,
                    has_playing_video: true,
                    has_unmuted_playing_video: true,
                    has_visible_playing_video: true,
                    duration_secs: Some(612.0),
                    video_size: Some((1920, 1080)),
                    ..Default::default()
                },
            );
            model.pip_hover_toggle = Some(PipHoverToggle {
                tab_id: DOCS,
                video_rect: (0.08, 0.14, 0.84, 0.70),
                duration_secs: 612.0,
                video_ref: 1,
                page_dark: None,
            });
        }
        "widevine-module" => {
            model.settings.drm_enabled = true;
            model.drm.widevine = zendia_browser_core::drm::WidevineState {
                compiled_in: true,
                installed_version: Some("4.10.3112.0".to_string()),
                cdm_path: Some("/profile/widevine/4.10.3112.0/libwidevinecdm.so".to_string()),
                capabilities: Some(zendia_browser_core::drm::WidevineCapabilities {
                    version: "4.10.3112.0".to_string(),
                    ..Default::default()
                }),
                last_updated_epoch_secs: Some(1_797_200_000),
                last_checked_epoch_secs: Some(1_797_200_000),
                activation: zendia_browser_core::drm::WidevineActivation::AlwaysActivate,
                auto_update: true,
                status: zendia_browser_core::drm::WidevineInstallStatus::Installed,
            };
        }
        _ => {}
    }

    gallery_core.stub().replace_model(model);
    if let Some(state) = sidebar_state {
        let mut expanded = state.preview_media_expanded;
        expanded.set(media_expanded);
    }
}

impl Component for MediaPipSection {
    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.state_id)
    }

    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let sidebar_state = try_use_sidebar_state();
        let location = use_state(|| "https://video.example.org/watch/alpine-sunrise".to_string());
        let location_a11y_id = use_hook(AccessibilityId::new_unique);
        let applied_state = use_state(String::new);
        let toggle_compact_hovered = use_state(|| false);
        let toggle_expanded_hovered = use_state(|| true);

        if *applied_state.peek() != self.state_id {
            let mut applied = applied_state;
            applied.set(self.state_id.clone());
            configure_fixture(&self.state_id, &self.gallery_core, sidebar_state);
        }

        let state_id = self.state_id.as_str();
        let current_pip = core.model().read().pip.clone().unwrap_or_else(|| {
            let mut pip = sample_pip_session(RELEASES);
            if state_id == "pip-player-livestream" {
                pip.is_live = true;
                pip.duration_secs = None;
            }
            pip
        });

        match state_id {
            "sidebar-playing" | "sidebar-expanded" | "sidebar-stacked" | "sidebar-livestream" => {
                let title = match state_id {
                    "sidebar-playing" => "Media card at rest + address bar PiP button",
                    "sidebar-expanded" => "Expanded media card (10 s hover marquee + seek + PiP)",
                    "sidebar-stacked" => "3 stacked background media sessions",
                    _ => "Live stream media card (time & seek bar hidden)",
                };
                let subtitle = match state_id {
                    "sidebar-playing" => {
                        "Musical notes rise from the focus button while playing; the address bar shows the PiP icon while a video plays on the active tab."
                    }
                    "sidebar-expanded" => {
                        "Long titles and artist names glide back and forth over 10 s on hover; Close pauses playback and hides the card."
                    }
                    "sidebar-stacked" => {
                        "Up to 3 background sessions stack with graduated Liquid Glass presence; hovering fans them out above the tab strip."
                    }
                    _ => {
                        "Livestreams omit elapsed/total time and the seek bar while keeping transport, mute, PiP, and dismiss."
                    }
                };
                demo_card(
                    title,
                    subtitle,
                    rect()
                        .width(Size::fill())
                        .height(Size::px(580.0))
                        .corner_radius(CornerRadius::new_all(theme.radii.dock))
                        .overflow(Overflow::Clip)
                        .border(
                            Border::new()
                                .width(1.0)
                                .alignment(BorderAlignment::Inner)
                                .fill(theme.color(ThemeRole::BorderSubtle)),
                        )
                        .child(
                            WindowShell::new(location, location_a11y_id, PageArea::new(PaneMode::Placeholder))
                                .interactive_window_controls(false),
                        ),
                )
            }
            "sidebar-reduced-motion" => demo_card(
                "Reduce Motion media card",
                "With Reduce Motion enabled, musical notes stay static (no floating bounce) and long titles stay truncated with static ellipsis.",
                ReducedMotionFrame {
                    location,
                    location_a11y_id,
                    border: theme.color(ThemeRole::BorderSubtle),
                    radius: theme.radii.dock,
                }
                .into_element(),
            ),
            "pip-player" => demo_card(
                "Picture-in-Picture window (hover controls)",
                "Frameless always-on-top window with Zendia Clear Liquid Glass controls: Close, Minimize, Back to tab, scrubber, seek ±5 s, play/pause, mute/volume, speed, captions, fullscreen.",
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(12.0, 0.0, 12.0, 0.0))
                    .main_align(Alignment::center())
                    .cross_align(Alignment::center())
                    .child(
                        rect()
                            .width(Size::px(540.0))
                            .height(Size::px(304.0))
                            .corner_radius(CornerRadius::new_all(12.0))
                            .shadow(Shadow::new().y(14.0).blur(32.0).color(Color::from_argb(110, 0, 0, 0)))
                            .child(PipPlayerSurface::new(current_pip, None).force_controls_visible(true)),
                    ),
            ),
            "pip-player-clean" => demo_card(
                "Picture-in-Picture window (clean unhovered state)",
                "When the pointer leaves the PiP window, all glass controls hide cleanly so the video plays unobstructed inside its 12 px rounded frame.",
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(12.0, 0.0, 12.0, 0.0))
                    .main_align(Alignment::center())
                    .cross_align(Alignment::center())
                    .child(
                        rect()
                            .width(Size::px(540.0))
                            .height(Size::px(304.0))
                            .corner_radius(CornerRadius::new_all(12.0))
                            .shadow(Shadow::new().y(14.0).blur(32.0).color(Color::from_argb(110, 0, 0, 0)))
                            .child(PipPlayerSurface::new(current_pip, None).force_controls_visible(false)),
                    ),
            ),
            "pip-player-popovers" => {
                let mut speed_pip = current_pip.clone();
                speed_pip.subtitles_enabled = false;
                let subs_pip = current_pip;
                demo_card(
                    "Picture-in-Picture speed & subtitles popovers",
                    "Playback speed presets (0.5×–2×) and Subtitles on/off + font size (Small / Medium / Large) rendered in Clear Liquid Glass.",
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .spacing(16.0)
                        .padding(Gaps::new(8.0, 0.0, 8.0, 0.0))
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .spacing(6.0)
                                .child(state_caption("PLAYBACK SPEED (1.25×)"))
                                .child(
                                    rect()
                                        .width(Size::fill())
                                        .height(Size::px(304.0))
                                        .corner_radius(CornerRadius::new_all(12.0))
                                        .child(
                                            PipPlayerSurface::new(speed_pip, None)
                                                .force_controls_visible(true)
                                                .initial_popover(PipPopover::Speed),
                                        ),
                                ),
                        )
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .spacing(6.0)
                                .child(state_caption("SUBTITLES + FONT SIZE"))
                                .child(
                                    rect()
                                        .width(Size::fill())
                                        .height(Size::px(304.0))
                                        .corner_radius(CornerRadius::new_all(12.0))
                                        .child(
                                            PipPlayerSurface::new(subs_pip, None)
                                                .force_controls_visible(true)
                                                .initial_popover(PipPopover::Subtitles),
                                        ),
                                ),
                        ),
                )
            }
            "pip-player-livestream" => demo_card(
                "Picture-in-Picture live stream",
                "Live streams omit the scrubber and ±5 s seek buttons and display a crisp LIVE badge in the glass dock.",
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(12.0, 0.0, 12.0, 0.0))
                    .main_align(Alignment::center())
                    .cross_align(Alignment::center())
                    .child(
                        rect()
                            .width(Size::px(540.0))
                            .height(Size::px(304.0))
                            .corner_radius(CornerRadius::new_all(12.0))
                            .shadow(Shadow::new().y(14.0).blur(32.0).color(Color::from_argb(110, 0, 0, 0)))
                            .child(PipPlayerSurface::new(current_pip, None).force_controls_visible(true)),
                    ),
            ),
            "pip-hover-toggle" => demo_card(
                "Video hover Picture-in-Picture toggle (videos ≥ 45 s)",
                "Anchored to the right-edge middle of eligible videos; rests as a compact Liquid Glass badge and expands on hover to show its label.",
                rect()
                    .width(Size::fill())
                    .spacing(12.0)
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .spacing(16.0)
                            .child(
                                rect()
                                    .width(Size::flex(1.0))
                                    .spacing(6.0)
                                    .child(state_caption("RESTING OVER DARK VIDEO"))
                                    .child(
                                        rect()
                                            .width(Size::px(580.0))
                                            .height(Size::px(184.0))
                                            .corner_radius(CornerRadius::new_all(10.0))
                                            .overflow(Overflow::Clip)
                                            .background(
                                                LinearGradient::new()
                                                    .angle(140.0)
                                                    .stop((Color::from_rgb(20, 30, 52), 0.0))
                                                    .stop((Color::from_rgb(70, 48, 96), 55.0))
                                                    .stop((Color::from_rgb(172, 102, 70), 100.0)),
                                            )
                                            .child(PipVideoToggle {
                                                tab_id: DOCS,
                                                video_ref: 1,
                                                video: (0.0, 0.0, 580.0, 184.0),
                                                hovered: toggle_compact_hovered,
                                                force_expanded: false,
                                            }),
                                    ),
                            )
                            .child(
                                rect()
                                    .width(Size::flex(1.0))
                                    .spacing(6.0)
                                    .child(state_caption("HOVERED EXPANDED PILL"))
                                    .child(
                                        rect()
                                            .width(Size::px(580.0))
                                            .height(Size::px(184.0))
                                            .corner_radius(CornerRadius::new_all(10.0))
                                            .overflow(Overflow::Clip)
                                            .background(
                                                LinearGradient::new()
                                                    .angle(140.0)
                                                    .stop((Color::from_rgb(20, 30, 52), 0.0))
                                                    .stop((Color::from_rgb(70, 48, 96), 55.0))
                                                    .stop((Color::from_rgb(172, 102, 70), 100.0)),
                                            )
                                            .child(PipVideoToggle {
                                                tab_id: DOCS,
                                                video_ref: 1,
                                                video: (0.0, 0.0, 580.0, 184.0),
                                                hovered: toggle_expanded_hovered,
                                                force_expanded: true,
                                            }),
                                    ),
                            ),
                    )
                    .child(state_caption(
                        "HOVERED OVER LIGHT VIDEO (GLASS, ICON AND LABEL FOLLOW THE VIDEO, NOT THE THEME)",
                    ))
                    .child(
                        rect()
                            .width(Size::px(580.0))
                            .height(Size::px(120.0))
                            .corner_radius(CornerRadius::new_all(10.0))
                            .overflow(Overflow::Clip)
                            .background(
                                LinearGradient::new()
                                    .angle(140.0)
                                    .stop((Color::from_rgb(214, 226, 240), 0.0))
                                    .stop((Color::from_rgb(246, 240, 228), 100.0)),
                            )
                            .child(PipVideoToggle {
                                tab_id: DOCS,
                                video_ref: 1,
                                video: (0.0, 0.0, 580.0, 120.0),
                                hovered: toggle_expanded_hovered,
                                force_expanded: true,
                            }),
                    )
                    .child(state_caption(
                        "BROWSER WINDOW WITH ADDRESS BAR PIP BUTTON + VIDEO HOVER TOGGLE",
                    ))
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::px(330.0))
                            .corner_radius(CornerRadius::new_all(theme.radii.dock))
                            .overflow(Overflow::Clip)
                            .border(
                                Border::new()
                                    .width(1.0)
                                    .alignment(BorderAlignment::Inner)
                                    .fill(theme.color(ThemeRole::BorderSubtle)),
                            )
                            .child(
                                WindowShell::new(location, location_a11y_id, PageArea::new(PaneMode::Placeholder))
                                    .interactive_window_controls(false),
                            ),
                    ),
            ),
            "drm-bars" => demo_card(
                "DRM & Widevine Notification Bars",
                "Tab-level Liquid Glass notification bars for CDM installation, DRM disabled, and CDM crash recovery (never showing a 'Playing DRM content' doorhanger).",
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new_all(14.0))
                    .corner_radius(CornerRadius::new_all(theme.radii.dock))
                    .background(theme.color(ThemeRole::Surface))
                    .spacing(12.0)
                    .child(
                        label()
                            .text("INSTALLING COMPONENTS")
                            .font_size(11.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::TextMuted)),
                    )
                    .child(crate::ui::page::DrmNotificationBar::with_preview(
                        zendia_browser_core::drm::DrmBarKind::Installing,
                    ))
                    .child(
                        label()
                            .text("DRM DISABLED")
                            .font_size(11.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::TextMuted)),
                    )
                    .child(crate::ui::page::DrmNotificationBar::with_preview(
                        zendia_browser_core::drm::DrmBarKind::EnableDrm,
                    ))
                    .child(
                        label()
                            .text("WIDEVINE CDM CRASHED")
                            .font_size(11.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::TextMuted)),
                    )
                    .child(crate::ui::page::DrmNotificationBar::with_preview(
                        zendia_browser_core::drm::DrmBarKind::Crashed {
                            version: "4.10.3112.0".to_string(),
                        },
                    )),
            ),
            "widevine-module" => demo_card(
                "Widevine CDM Settings",
                "Settings → Extensions card for Widevine Content Decryption Module provided by Google Inc. (version, last updated, activation, automatic updates, Check for updates).",
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new_all(16.0))
                    .corner_radius(CornerRadius::new_all(theme.radii.dock))
                    .background(theme.color(ThemeRole::Surface))
                    .child(crate::ui::settings::extensions_and_services::WidevineSection),
            ),
            _ => rect().into_element(),
        }
    }
}

#[derive(Clone, PartialEq)]
struct ReducedMotionFrame {
    location: State<String>,
    location_a11y_id: AccessibilityId,
    border: Color,
    radius: f32,
}

impl Component for ReducedMotionFrame {
    fn render(&self) -> impl IntoElement {
        let _reduced = use_provide_glass_appearance(|| GlassAppearance {
            reduce_motion: true,
            ..GlassAppearance::default()
        });
        rect()
            .width(Size::fill())
            .height(Size::px(560.0))
            .corner_radius(CornerRadius::new_all(self.radius))
            .overflow(Overflow::Clip)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(self.border),
            )
            .child(
                WindowShell::new(
                    self.location,
                    self.location_a11y_id,
                    PageArea::new(PaneMode::Placeholder),
                )
                .interactive_window_controls(false),
            )
    }
}
