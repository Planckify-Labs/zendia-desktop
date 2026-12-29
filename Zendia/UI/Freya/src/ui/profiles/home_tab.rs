/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`HomeTab`]: what an empty tab shows: the profile's avatar in the bowl of Zendia's logo, its eyes on the pointer, a
//! greeting, and a search field in whose place the address bar opens. Pressing the avatar opens the choice of it and of
//! the colour there.

use super::look_picker::{LookPart, LookPicker};
use super::mark::{Gaze, ProfileMark, mark_color, use_gliding_colour};
use super::naming::MarkButton;
use super::startup_stage::{OVER_DISC, bowl_picture};
use super::{ProfileAsk, ProfileAsker, ask_browser};
use crate::ui::chrome::address_bar::state::{FLOATING_BAR_RESULTS, FLOATING_BAR_ROW, try_use_address_bar_state};
use crate::ui::chrome::menus::AnchorRect;
use crate::ui::core_view::use_core;
use crate::ui::kit::focus_trap::focus_ring_border;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::reveal::Reveal;
use crate::ui::kit::tile::detail_color;
use crate::ui::kit::{Icon, IconSize, TILE_GAP, surface_glass, use_interactive_feedback};
use crate::ui::liquid_glass::bowl::{BOWL, DISC};
use crate::ui::liquid_glass::glass::GlassMaterial;
use crate::ui::liquid_glass::motion::SpringSpec;
use crate::ui::liquid_glass::spring::{EASE, Transition, use_spring_spec, use_transition};
use crate::ui::liquid_glass::{use_glass_appearance, use_glass_tokens};
use crate::ui::theme::{ThemeRole, use_theme};
use crate::ui::vim::use_vim_colour_warning;
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::address_bar::AddressBarFilter;
use zendia_browser_core::commands::Command;
use zendia_browser_core::history::current_unix_secs;
use zendia_browser_core::model::{BrowserModel, TabId};
use zendia_browser_core::privacy::local_utc_offset_secs;
use zendia_browser_core::profiles::ProfileSummary;

const WIDTH: f32 = 580.0;
/// The address bar's own height, for nothing to move when that opens in its place.
const FIELD_HEIGHT: f32 = FLOATING_BAR_ROW;
/// The choice of the avatar and the colour.
const CHOICE_WIDTH: f32 = 340.0;
/// The least there is above and under it: the avatar rises that far out of its bowl.
const MARGIN: f32 = 34.0;
/// Less room than this makes all of it smaller.
const FULL_SIZE_FROM: (f32, f32) = (460.0, 520.0);
/// In less height than this there is only the greeting and the field.
const MARK_FROM: f32 = 300.0;

/// How far the disc's middle is over the bowl's rim, in the logo's units: it rests so deep that all of its face is over
/// the glass, and comes from where it hangs in the logo.
const RESTS: f32 = 112.0;
const HANGS: f32 = 215.0;
const SINK: SpringSpec = SpringSpec::new(0.5, 0.1);
/// How far round the bowl its shadow may reach.
const SHADOW: f32 = 30.0;

/// The eyes look as far aside as they go at a pointer this far away.
const FAR: f32 = 220.0;
const LOOK_ROUND: SpringSpec = SpringSpec::new(0.28, 0.0);

/// The most room there must be over and under all of it while the address bar shows its results.
const BAR_MARGIN: f32 = 12.0;
/// The address bar isn't any use narrower than this.
const BAR_FROM: f32 = 420.0;
/// How all of it moves to the middle again when the address bar grows. It doesn't bounce: somebody types there.
const RECENTRE: SpringSpec = SpringSpec::new(0.36, 0.0);
/// How long the results stay fewer before it does so for them, for the bar not to move at every letter.
const SETTLED: Duration = Duration::from_millis(450);

/// Whether the empty tab `tab_id` (or the window without a tab) greets whoever opened it. A blank page a site opened
/// (`about:blank`) isn't one, and onboarding ends over the empty tab with a search field of its own.
pub fn shows_home_tab(model: &BrowserModel, tab_id: Option<TabId>) -> bool {
    !model.onboarding.active
        && !model.is_private_window()
        && tab_id.is_none_or(|tab_id| {
            !model.private_tabs.contains(&tab_id) && model.tab(tab_id).is_some_and(|tab| tab.url == "about:newtab")
        })
}

/// What is said at `hour` of the day.
fn greeting(hour: i64) -> &'static str {
    match hour {
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        _ => "Good evening",
    }
}

fn hour_now() -> i64 {
    (current_unix_secs() as i64 + local_utc_offset_secs()).rem_euclid(86_400) / 3_600
}

/// The hour of the day, which moves on while the tab stays open.
fn use_hour() -> i64 {
    let mut hour = use_state(hour_now);
    use_hook(move || {
        spawn(async move {
            loop {
                timer(Duration::from_secs(60)).await;
                hour.set_if_modified(hour_now());
            }
        });
    });
    *hour.read()
}

/// Where the eyes of a face at `middle` look to see `pointer`.
fn towards(middle: (f32, f32), pointer: (f32, f32)) -> (f32, f32) {
    let (x, y) = (pointer.0 - middle.0, pointer.1 - middle.1);
    let distance = x.hypot(y);
    if distance < 1.0 {
        return (0.0, 0.0);
    }
    let part = (distance / FAR).min(1.0) / distance;
    // In steps, so a pointer far away doesn't have the window drawn again for each of its pixels.
    let step = |way: f32| (way * part * 12.0).round() / 12.0;
    (step(x), step(y))
}

fn blink(mut lids: Transition, after: Duration) {
    spawn(async move {
        timer(after).await;
        lids.set(1.0, 0.07, EASE);
        timer(Duration::from_millis(110)).await;
        lids.set(0.0, 0.11, EASE);
    });
}

/// How tall the avatar and its bowl are together, for a disc `disc` wide that rests in it.
fn cradle_height(disc: f32) -> f32 {
    disc / 2.0 + (RESTS + BOWL) * disc / (2.0 * DISC)
}

/// Non-interactive Zendia logo centerpiece: the active profile's avatar resting in the glass bowl of Zendia's logo
/// with eyes softly following the pointer and blinking, without any customization controls or click actions.
#[derive(Clone, PartialEq)]
pub struct ProfileLogoCradle {
    pub profile: Option<ProfileSummary>,
    pub size: f32,
    pub static_snapshot: bool,
}

impl ProfileLogoCradle {
    pub fn new(profile: Option<ProfileSummary>) -> Self {
        Self {
            profile,
            size: 100.0,
            static_snapshot: false,
        }
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn static_snapshot(mut self, static_snapshot: bool) -> Self {
        self.static_snapshot = static_snapshot;
        self
    }
}

impl Component for ProfileLogoCradle {
    fn render(&self) -> impl IntoElement {
        let still = use_glass_appearance().reduce_motion || self.static_snapshot;
        let mut middle = use_state(|| None::<(f32, f32)>);
        let mut seen = use_state(|| (0.0f32, 0.0f32));
        let mut across = use_spring_spec(0.0, LOOK_ROUND);
        let mut down = use_spring_spec(0.0, LOOK_ROUND);
        let lids = use_transition(0.0);

        use_hook(move || {
            if !still {
                blink(lids, Duration::from_millis(760));
            }
        });

        let wanted = if still { (0.0, 0.0) } else { *seen.read() };
        if across.peek().target != wanted.0 {
            across.set(wanted.0, still, None);
        }
        if down.peek().target != wanted.1 {
            down.set(wanted.1, still, None);
        }
        let gaze = Gaze {
            towards: (across.value(), down.value()),
            shut: lids.value(),
        };

        let look = self
            .profile
            .as_ref()
            .map(|p| p.look)
            .unwrap_or_else(|| zendia_browser_core::profiles::look::look_for_name("Default", &[]));
        let name = self.profile.as_ref().map(|p| p.name.as_str()).unwrap_or("Zendia");

        let scale = self.size / (2.0 * DISC);
        let (height, width) = (cradle_height(self.size), 2.0 * BOWL * scale);
        let rim = height - BOWL * scale;
        let mut hangs = use_spring_spec(if still { RESTS } else { HANGS }, SINK);
        if hangs.peek().target != RESTS {
            hangs.set(RESTS, still, None);
        }
        let disc_top = rim - hangs.value() * scale - self.size / 2.0;
        let glass = use_gliding_colour(mark_color(look.colour));

        let disc = rect()
            .position(Position::new_absolute().left((width - self.size) / 2.0).top(disc_top))
            .corner_radius(CornerRadius::new_all(self.size / 2.0))
            .shadow(Shadow::new().y(6.0).blur(18.0).color(Color::from_argb(36, 0, 0, 0)))
            .on_sized(move |e: Event<SizedEventData>| {
                middle.set_if_modified(Some((
                    e.area.min_x() + e.area.width() / 2.0,
                    e.area.min_y() + e.area.height() / 2.0,
                )));
            })
            .on_global_pointer_move(move |e: Event<PointerEventData>| {
                if !still && let Some(middle) = *middle.peek() {
                    let at = e.global_location();
                    seen.set_if_modified(towards(middle, (at.x as f32, at.y as f32)));
                }
            })
            .child(ProfileMark::new(look, name).size(self.size).gaze(gaze));

        rect()
            .width(Size::px(width))
            .height(Size::px(height))
            .child(disc)
            .child(
                rect()
                    .position(Position::new_absolute().left(-SHADOW).top(0.0))
                    .width(Size::px(width + 2.0 * SHADOW))
                    .height(Size::px(height + SHADOW))
                    .interactive(Interactive::No)
                    .layer(Layer::Relative(OVER_DISC))
                    .background(bowl_picture(glass, rim, scale, 0.34)),
            )
    }
}

/// The profile's mark in the bowl, looking at the pointer, or down at the address bar while that is open. It rises out of
/// the bowl while it can be changed.
#[derive(Clone, PartialEq)]
struct WatchingMark {
    profile: ProfileSummary,
    size: f32,
    looks_down: bool,
    open: bool,
    on_press: EventHandler<()>,
}

impl Component for WatchingMark {
    fn render(&self) -> impl IntoElement {
        let still = use_glass_appearance().reduce_motion;
        let mut middle = use_state(|| None::<(f32, f32)>);
        let mut seen = use_state(|| (0.0f32, 0.0f32));
        let mut across = use_spring_spec(0.0, LOOK_ROUND);
        let mut down = use_spring_spec(0.0, LOOK_ROUND);
        let lids = use_transition(0.0);
        // It looks up once it has landed.
        use_hook(move || {
            if !still {
                blink(lids, Duration::from_millis(760));
            }
        });
        let wanted = match (still, self.looks_down) {
            (true, _) => (0.0, 0.0),
            (false, true) => (0.0, 1.0),
            (false, false) => *seen.read(),
        };
        if across.peek().target != wanted.0 {
            across.set(wanted.0, still, None);
        }
        if down.peek().target != wanted.1 {
            down.set(wanted.1, still, None);
        }
        let gaze = Gaze {
            towards: (across.value(), down.value()),
            shut: lids.value(),
        };
        let scale = self.size / (2.0 * DISC);
        let (height, width) = (cradle_height(self.size), 2.0 * BOWL * scale);
        let rim = height - BOWL * scale;
        let mut hangs = use_spring_spec(if still { RESTS } else { HANGS }, SINK);
        let wanted = if self.open { HANGS } else { RESTS };
        if hangs.peek().target != wanted {
            hangs.set(wanted, still, None);
        }
        let disc_top = rim - hangs.value() * scale - self.size / 2.0;
        let glass = use_gliding_colour(mark_color(self.profile.look.colour));

        let (on_press, on_bowl) = (self.on_press.clone(), self.on_press.clone());
        let disc = rect()
            .position(Position::new_absolute().left((width - self.size) / 2.0).top(disc_top))
            .corner_radius(CornerRadius::new_all(self.size / 2.0))
            .shadow(Shadow::new().y(6.0).blur(18.0).color(Color::from_argb(36, 0, 0, 0)))
            .on_sized(move |e: Event<SizedEventData>| {
                middle.set_if_modified(Some((
                    e.area.min_x() + e.area.width() / 2.0,
                    e.area.min_y() + e.area.height() / 2.0,
                )));
            })
            .on_global_pointer_move(move |e: Event<PointerEventData>| {
                if let Some(middle) = *middle.peek() {
                    let at = e.global_location();
                    seen.set_if_modified(towards(middle, (at.x as f32, at.y as f32)));
                }
            })
            .child(MarkButton::new(
                ProfileMark::of(&self.profile).size(self.size).gaze(gaze),
                self.open,
                move |_| {
                    if !still {
                        blink(lids, Duration::ZERO);
                    }
                    on_press.call(());
                },
            ));
        rect()
            .width(Size::px(width))
            .height(Size::px(height))
            .cursor(CursorIcon::Pointer)
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_bowl.call(());
            })
            .child(disc)
            .child(
                rect()
                    .position(Position::new_absolute().left(-SHADOW).top(0.0))
                    .width(Size::px(width + 2.0 * SHADOW))
                    .height(Size::px(height + SHADOW))
                    .interactive(Interactive::No)
                    .layer(Layer::Relative(OVER_DISC))
                    .background(bowl_picture(glass, rim, scale, 0.34)),
            )
    }
}

/// The field, which only looks like one: pressing it opens the address bar in its place.
#[derive(Clone, PartialEq)]
struct SearchField {
    width: f32,
    /// The address bar is open where it is.
    covered: bool,
    on_press: EventHandler<()>,
    on_area: EventHandler<AnchorRect>,
}

impl Component for SearchField {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let still = use_glass_appearance().reduce_motion;
        let feedback = use_interactive_feedback(!self.covered);
        let liquid = use_liquid_press(!self.covered);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let mut shown = use_transition(1.0);
        let target = if self.covered { 0.0 } else { 1.0 };
        if shown.target() != target {
            shown.set(target, if still { 0.0 } else { 0.16 }, EASE);
        }
        let tokens = use_glass_tokens();
        let wash = theme.rgba(ThemeRole::Text);
        let there = shown.value();
        let (on_press, on_area) = (self.on_press.clone(), self.on_area.clone());
        rect()
            .on_sized(move |e: Event<SizedEventData>| on_area.call(AnchorRect::from_area(e.area)))
            .child(
                liquid.attach(
                    rect()
                        .a11y_id(a11y_id)
                        .a11y_focusable(!self.covered)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt("Search or enter address")
                        .width(Size::px(self.width))
                        .height(Size::px(FIELD_HEIGHT))
                        .cursor(CursorIcon::Text)
                        .on_pointer_over(feedback.on_pointer_over())
                        .on_pointer_out(feedback.on_pointer_out())
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            on_press.call(());
                        })
                        // The glass of the sidebar's address field.
                        .child(
                            surface_glass(FIELD_HEIGHT / 2.0)
                                .pops_in(false)
                                .elevated(false)
                                .material(GlassMaterial::field(&tokens))
                                .presence(there)
                                .width(Size::px(self.width))
                                .child(
                                    rect()
                                        .width(Size::fill())
                                        .height(Size::px(FIELD_HEIGHT))
                                        .padding(Gaps::new(0.0, 20.0, 0.0, 20.0))
                                        .direction(Direction::Horizontal)
                                        .cross_align(Alignment::center())
                                        .spacing(13.0)
                                        .corner_radius(CornerRadius::new_all(FIELD_HEIGHT / 2.0))
                                        .opacity(there)
                                        .background(feedback.background(
                                            Color::TRANSPARENT,
                                            wash.with_alpha(0.05).to_color(),
                                            wash.with_alpha(0.08).to_color(),
                                        ))
                                        .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
                                        .child(Icon::new("search").size(IconSize::Large).role(ThemeRole::Text))
                                        .child(
                                            label()
                                                .text("Search or enter address")
                                                .font_size(17.0)
                                                .max_lines(1)
                                                .text_overflow(TextOverflow::Ellipsis)
                                                .color(detail_color(&theme)),
                                        ),
                                ),
                        ),
                    Some(feedback),
                ),
            )
    }
}

/// How large everything is in the room there is.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sizes {
    width: f32,
    /// None without the room for it.
    mark: Option<f32>,
    words: f32,
    words_height: f32,
    under_mark: f32,
    over_field: f32,
}

impl Sizes {
    fn of(room: (f32, f32), has_mark: bool) -> Self {
        let small = room.0 < FULL_SIZE_FROM.0 || room.1 < FULL_SIZE_FROM.1;
        let (mark, words, under_mark, over_field) = if small {
            (68.0, 24.0, 14.0, 20.0)
        } else {
            (100.0, 34.0, 20.0, 28.0)
        };
        Self {
            width: (room.0 - 2.0 * MARGIN).clamp(110.0, WIDTH),
            mark: (has_mark && room.1 >= MARK_FROM).then_some(mark),
            words,
            words_height: (words * 1.3f32).round(),
            under_mark,
            over_field,
        }
    }

    /// How tall everything over the field is.
    fn above(&self) -> f32 {
        let mark = self.mark.map_or(0.0, |mark| cradle_height(mark) + self.under_mark);
        mark + self.words_height + self.over_field
    }

    /// Whether the address bar can open in the field's place, with all its results.
    fn takes_bar(&self, room: (f32, f32)) -> bool {
        let tallest = self.above() + FLOATING_BAR_ROW + FLOATING_BAR_RESULTS + 2.0 * BAR_MARGIN;
        self.width >= BAR_FROM && tallest <= room.1
    }
}

/// How far down something `height` tall starts to be in the middle of `room`, or as near to it as `margin` lets it.
fn centred(room: f32, height: f32, margin: f32) -> f32 {
    ((room - height) / 2.0).max(margin).round()
}

#[derive(Clone, PartialEq)]
pub struct HomeTab {
    profile: Option<ProfileSummary>,
    room: (f32, f32),
    hour: Option<i64>,
    /// How tall the address bar is while it's open in the field's place.
    bar: Option<f32>,
    bar_open: bool,
    ask: ProfileAsker,
    on_search: EventHandler<()>,
    on_field: EventHandler<AnchorRect>,
}

impl HomeTab {
    pub fn new(
        profile: Option<ProfileSummary>,
        room: (f32, f32),
        ask: ProfileAsker,
        on_search: impl Into<EventHandler<()>>,
    ) -> Self {
        Self {
            profile,
            room,
            hour: None,
            bar: None,
            bar_open: false,
            ask,
            on_search: on_search.into(),
            on_field: (|_| {}).into(),
        }
    }

    /// The hour it is there, whatever the clock says.
    pub fn hour(mut self, hour: i64) -> Self {
        self.hour = Some(hour);
        self
    }

    /// Whether the address bar is open, and how tall it is if that is in the field's place.
    fn bar(mut self, open: bool, over_field: Option<f32>) -> Self {
        self.bar_open = open;
        self.bar = over_field.filter(|_| open);
        self
    }

    /// Hears where the field is.
    fn on_field(mut self, handler: impl Into<EventHandler<AnchorRect>>) -> Self {
        self.on_field = handler.into();
        self
    }
}

impl Component for HomeTab {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let text = theme.color(ThemeRole::Text);
        let clock = use_hour();
        let mut choosing = use_state(|| false);
        let warning = use_vim_colour_warning().filter(|_| *choosing.read());
        let mut error = use_state(|| None::<String>);
        let mut content_height = use_state(|| 0.0f32);

        let still = use_glass_appearance().reduce_motion;
        if self.bar_open {
            choosing.set_if_modified(false);
        }

        // The results under the address bar count as part of it all, so that all of it stays in the middle.
        let results = self.bar.map_or(0.0, |height| (height - FLOATING_BAR_ROW).max(0.0));
        let mut seen = use_state(|| results);
        let mut turn = use_state(|| 0u64);
        let mut kept = use_state(|| results);
        if *seen.peek() != results {
            seen.set(results);
            let this = *turn.peek() + 1;
            turn.set(this);
            if self.bar.is_none() || results > *kept.peek() {
                kept.set(results);
            } else {
                spawn(async move {
                    timer(SETTLED).await;
                    if *turn.peek() == this {
                        kept.set_if_modified(results);
                    }
                });
            }
        }
        let mut under = use_spring_spec(0.0, RECENTRE);
        if under.peek().target != *kept.read() {
            under.set(*kept.peek(), still, None);
        }

        let tall = self.room.1;
        let sizes = Sizes::of(self.room, self.profile.is_some());
        let Sizes {
            width,
            under_mark,
            over_field,
            ..
        } = sizes;
        let height = match *content_height.read() {
            measured if measured > 0.0 => measured,
            _ => sizes.above() + FIELD_HEIGHT,
        };
        let margin = if self.bar.is_some() || under.value() > 0.5 {
            BAR_MARGIN
        } else {
            MARGIN
        };
        // The avatar over its bowl counts as well.
        let mut risen = use_spring_spec(0.0, RECENTRE);
        let rises = match sizes.mark {
            Some(mark) if *choosing.read() => (HANGS - RESTS) * mark / (2.0 * DISC),
            _ => 0.0,
        };
        if risen.peek().target != rises {
            risen.set(rises, still, None);
        }
        let top = centred(tall, height + under.value() + risen.value(), margin) + risen.value().round();

        let mark = self
            .profile
            .as_ref()
            .zip(sizes.mark)
            .map(|(profile, size)| WatchingMark {
                profile: profile.clone(),
                size,
                looks_down: self.bar_open,
                open: *choosing.read(),
                on_press: EventHandler::new(move |_| {
                    let next = !*choosing.peek();
                    choosing.set(next);
                    error.set_if_modified(None);
                }),
            });
        let words = label()
            .text(greeting(self.hour.unwrap_or(clock)))
            .max_width(Size::px(width))
            .height(Size::px(sizes.words_height))
            .font_size(sizes.words)
            .font_weight(FontWeight::SEMI_BOLD)
            .max_lines(1)
            .text_overflow(TextOverflow::Ellipsis)
            .color(text);

        let looks = self.profile.as_ref().map(|profile| {
            let (ask, id) = (self.ask.clone(), profile.id.clone());
            LookPicker::new(profile.look, &profile.name, move |part: LookPart| {
                let result = ask.call(ProfileAsk::Change {
                    id: id.clone(),
                    name: None,
                    symbol: part.symbol(),
                    colour: part.colour(),
                });
                error.set_if_modified(result.err());
            })
            .colours_window(true)
        });
        let choices = Reveal::new(*choosing.read()).child(
            rect()
                .width(Size::px(width.min(CHOICE_WIDTH)))
                .padding(Gaps::new(0.0, 0.0, over_field, 0.0))
                .spacing(TILE_GAP)
                .maybe_child(looks)
                .maybe_child(warning)
                .maybe_child(error.read().clone().map(|error| {
                    label()
                        .text(error)
                        .font_size(13.0)
                        .color(theme.color(ThemeRole::Danger))
                })),
        );

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .show_scrollbar(false)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(tall.max(top + height + margin)))
                    .padding(Gaps::new(top, 0.0, 0.0, 0.0))
                    .cross_align(Alignment::center())
                    .on_press(move |_| choosing.set_if_modified(false))
                    // Pressed with the mouse, the avatar doesn't have the keyboard.
                    .on_global_key_down(move |e: Event<KeyboardEventData>| {
                        if e.key == Key::Named(NamedKey::Escape) {
                            choosing.set_if_modified(false);
                        }
                    })
                    .child(
                        rect()
                            .cross_align(Alignment::center())
                            .on_sized(move |e: Event<SizedEventData>| {
                                content_height.set_if_modified(e.area.height());
                            })
                            // What is pressed and typed on it is not for the page under it.
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .on_mouse_up(|e: Event<MouseEventData>| e.stop_propagation())
                            .on_key_down(|e: Event<KeyboardEventData>| e.stop_propagation())
                            .on_press(|e: Event<PressEventData>| e.stop_propagation())
                            .maybe_child(mark)
                            .child(
                                rect()
                                    .padding(Gaps::new(
                                        if sizes.mark.is_some() { under_mark } else { 0.0 },
                                        0.0,
                                        over_field,
                                        0.0,
                                    ))
                                    .child(words),
                            )
                            .child(choices)
                            .child(SearchField {
                                width,
                                covered: self.bar_open,
                                on_press: self.on_search.clone(),
                                on_area: self.on_field.clone(),
                            }),
                    ),
            )
    }
}

/// [`HomeTab`] in the page's place.
#[derive(Clone, PartialEq)]
pub struct HomeTabSurface {
    /// Whether it is the tab the address bar is for, not another pane of a split.
    pub in_front: bool,
}

impl Component for HomeTabSurface {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let bar = try_use_address_bar_state();
        let in_front = self.in_front;
        let mut room = use_state(|| {
            let root = *Platform::get().current_window().root_size.peek();
            let w = if root.width > 1.0 { root.width } else { 1280.0 };
            let h = if root.height > 1.0 { root.height } else { 860.0 };
            (w, h)
        });
        let mut field = use_state(|| None::<AnchorRect>);
        use_drop(move || {
            if let Some(mut home_field) = bar.map(|bar| bar.home_field)
                && *home_field.peek() == *field.peek()
            {
                home_field.set_if_modified(None);
            }
        });

        let profile = core
            .read_slices(crate::ui::core_view::SliceMask::PROFILES)
            .profile_manager
            .active()
            .cloned();
        let fits = Sizes::of(*room.read(), profile.is_some()).takes_bar(*room.read());
        if in_front && let Some(mut home_field) = bar.map(|bar| bar.home_field) {
            home_field.set_if_modified(field.read().filter(|_| fits));
        }
        // The field goes for a bar that opens elsewhere too: that may be over it, and one search is enough.
        let bar_open = bar.is_some_and(|bar| *bar.open.read());
        let bar_height = bar.filter(|_| in_front && fits).map(|bar| *bar.bar_height.read());
        let shown = Some(*room.read()).filter(|(wide, _)| *wide > 0.0).map(|room| {
            let search = core.clone();
            HomeTab::new(profile, room, ask_browser(&core), move |_| {
                search.invoke_or_log(Command::AddressBarOpen {
                    new_tab: false,
                    initial_query: None,
                    filter: AddressBarFilter::All,
                });
            })
            .bar(bar_open, bar_height)
            .on_field(move |area| field.set_if_modified(Some(area)))
        });
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .on_sized(move |e: Event<SizedEventData>| {
                room.set_if_modified((e.area.width(), e.area.height()));
            })
            .maybe_child(shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_greets_by_the_time_of_day() {
        assert_eq!(greeting(4), "Good evening");
        assert_eq!(greeting(5), "Good morning");
        assert_eq!(greeting(12), "Good afternoon");
        assert_eq!(greeting(18), "Good evening");
    }

    #[test]
    fn it_waits_for_the_end_of_onboarding() {
        let mut model = BrowserModel::default();
        model.onboarding.active = true;
        assert!(!shows_home_tab(&model, None));
        model.onboarding.active = false;
        assert!(shows_home_tab(&model, None));
    }

    #[test]
    fn all_of_it_is_in_the_middle_with_and_without_results() {
        let room = (1560.0, 1002.0);
        let sizes = Sizes::of(room, true);
        assert!(sizes.takes_bar(room));
        for results in [0.0, 120.0, FLOATING_BAR_RESULTS] {
            let height = sizes.above() + FIELD_HEIGHT + results;
            let top = centred(room.1, height, BAR_MARGIN);
            let bottom = room.1 - top - height;
            assert!((top - bottom).abs() <= 1.0, "{results}: {top} over, {bottom} under");
        }
        assert!(!Sizes::of((1560.0, 600.0), true).takes_bar((1560.0, 600.0)));
        assert!(!Sizes::of((400.0, 1002.0), true).takes_bar((400.0, 1002.0)));
        assert_eq!(centred(200.0, 400.0, MARGIN), MARGIN);
    }

    #[test]
    fn eyes_look_at_the_pointer_and_no_further_than_they_go() {
        let middle = (100.0, 100.0);
        assert_eq!(towards(middle, middle), (0.0, 0.0));
        assert_eq!(towards(middle, (900.0, 100.0)), (1.0, 0.0));
        assert_eq!(towards(middle, (100.0, -900.0)), (0.0, -1.0));
        let (x, y) = towards(middle, (600.0, 600.0));
        assert!(x == y && x.hypot(y) < 1.1, "{x} {y}");
    }
}
