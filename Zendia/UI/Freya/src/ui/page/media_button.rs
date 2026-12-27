// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The download button over videos, inside the video's top right corner. It appears whole, then settles softly through
//! glass presence (never ancestor opacity, which breaks backdrop refraction) so it does not distract from the picture,
//! and comes back whole while pointed at or while its quality menu is open. It names the best quality the look-up
//! found ("Download video" with a crisp quality badge), lets one press download it at once, opens a Liquid Glass menu
//! of every video quality and audio format with dedicated icons and a gliding highlight, and collapses cleanly over
//! small players.

use std::time::Duration;

use crate::ui::core_view::use_core;
use crate::ui::downloads::icons::{video_pick_icon, video_quality_label_icon};
use crate::ui::kit::liquid::use_glass_linger;
use crate::ui::kit::{Icon, IconSize, SelectionPlate, Spinner, surface_glass, use_interactive_feedback};
use crate::ui::liquid_glass::content::{level_colour, try_use_ink};
use crate::ui::liquid_glass::{
    Corners, Emphasis, Glass, GlassIcon, GlassText, GlassTune, GlassVariant, use_glass_appearance, use_glass_tokens,
};
use crate::ui::theme::{CHROME_OVERLAY_LEVEL, POPUP_OVERLAY_LEVEL, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::format_bytes;
use zendia_browser_core::downloads::video::ButtonLookup;
use zendia_download_protocol::video::choices::Pick;

/// Lets a host (the gallery) open the button's quality dropdown menu by default.
#[derive(Clone, Copy, PartialEq)]
pub struct MediaButtonMenuHint(pub State<bool>);

/// Where the video is, in the page area's coordinates, and what the button knows about it.
#[derive(Clone, PartialEq)]
pub struct MediaButton {
    pub video: (f32, f32, f32, f32),
    /// The file's own label, when the video plays a file ("Download video · 720p").
    pub file_label: Option<String>,
    pub is_video: bool,
    pub protected: bool,
    pub page_dark: Option<bool>,
    /// The corner free of the page's own buttons: `top-right`, `top-left`, `bottom-right` or `bottom-left`.
    pub corner: String,
    /// The page area's width (a right corner is placed from the right so the wrapper never stretches across the video).
    pub area_width: f32,
    /// The page area's height (a bottom corner is placed from the bottom).
    pub area_height: f32,
    pub lookup: Option<ButtonLookup>,
    pub feedback: Option<String>,
    /// The pointer is on the button (it then shows whole, and stays while the page has lost the pointer).
    pub hovered: State<bool>,
    /// Shared open state for the quality dropdown menu so `PageArea` keeps the button mounted while the menu is open.
    pub menu_open: State<bool>,
    /// Gallery override to preview the quality dropdown already open.
    pub initial_menu_open: bool,
}

/// The glass of a button over a video. It flips light and dark with the picture behind it, so what is on it must take the
/// glass's own colours ([`GlassText`], [`GlassIcon`]): a page's or theme's colour says nothing about the video.
pub(super) fn over_video_glass() -> Glass {
    Glass::new()
        .corners(Corners::Capsule)
        .variant(GlassVariant::Default)
        .flips(true)
        .elevated(true)
        .pops_in(true)
        .clarity(0.70)
        .tune(GlassTune {
            blur: Some(6.0),
            saturate: Some(1.85),
            rim_shine: Some(0.55),
            ..GlassTune::default()
        })
}

const HEIGHT: f32 = 34.0;
const INSET: f32 = 12.0;
/// Settled glass presence over a playing video: stays genuine Liquid Glass without an offscreen opacity layer.
const REST_PRESENCE: f32 = 0.78;
/// Under this width the button is only its icon, menu chevron and close button.
const COMPACT_BELOW: f32 = 360.0;

const MENU_WIDTH: f32 = 248.0;
const MENU_RADIUS: f32 = 14.0;
const MENU_PAD: f32 = 6.0;
const MENU_ROW_HEIGHT: f32 = 30.0;
const MENU_ROW_GAP: f32 = 2.0;
const MENU_DIVIDER_BLOCK: f32 = 9.0;

/// Splits a file label like `"Download video · 720p"` into primary text and a quality badge.
fn split_label_and_quality(
    is_video: bool,
    protected: bool,
    feedback: Option<&str>,
    file_label: Option<&str>,
    lookup: Option<&ButtonLookup>,
) -> (String, Option<String>) {
    if protected {
        return ("Protected video · can't be saved".to_string(), None);
    }
    if let Some(f) = feedback {
        return (f.to_string(), None);
    }
    if let Some(l) = file_label {
        if let Some((head, tail)) = l.split_once(" · ") {
            return (head.to_string(), Some(tail.to_string()));
        }
        return (l.to_string(), None);
    }
    let what = if is_video { "Download video" } else { "Download sound" };
    let best = lookup.and_then(ButtonLookup::best_label).filter(|_| is_video);
    (what.to_string(), best)
}

fn is_audio_pick(pick: &Pick) -> bool {
    pick.id == "audio" || pick.extract_audio.is_some()
}

/// Subtle vibrancy wash for hovered/pressed controls standing directly on glass (never glass on glass).
fn vibrancy_wash(glass_is_light: bool, alpha: u8) -> Color {
    if glass_is_light {
        Color::from_argb(alpha, 0, 0, 0)
    } else {
        Color::from_argb(alpha, 255, 255, 255)
    }
}

impl Component for MediaButton {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let mut menu_open = self.menu_open;
        let mut last_initial = use_state(|| false);
        if *last_initial.peek() != self.initial_menu_open {
            last_initial.set(self.initial_menu_open);
            menu_open.set_if_modified(self.initial_menu_open);
        }
        let mut pill_area = use_state(|| (0.0f32, 0.0f32, 0.0f32, 0.0f32));
        let mut menu_area = use_state(|| (0.0f32, 0.0f32, 0.0f32, 0.0f32));

        let is_menu_open = *menu_open.read();
        let whole = *self.hovered.read() || is_menu_open;
        let show_menu_mounted = use_glass_linger(is_menu_open);

        // Appears whole, settles softly via glass presence; comes back whole while pointed at or while the menu is open.
        let presence_anim = use_animation_with_dependencies(&whole, move |conf, w| {
            conf.on_creation(if *w { OnCreation::Finish } else { OnCreation::Run });
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *w { (REST_PRESENCE, 1.0) } else { (1.0, REST_PRESENCE) };
            let duration = if reduce_motion {
                Duration::from_millis(1)
            } else {
                motion::FLOAT_IN
            };
            AnimNum::new(from, to)
                .duration(duration)
                .function(Function::Cubic)
                .ease(Ease::Out)
        });
        let presence_t = presence_anim.get().value().clamp(REST_PRESENCE, 1.0);

        let (vx, vy, vw, vh) = self.video;
        let at_bottom = self.corner.starts_with("bottom");
        let at_left = self.corner.ends_with("left");
        let compact = vw < COMPACT_BELOW;
        let mut hovered = self.hovered;

        let (primary_text, quality_badge) = split_label_and_quality(
            self.is_video,
            self.protected,
            self.feedback.as_deref(),
            self.file_label.as_deref(),
            self.lookup.as_ref(),
        );
        let looking = matches!(self.lookup, Some(ButtonLookup::Looking { .. }))
            && self.file_label.is_none()
            && !self.protected
            && self.feedback.is_none();
        let confirmed = self.feedback.is_some() && !self.protected;
        let picks = match &self.lookup {
            Some(ButtonLookup::Ready { picks, .. }) if self.file_label.is_none() && !self.protected => picks.clone(),
            _ => Vec::new(),
        };
        let has_menu = !picks.is_empty();
        if !has_menu && *menu_open.peek() {
            menu_open.set_if_modified(false);
        }

        let pill = rect()
            .on_sized(move |e: Event<SizedEventData>| {
                pill_area.set_if_modified((e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height()));
            })
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .child(
                over_video_glass()
                    .presence(presence_t)
                    .rests_at(REST_PRESENCE)
                    .child(PillContents {
                        primary_text,
                        quality_badge,
                        compact,
                        protected: self.protected,
                        looking,
                        confirmed,
                        has_menu,
                        menu_open,
                        hovered,
                    }),
            );

        let menu = (show_menu_mounted && has_menu).then(|| {
            let picks_for_menu = picks.clone();
            let core_for_menu = core.clone();
            rect()
                .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
                .interactive(if is_menu_open {
                    Interactive::Yes
                } else {
                    Interactive::No
                })
                .on_sized(move |e: Event<SizedEventData>| {
                    menu_area.set_if_modified((e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height()));
                })
                .on_pointer_over(move |_| hovered.set_if_modified(true))
                .child(
                    surface_glass(MENU_RADIUS)
                        .shown(is_menu_open)
                        .width(Size::px(MENU_WIDTH))
                        .child(QualityMenuBody {
                            picks: picks_for_menu,
                            menu_open,
                            hovered,
                            on_pick: EventHandler::new(move |pick_id: String| {
                                core_for_menu.invoke_or_log(Command::DownloadVideoButtonPick { pick: pick_id });
                            }),
                        }),
                )
        });

        let position = match (at_left, at_bottom) {
            (true, true) => Position::new_absolute()
                .left(vx + INSET)
                .bottom((self.area_height - (vy + vh) + INSET).max(0.0)),
            (false, true) => Position::new_absolute()
                .right((self.area_width - (vx + vw) + INSET).max(0.0))
                .bottom((self.area_height - (vy + vh) + INSET).max(0.0)),
            (true, false) => Position::new_absolute().left(vx + INSET).top(vy + INSET),
            (false, false) => Position::new_absolute()
                .right((self.area_width - (vx + vw) + INSET).max(0.0))
                .top(vy + INSET),
        };
        let align = if at_left { Alignment::Start } else { Alignment::End };
        let mut stack = rect()
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| hovered.set_if_modified(false))
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if *menu_open.peek() && e.key == Key::Named(NamedKey::Escape) {
                    menu_open.set(false);
                }
            })
            .on_global_pointer_down(move |e: Event<PointerEventData>| {
                if !*menu_open.peek() {
                    return;
                }
                let at = (e.global_location().x as f32, e.global_location().y as f32);
                let inside = |(x, y, w, h): (f32, f32, f32, f32)| {
                    w > 0.0 && h > 0.0 && (x..=x + w).contains(&at.0) && (y..=y + h).contains(&at.1)
                };
                if !inside(*pill_area.peek()) && !inside(*menu_area.peek()) {
                    menu_open.set_if_modified(false);
                    hovered.set_if_modified(false);
                }
            })
            .spacing(6.0)
            .cross_align(align.clone());
        stack = if at_bottom {
            stack.maybe_child(menu).child(pill)
        } else {
            stack.child(pill).maybe_child(menu)
        };

        rect()
            .layer(Layer::OverlayLevel(CHROME_OVERLAY_LEVEL))
            .position(position)
            .max_width(Size::px((vw - 2.0 * INSET).max(0.0)))
            .cross_align(align)
            .child(stack)
    }
}

/// Inner content of the adaptive Liquid Glass capsule, reading the glass's live flipped tokens and ink.
#[derive(Clone, PartialEq)]
struct PillContents {
    primary_text: String,
    quality_badge: Option<String>,
    compact: bool,
    protected: bool,
    looking: bool,
    confirmed: bool,
    has_menu: bool,
    menu_open: State<bool>,
    hovered: State<bool>,
}

impl Component for PillContents {
    fn render(&self) -> impl IntoElement {
        let tokens = use_glass_tokens();
        let ink = try_use_ink();
        let glass_is_light = tokens.is_light();
        let divider_rgb = level_colour(Emphasis::Tertiary, &tokens, ink);
        let divider_color = Color::from_argb(
            44,
            divider_rgb.r.round() as u8,
            divider_rgb.g.round() as u8,
            divider_rgb.b.round() as u8,
        );
        let divider = || {
            rect()
                .width(Size::px(1.0))
                .height(Size::px(16.0))
                .background(divider_color)
                .into_element()
        };

        let mut row = rect()
            .height(Size::px(HEIGHT))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .child(PillMainAction {
                primary_text: self.primary_text.clone(),
                quality_badge: self.quality_badge.clone(),
                compact: self.compact,
                protected: self.protected,
                looking: self.looking,
                confirmed: self.confirmed,
                glass_is_light,
            });

        if self.has_menu {
            row = row.child(divider()).child(PillMenuToggle {
                menu_open: self.menu_open,
                glass_is_light,
            });
        }

        row.child(divider()).child(PillDismissAction {
            hovered: self.hovered,
            menu_open: self.menu_open,
            glass_is_light,
        })
    }
}

/// Primary download segment inside the capsule.
#[derive(Clone, PartialEq)]
struct PillMainAction {
    primary_text: String,
    quality_badge: Option<String>,
    compact: bool,
    protected: bool,
    looking: bool,
    confirmed: bool,
    glass_is_light: bool,
}

impl Component for PillMainAction {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let tokens = use_glass_tokens();
        let ink = try_use_ink();
        let enabled = !self.protected;
        let feedback = use_interactive_feedback(enabled);
        let bg = feedback.background(
            Color::TRANSPARENT,
            vibrancy_wash(self.glass_is_light, 24),
            vibrancy_wash(self.glass_is_light, 42),
        );
        let primary_rgb = level_colour(Emphasis::Primary, &tokens, ink);
        let spinner_color = Color::from_rgb(
            primary_rgb.r.round() as u8,
            primary_rgb.g.round() as u8,
            primary_rgb.b.round() as u8,
        );
        let badge_bg = vibrancy_wash(self.glass_is_light, if self.glass_is_light { 20 } else { 30 });
        let protected = self.protected;
        let a11y_label = match &self.quality_badge {
            Some(q) => format!("{} · {q}", self.primary_text),
            None => self.primary_text.clone(),
        };

        let leading: Element = if self.protected {
            GlassIcon::new("lock")
                .size(IconSize::Regular)
                .emphasis(Emphasis::Secondary)
                .into_element()
        } else if self.confirmed {
            GlassIcon::new("check")
                .size(IconSize::Regular)
                .emphasis(Emphasis::Primary)
                .into_element()
        } else {
            GlassIcon::new("downloads")
                .size(IconSize::Regular)
                .emphasis(Emphasis::Primary)
                .into_element()
        };

        let badge = (!self.compact)
            .then_some(self.quality_badge.as_ref())
            .flatten()
            .map(|q| {
                rect()
                    .height(Size::px(22.0))
                    .padding(Gaps::new(0.0, 7.0, 0.0, 6.0))
                    .corner_radius(CornerRadius::new_all(11.0))
                    .background(badge_bg)
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(4.0)
                    .child(GlassIcon::new(video_quality_label_icon(q)).size(IconSize::Regular))
                    .child(GlassText::new(q.clone(), 11.5).weight(700))
                    .into_element()
            });

        let spinner = (!self.compact && self.looking && self.quality_badge.is_none())
            .then(|| Spinner::new(12.0, spinner_color).into_element());

        let pad_left = 12.0;
        let pad_right = if self.compact { 10.0 } else { 11.0 };

        rect()
            .height(Size::fill())
            .padding(Gaps::new(0.0, pad_right, 0.0, pad_left))
            .corner_radius(CornerRadius::new(HEIGHT / 2.0, 0.0, 0.0, HEIGHT / 2.0))
            .background(bg)
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(7.0)
            .cursor(if protected {
                CursorIcon::Default
            } else {
                CursorIcon::Pointer
            })
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(a11y_label)
            .a11y_focusable(enabled)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_pointer_down(feedback.on_pointer_down())
            .on_global_pointer_up(feedback.on_pointer_up())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                if !protected {
                    core.invoke_or_log(Command::DownloadVideoButton);
                }
            })
            .child(leading)
            .maybe_child((!self.compact).then(|| {
                GlassText::new(self.primary_text.clone(), 12.5)
                    .weight(600)
                    .into_element()
            }))
            .maybe_child(badge)
            .maybe_child(spinner)
    }
}

/// Quality dropdown trigger segment inside the capsule, rotating its chevron smoothly when open.
#[derive(Clone, PartialEq)]
struct PillMenuToggle {
    menu_open: State<bool>,
    glass_is_light: bool,
}

impl Component for PillMenuToggle {
    fn render(&self) -> impl IntoElement {
        let reduce_motion = use_glass_appearance().reduce_motion;
        let feedback = use_interactive_feedback(true);
        let mut menu_open = self.menu_open;
        let is_open = *menu_open.read();
        let rotate_anim = use_animation_with_dependencies(&is_open, move |conf, open| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *open { (0.0, 180.0) } else { (180.0, 0.0) };
            let duration = if reduce_motion {
                Duration::from_millis(1)
            } else {
                motion::PICKER_CURSOR
            };
            AnimNum::new(from, to)
                .duration(duration)
                .function(Function::Cubic)
                .ease(Ease::Out)
        });
        let rest_bg = if is_open {
            vibrancy_wash(self.glass_is_light, 28)
        } else {
            Color::TRANSPARENT
        };
        let bg = feedback.background(
            rest_bg,
            vibrancy_wash(self.glass_is_light, 28),
            vibrancy_wash(self.glass_is_light, 44),
        );

        rect()
            .width(Size::px(30.0))
            .height(Size::fill())
            .background(bg)
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .cursor(CursorIcon::Pointer)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("Every quality")
            .a11y_focusable(true)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_pointer_down(feedback.on_pointer_down())
            .on_global_pointer_up(feedback.on_pointer_up())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                let open = *menu_open.peek();
                menu_open.set(!open);
            })
            .child(
                rect().rotate(rotate_anim.get().value()).child(
                    GlassIcon::new("chevron-down")
                        .size(IconSize::Regular)
                        .emphasis(if is_open {
                            Emphasis::Primary
                        } else {
                            Emphasis::Secondary
                        }),
                ),
            )
    }
}

/// Dismiss segment on the trailing edge of the capsule.
#[derive(Clone, PartialEq)]
struct PillDismissAction {
    hovered: State<bool>,
    menu_open: State<bool>,
    glass_is_light: bool,
}

impl Component for PillDismissAction {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let feedback = use_interactive_feedback(true);
        let mut hovered = self.hovered;
        let mut menu_open = self.menu_open;
        let bg = feedback.background(
            Color::TRANSPARENT,
            vibrancy_wash(self.glass_is_light, 24),
            vibrancy_wash(self.glass_is_light, 42),
        );

        rect()
            .width(Size::px(32.0))
            .height(Size::fill())
            .padding(Gaps::new(0.0, 2.0, 0.0, 0.0))
            .corner_radius(CornerRadius::new(0.0, HEIGHT / 2.0, HEIGHT / 2.0, 0.0))
            .background(bg)
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .cursor(CursorIcon::Pointer)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("Hide on this video")
            .a11y_focusable(true)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_pointer_down(feedback.on_pointer_down())
            .on_global_pointer_up(feedback.on_pointer_up())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                hovered.set(false);
                menu_open.set(false);
                core.invoke_or_log(Command::DownloadVideoButtonHide);
            })
            .child(
                GlassIcon::new("close")
                    .size(IconSize::Regular)
                    .emphasis(Emphasis::Secondary),
            )
    }
}

/// Liquid Glass quality & format menu with dedicated video quality and audio format icons and a gliding highlight.
#[derive(Clone, PartialEq)]
struct QualityMenuBody {
    picks: Vec<Pick>,
    menu_open: State<bool>,
    hovered: State<bool>,
    on_pick: EventHandler<String>,
}

impl Component for QualityMenuBody {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut hovered_index = use_state(|| None::<usize>);

        let fg = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let divider_color = theme.color(ThemeRole::BorderSubtle);
        let hover_plate = theme.color(ThemeRole::Hover);

        let video_picks: Vec<&Pick> = self.picks.iter().filter(|p| !is_audio_pick(p)).collect();
        let audio_picks: Vec<&Pick> = self.picks.iter().filter(|p| is_audio_pick(p)).collect();
        let has_both_groups = !video_picks.is_empty() && !audio_picks.is_empty();

        // Compute exact row y-offsets for the gliding SelectionPlate.
        let mut y_cursor = 0.0f32;
        let mut row_tops: Vec<f32> = Vec::with_capacity(self.picks.len() + 1);
        let mut rows: Vec<Element> = Vec::new();
        let mut row_idx = 0usize;

        let push_pick =
            |p: &Pick, y_cursor: &mut f32, row_tops: &mut Vec<f32>, rows: &mut Vec<Element>, row_idx: &mut usize| {
                let idx = *row_idx;
                *row_idx += 1;
                row_tops.push(*y_cursor);
                *y_cursor += MENU_ROW_HEIGHT + MENU_ROW_GAP;

                let id = p.id.clone();
                let size = p.estimate.map(format_bytes).unwrap_or_default();
                let icon_name = video_pick_icon(&p.id);
                let is_best = p.id == "best";
                let on_pick = self.on_pick.clone();
                let mut menu_open = self.menu_open;
                let mut hovered = self.hovered;
                let mut hovered_index = hovered_index;

                rows.push(
                    rect()
                        .key(format!("pick-{id}"))
                        .width(Size::fill())
                        .height(Size::px(MENU_ROW_HEIGHT))
                        .padding(Gaps::new(0.0, 9.0, 0.0, 9.0))
                        .corner_radius(CornerRadius::new_all(MENU_RADIUS - MENU_PAD))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(9.0)
                        .cursor(CursorIcon::Pointer)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt(if size.is_empty() {
                            p.label.clone()
                        } else {
                            format!("{} ({size})", p.label)
                        })
                        .on_pointer_over(move |_| hovered_index.set_if_modified(Some(idx)))
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            menu_open.set(false);
                            hovered.set_if_modified(false);
                            on_pick.call(id.clone());
                        })
                        .child(
                            Icon::new(icon_name)
                                .size(IconSize::Regular)
                                .on_glass(true)
                                .color(if is_best { fg } else { muted }),
                        )
                        .child(
                            label()
                                .width(Size::flex(1.0))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .font_size(12.5)
                                .font_weight(if is_best {
                                    FontWeight::SEMI_BOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .color(fg)
                                .text(p.label.clone()),
                        )
                        .maybe_child(
                            (!size.is_empty()).then(|| label().font_size(11.5).color(muted).text(size).into_element()),
                        )
                        .into_element(),
                );
            };

        for p in &video_picks {
            push_pick(p, &mut y_cursor, &mut row_tops, &mut rows, &mut row_idx);
        }

        if has_both_groups {
            rows.push(
                rect()
                    .width(Size::fill())
                    .height(Size::px(MENU_DIVIDER_BLOCK))
                    .padding(Gaps::new(4.0, 6.0, 4.0, 6.0))
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::px(1.0))
                            .background(divider_color),
                    )
                    .into_element(),
            );
            y_cursor += MENU_DIVIDER_BLOCK + MENU_ROW_GAP;
        }

        for p in &audio_picks {
            push_pick(p, &mut y_cursor, &mut row_tops, &mut rows, &mut row_idx);
        }

        if !rows.is_empty() {
            rows.push(
                rect()
                    .width(Size::fill())
                    .height(Size::px(MENU_DIVIDER_BLOCK))
                    .padding(Gaps::new(4.0, 6.0, 4.0, 6.0))
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::px(1.0))
                            .background(divider_color),
                    )
                    .into_element(),
            );
            y_cursor += MENU_DIVIDER_BLOCK + MENU_ROW_GAP;
        }

        let all_idx = row_idx;
        row_tops.push(y_cursor);
        let on_all = self.on_pick.clone();
        let mut menu_open = self.menu_open;
        let mut hovered = self.hovered;
        let mut hovered_all = hovered_index;
        rows.push(
            rect()
                .key("pick-all")
                .width(Size::fill())
                .height(Size::px(MENU_ROW_HEIGHT))
                .padding(Gaps::new(0.0, 9.0, 0.0, 9.0))
                .corner_radius(CornerRadius::new_all(MENU_RADIUS - MENU_PAD))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(9.0)
                .cursor(CursorIcon::Pointer)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt("All qualities and subtitles…")
                .on_pointer_over(move |_| hovered_all.set_if_modified(Some(all_idx)))
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    menu_open.set(false);
                    hovered.set_if_modified(false);
                    on_all.call("all".into());
                })
                .child(Icon::new("sliders").size(IconSize::Regular).on_glass(true).color(muted))
                .child(
                    label()
                        .width(Size::flex(1.0))
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .font_size(12.5)
                        .font_weight(FontWeight::MEDIUM)
                        .color(fg)
                        .text("All qualities and subtitles…"),
                )
                .into_element(),
        );

        let plate_target = hovered_index
            .read()
            .and_then(|idx| row_tops.get(idx).copied())
            .map(|top| (top, MENU_ROW_HEIGHT));

        let plate = SelectionPlate::new(plate_target, hover_plate)
            .corner_radius(MENU_RADIUS - MENU_PAD)
            .key("media-quality-plate");

        rect()
            .width(Size::fill())
            .padding(Gaps::new_all(MENU_PAD))
            .on_pointer_out(move |_| hovered_index.set_if_modified(None))
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(MENU_ROW_GAP)
                    .child(plate)
                    .children(rows),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_label_extracts_quality_badge() {
        assert_eq!(
            split_label_and_quality(true, false, None, Some("Download video · 720p"), None),
            ("Download video".into(), Some("720p".into()))
        );
        assert_eq!(
            split_label_and_quality(true, true, None, None, None),
            ("Protected video · can't be saved".into(), None)
        );
        assert_eq!(
            split_label_and_quality(true, false, Some("Added · 4K"), None, None),
            ("Added · 4K".into(), None)
        );
        let lookup = ButtonLookup::Ready {
            page: "https://example.com".into(),
            resolved_url: None,
            referer: None,
            title: None,
            picks: Vec::new(),
            best: Some("4K".into()),
        };
        assert_eq!(
            split_label_and_quality(true, false, None, None, Some(&lookup)),
            ("Download video".into(), Some("4K".into()))
        );
        assert_eq!(
            split_label_and_quality(false, false, None, None, Some(&lookup)),
            ("Download sound".into(), None)
        );
    }
}
