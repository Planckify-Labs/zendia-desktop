/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`StartupStage`]: the profiles as the discs of Zendia's logo, as the Windows setup has it. The one that Enter opens
//! hangs over the bowl, and the bowl has its colour. Whichever is pressed goes there, sinks in, and opens.

use super::mark::{ProfileMark, mark_color, use_gliding_colour};
use super::panel::{EditButton, ProfilesPage};
use super::{ProfileAsk, ProfileAsker, ask_at_startup_tile};
use crate::ui::kit::focus_trap::focus_ring_border;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::tile::{CONTROL_TILE_HEIGHT, Plate, detail_color, plate_color};
use crate::ui::kit::{Icon, IconSize, use_interactive_feedback};
use crate::ui::liquid_glass::bowl::{BOWL, Bowl, DISC};
use crate::ui::liquid_glass::glass::Visual;
use crate::ui::liquid_glass::motion::SpringSpec;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::liquid_glass::{Corners, use_glass_appearance};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::profiles::{ProfileManagerState, ProfileSummary};

/// How wide the stage is.
pub const STAGE_WIDTH: f32 = 412.0;
/// Px in one of the logo's units.
const SCALE: f32 = 0.36;
const DISC_SIZE: f32 = 2.0 * DISC * SCALE;
/// How far the disc hangs over the bowl's rim, and how far it sinks under that, in the logo's units.
const HANGS: f32 = 215.0;
const SINKS: f32 = 104.0;
const RIM: f32 = HANGS * SCALE + DISC_SIZE / 2.0;
const LOGO_HEIGHT: f32 = RIM + BOWL * SCALE + 16.0;
/// How far under the logo the bowl's shadow may reach.
const UNDER_LOGO: f32 = 30.0;
const NAME_HEIGHT: f32 = 34.0;
const DETAIL_HEIGHT: f32 = 20.0;
const PER_ROW: usize = 6;
const CELL_HEIGHT: f32 = 86.0;
const CELL_MARK: f32 = 44.0;
const ROW_GAP: f32 = 4.0;
const GAP: f32 = 16.0;

/// The glass over the disc and all that is in it: Freya draws what is deeper inside later.
pub(super) const OVER_DISC: i16 = 32;
/// How far the pointer moves before it chooses, px. The window may open under a pointer that rests.
const MOVED: f64 = 3.0;

/// How long a disc takes into the bowl before its profile opens.
const SINKING: Duration = Duration::from_millis(420);
const SINK: SpringSpec = SpringSpec::new(0.44, 0.12);

/// How tall the stage is for `profiles`.
pub fn stage_height(profiles: usize) -> f32 {
    let rows = (profiles + 1).div_ceil(PER_ROW) as f32;
    let ask = if profiles > 1 { GAP + CONTROL_TILE_HEIGHT } else { 0.0 };
    LOGO_HEIGHT + NAME_HEIGHT + DETAIL_HEIGHT + GAP + rows * CELL_HEIGHT + (rows - 1.0) * ROW_GAP + ask
}

/// Which place `key` goes to from `at`, of `places` in rows.
fn neighbour(at: usize, places: usize, key: &Key) -> Option<usize> {
    let step: isize = match key {
        Key::Named(NamedKey::ArrowRight) => 1,
        Key::Named(NamedKey::ArrowLeft) => -1,
        Key::Named(NamedKey::ArrowDown) => PER_ROW as isize,
        Key::Named(NamedKey::ArrowUp) => -(PER_ROW as isize),
        Key::Character(c) => match c.as_str() {
            "l" => 1,
            "h" => -1,
            "j" => PER_ROW as isize,
            "k" => -(PER_ROW as isize),
            _ => return None,
        },
        _ => return None,
    };
    let next = at as isize + step;
    // Down from above a shorter row ends on the last one.
    let last = places as isize - 1;
    let stays = next < 0 || (next > last && at / PER_ROW == last as usize / PER_ROW);
    Some(if stays { at } else { next.min(last) as usize })
}

#[derive(Clone, PartialEq)]
pub struct StartupStage {
    pub state: ProfileManagerState,
    pub page: State<ProfilesPage>,
    pub ask: ProfileAsker,
}

impl Component for StartupStage {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let still = use_glass_appearance().reduce_motion;
        let mut page = self.page;
        let profiles = &self.state.profiles;
        // The place after the last profile is a new one's.
        let places = profiles.len() + 1;
        let mut at = use_state(|| profiles.iter().position(|profile| profile.is_default).unwrap_or(0));
        let mut opening = use_state(|| false);
        // After Tab, Enter is for what has the focus.
        let mut tabbed = use_state(|| false);
        let mut rested = use_state(|| None::<CursorPoint>);
        let mut sunk = use_spring_spec(0.0, SINK);
        let now = (*at.read()).min(places - 1);
        let chosen = profiles.get(now).cloned();

        let choose = {
            let (ask, profiles) = (self.ask.clone(), profiles.clone());
            EventHandler::new(move |index: usize| {
                if *opening.peek() {
                    return;
                }
                at.set_if_modified(index);
                let Some(profile) = profiles.get(index) else {
                    page.set(ProfilesPage::Naming);
                    return;
                };
                let (ask, wish) = (ask.clone(), ProfileAsk::Open(profile.id.clone()));
                opening.set(true);
                if !still {
                    sunk.set(1.0, false, None);
                }
                spawn(async move {
                    if !still {
                        timer(SINKING).await;
                    }
                    if ask.call(wish).is_err() {
                        opening.set(false);
                        sunk.set(0.0, false, None);
                    }
                });
            })
        };

        let several = self.state.are_several();
        let (name, detail) = match &chosen {
            None => (
                "New profile".to_string(),
                "Its own spaces, logins, extensions and settings".to_string(),
            ),
            Some(profile) => {
                let detail = match (*opening.read(), profile.in_use, profile.is_default && several) {
                    (true, ..) => "Opening",
                    (_, true, true) => "Open · Default",
                    (_, true, false) => "Open",
                    (_, false, true) => "Default",
                    (_, false, false) => "",
                };
                (profile.name.clone(), detail.to_string())
            }
        };
        let edit = chosen.as_ref().filter(|_| !*opening.read()).map(|profile| {
            let id = profile.id.clone();
            EditButton {
                name: profile.name.clone(),
                on_press: EventHandler::new(move |_| page.set(ProfilesPage::Edit(id.clone()))),
            }
        });
        let title = rect()
            .width(Size::fill())
            .height(Size::px(NAME_HEIGHT))
            .direction(Direction::Horizontal)
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .spacing(4.0)
            // As wide as the pencil, for the name to stay in the middle.
            .child(rect().width(Size::px(32.0)))
            .child(
                label()
                    .a11y_role(AccessibilityRole::Status)
                    .text(name)
                    .max_width(Size::px(STAGE_WIDTH - 80.0))
                    .font_size(26.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(theme.color(ThemeRole::Text)),
            )
            .child(rect().width(Size::px(32.0)).maybe_child(edit));

        let on_logo = choose.clone();
        let logo = Logo {
            profile: chosen,
            sunk: sunk.value(),
            on_press: EventHandler::new(move |_| on_logo.call(now)),
        };
        let mut rows: Vec<Element> = Vec::new();
        for first in (0..places).step_by(PER_ROW) {
            let cells = (first..(first + PER_ROW).min(places)).map(|index| {
                let choose = choose.clone();
                StageCell {
                    profile: profiles.get(index).cloned(),
                    chosen: index == now,
                    on_point: EventHandler::new(move |point: CursorPoint| {
                        let first = *rested.peek();
                        let Some(first) = first else {
                            rested.set(Some(point));
                            return;
                        };
                        let moved = (point.x - first.x).hypot(point.y - first.y) > MOVED;
                        if moved && !*opening.peek() {
                            at.set_if_modified(index);
                        }
                    }),
                    on_press: EventHandler::new(move |_| choose.call(index)),
                    key: DiffKey::from(&index),
                }
                .into_element()
            });
            rows.push(
                rect()
                    .key(first)
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::center())
                    .children(cells)
                    .into_element(),
            );
        }

        rect()
            .width(Size::px(STAGE_WIDTH))
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                let pointed = *at.peek();
                if e.key == Key::Named(NamedKey::Tab) {
                    tabbed.set_if_modified(true);
                } else if let Some(next) = neighbour(pointed, places, &e.key) {
                    e.stop_propagation();
                    e.prevent_default();
                    tabbed.set_if_modified(false);
                    if !*opening.peek() {
                        at.set_if_modified(next);
                    }
                } else if e.key == Key::Named(NamedKey::Enter) && !*tabbed.peek() {
                    e.stop_propagation();
                    e.prevent_default();
                    choose.call(pointed);
                }
            })
            .child(logo)
            .child(title)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(DETAIL_HEIGHT))
                    .center()
                    .child(
                        label()
                            .text(detail)
                            .font_size(13.0)
                            .max_lines(1)
                            .color(detail_color(&theme)),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(GAP, 0.0, 0.0, 0.0))
                    .spacing(ROW_GAP)
                    .children(rows),
            )
            .maybe_child(several.then(|| {
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(GAP, 0.0, 0.0, 0.0))
                    .child(ask_at_startup_tile(&self.state, self.ask.clone()).width(Size::fill()))
            }))
    }
}

/// The logo's bowl in the middle of a box, its rim `rim` px under the top, in the colour `glass`.
pub(super) fn bowl_picture(glass: Color, rim: f32, scale: f32, tinted: f32) -> Fill {
    Fill::Callback(RenderCallback::new(move |ctx| {
        let (width, height, scale_factor) = (ctx.size.width, ctx.size.height, ctx.scale_factor);
        let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
            return;
        };
        let visual = Visual::of(canvas, width, height, scale_factor);
        let count = visual.enter(canvas);
        let bowl = Bowl {
            x: width / 2.0,
            y: rim,
            scale,
            axis: [0.0, 1.0],
            rounded: 0.0,
            life: 1.0,
            tint: [glass.r(), glass.g(), glass.b()].map(f32::from),
            tinted,
            over_desktop: true,
        };
        bowl.paint(canvas, (width, height), scale_factor as f32);
        canvas.restore_to_count(count);
    }))
}

/// The chosen profile's disc over the bowl, or in it. Pressing either opens it.
#[derive(Clone, PartialEq)]
struct Logo {
    /// None for a new one.
    profile: Option<ProfileSummary>,
    /// How far the disc is in the bowl, 0 to 1.
    sunk: f32,
    on_press: EventHandler<()>,
}

impl Component for Logo {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let glass = use_gliding_colour(match &self.profile {
            Some(profile) => mark_color(profile.look.colour),
            None => detail_color(&theme),
        });
        let sunk = self.sunk;
        let bowl = bowl_picture(glass, RIM, SCALE, 0.34 + 0.12 * sunk);

        let face = match &self.profile {
            Some(profile) => ProfileMark::of(profile).size(DISC_SIZE).into_element(),
            None => rect()
                .width(Size::px(DISC_SIZE))
                .height(Size::px(DISC_SIZE))
                .corner_radius(CornerRadius::new_all(DISC_SIZE / 2.0))
                .background(theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color())
                .center()
                .child(
                    Icon::new("add")
                        .size(IconSize::display(44))
                        .color(theme.color(ThemeRole::Text)),
                )
                .into_element(),
        };
        let on_press = self.on_press.clone();
        let disc = liquid.attach(
            rect()
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(match &self.profile {
                    Some(profile) => format!("Open {}", profile.name),
                    None => "New profile".to_string(),
                })
                .corner_radius(CornerRadius::new_all(DISC_SIZE / 2.0))
                .shadow(Shadow::new().y(11.0).blur(24.0).color(Color::from_argb(46, 0, 0, 0)))
                .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .child(face),
            Some(feedback),
        );
        let on_bowl = self.on_press.clone();
        rect()
            .width(Size::fill())
            .height(Size::px(LOGO_HEIGHT))
            .child(
                rect()
                    .position(
                        Position::new_absolute()
                            .left((STAGE_WIDTH - DISC_SIZE) / 2.0)
                            .top((HANGS + SINKS) * SCALE * sunk),
                    )
                    .cursor(CursorIcon::Pointer)
                    .child(disc),
            )
            .child(
                rect()
                    .position(Position::new_absolute().left(0.0).top(0.0))
                    .width(Size::px(STAGE_WIDTH))
                    .height(Size::px(LOGO_HEIGHT + UNDER_LOGO))
                    .interactive(Interactive::No)
                    .layer(Layer::Relative(OVER_DISC))
                    .background(bowl),
            )
            .child(
                rect()
                    .position(Position::new_absolute().left(STAGE_WIDTH / 2.0 - BOWL * SCALE).top(RIM))
                    .width(Size::px(2.0 * BOWL * SCALE))
                    .height(Size::px(BOWL * SCALE))
                    .layer(Layer::Relative(OVER_DISC))
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        on_bowl.call(());
                    }),
            )
    }
}

/// One of the profiles under the logo, or the way to a new one.
#[derive(Clone, PartialEq)]
struct StageCell {
    profile: Option<ProfileSummary>,
    chosen: bool,
    /// The pointer moved on it, to there in the window.
    on_point: EventHandler<CursorPoint>,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl Component for StageCell {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let text = theme.color(ThemeRole::Text);
        let name = match &self.profile {
            Some(profile) => profile.name.clone(),
            None => "New".to_string(),
        };
        let mark = match &self.profile {
            Some(profile) => ProfileMark::of(profile).size(CELL_MARK).into_element(),
            None => rect()
                .width(Size::px(CELL_MARK))
                .height(Size::px(CELL_MARK))
                .corner_radius(CornerRadius::new_all(CELL_MARK / 2.0))
                .background(theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color())
                .center()
                .child(Icon::new("add").size(IconSize::Large).color(text))
                .into_element(),
        };
        let rest = if self.chosen {
            plate_color(&theme, Plate::Open)
        } else {
            Color::TRANSPARENT
        };
        let hover = plate_color(&theme, if self.chosen { Plate::Open } else { Plate::Hover });
        let (on_point, on_press) = (self.on_point.clone(), self.on_press.clone());
        liquid.attach(
            rect()
                .child(liquid.lift(Corners::Fixed(20.0)))
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(match &self.profile {
                    Some(profile) => format!("Open {}", profile.name),
                    None => "New profile".to_string(),
                })
                .width(Size::px(STAGE_WIDTH / PER_ROW as f32))
                .height(Size::px(CELL_HEIGHT))
                .corner_radius(CornerRadius::new_all(20.0))
                .background(feedback.background(rest, hover, plate_color(&theme, Plate::Open)))
                .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
                .center()
                .spacing(7.0)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_move(move |e: Event<PointerEventData>| on_point.call(e.global_location()))
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .child(mark)
                .child(
                    label()
                        .text(name)
                        .max_width(Size::px(STAGE_WIDTH / PER_ROW as f32 - 6.0))
                        .font_size(12.5)
                        .font_weight(if self.chosen {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .color(text),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrows_and_letters_walk_the_rows() {
        let key = |c: &str| Key::Character(c.to_string());
        assert_eq!(neighbour(0, 3, &Key::Named(NamedKey::ArrowRight)), Some(1));
        assert_eq!(neighbour(2, 3, &key("l")), Some(2));
        assert_eq!(neighbour(0, 3, &key("h")), Some(0));
        assert_eq!(neighbour(1, 3, &key("j")), Some(1));
        // Six and two.
        assert_eq!(neighbour(4, 8, &key("j")), Some(7));
        assert_eq!(neighbour(7, 8, &key("k")), Some(1));
        assert_eq!(neighbour(5, 8, &key("l")), Some(6));
        assert_eq!(neighbour(1, 3, &key("x")), None);
    }
}
