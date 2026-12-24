/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`ProfileMark`]: the round mark that tells one profile from another, wherever a profile is shown.

use crate::ui::kit::{Icon, IconSize, SpaceIcon, Spinner, mix_color};
use crate::ui::liquid_glass::spring::{EASE, use_transition};
use crate::ui::liquid_glass::use_glass_appearance;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::animation::*;
use freya::engine::prelude::{Paint, Rect as SkRect};
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::profiles::ProfileSummary;
use zendia_browser_core::profiles::avatar::{AVATAR_SIDE, Avatar, AvatarTone};
use zendia_browser_core::profiles::look::{ProfileColour, ProfileLook, ProfileSymbol, letter_of};

/// The ink on a mark, dark on every colour a mark can have.
const MARK_INK: Color = Color::from_rgb(0x17, 0x14, 0x1f);

pub fn mark_color(colour: ProfileColour) -> Color {
    let (r, g, b) = colour.rgb();
    Color::from_rgb(r, g, b)
}

/// `colour`, or on the way to it for a moment after it changed.
pub(super) fn use_gliding_colour(colour: Color) -> Color {
    let mut from = use_state(|| colour);
    let mut to = use_state(|| colour);
    let mut turned = use_transition(1.0);
    if *to.peek() != colour {
        let now = mix_color(*from.peek(), *to.peek(), turned.peek());
        from.set(now);
        to.set(colour);
        turned.set(0.0, 0.0, EASE);
        turned.set(1.0, 0.28, EASE);
    }
    mix_color(*from.read(), *to.read(), turned.value())
}

/// What is light in an avatar.
const AVATAR_LIGHT: Color = Color::from_rgb(0xff, 0xfc, 0xf5);

/// How wide an avatar is on its disc: more than an icon, as it has a face to show, with the disc's colour all round.
const AVATAR_PART: f32 = 0.66;

/// How many pixels of the screen one pixel of an avatar takes on a disc `width` of them wide: whole ones where that
/// comes close to `AVATAR_PART`, or else halves or quarters.
fn avatar_pixel(width: f32) -> f32 {
    let side = AVATAR_SIDE as f32;
    let wanted = width * AVATAR_PART / side;
    [1.0, 2.0, 4.0]
        .into_iter()
        .map(|parts| (wanted * parts).round() / parts)
        .find(|pixel| (0.6..=0.7).contains(&(pixel * side / width)))
        .unwrap_or(wanted)
}

/// How far the eyes go to look aside, in pixels of the avatar. Less than half of one, so they stay in the face.
const EYES_REACH: f32 = 0.44;

/// Where an avatar's eyes look and how far they are shut.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gaze {
    /// Right and down, each from -1 to 1.
    pub towards: (f32, f32),
    pub shut: f32,
}

/// A pixel avatar in the middle of a disc `size` wide.
fn avatar_picture(avatar: Avatar, colour: ProfileColour, size: f32, gaze: Gaze) -> impl IntoElement {
    let mut pixels = avatar.pixels();
    let eyes = if gaze == Gaze::default() {
        Vec::new()
    } else {
        avatar.open_eyes()
    };
    for eye in &eyes {
        for row in &mut pixels[eye.y..eye.y + eye.height] {
            row[eye.x] = Some(AvatarTone::Light);
        }
    }
    // Not all characters fill every row, and each is centred by what it shows.
    let rows = pixels.iter().filter(|row| row.iter().any(Option::is_some)).count();
    let first_row = pixels
        .iter()
        .position(|row| row.iter().any(Option::is_some))
        .unwrap_or(0);
    let shade = mix_color(mark_color(colour), MARK_INK, 0.5);
    let painter = RenderCallback::new(move |ctx| {
        let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
            return;
        };
        let matrix = canvas.local_to_device_as_3x3();
        let scale = matrix.scale_x();
        if scale <= 0.0 {
            return;
        }
        let side = AVATAR_SIDE as f32;
        let width = ctx.size.width * scale;
        let pixel = avatar_pixel(width);
        let place = |origin: f32, length: f32| (origin + (width - length) / 2.0).round() - origin;
        let left = place(matrix.translate_x(), pixel * side);
        let top = place(matrix.translate_y(), pixel * rows as f32);
        // Pixels that end between two of the screen's reach under their neighbours, or the disc would shine through.
        let halves = pixel.fract() != 0.0;
        let reach = |neighbour: Option<AvatarTone>| if halves && neighbour.is_some() { 0.5 } else { 0.0 };
        let at = |x: usize, y: usize| pixels.get(y).and_then(|row| row.get(x)).copied().flatten();
        let mut paint = Paint::default();
        paint.set_anti_alias(halves);
        for y in first_row..first_row + rows {
            for x in 0..AVATAR_SIDE {
                let Some(tone) = at(x, y) else {
                    continue;
                };
                paint.set_color(match tone {
                    AvatarTone::Light => AVATAR_LIGHT,
                    AvatarTone::Ink => MARK_INK,
                    AvatarTone::Shade => shade,
                });
                let square = SkRect::from_xywh(
                    (left + x as f32 * pixel) / scale,
                    (top + (y - first_row) as f32 * pixel) / scale,
                    (pixel + reach(at(x + 1, y))) / scale,
                    (pixel + reach(at(x, y + 1))) / scale,
                );
                canvas.draw_rect(square, &paint);
            }
        }
        paint.set_color(MARK_INK);
        // The screen's own pixels, as the rest of the face has them.
        let aside = |towards: f32| (towards.clamp(-1.0, 1.0) * EYES_REACH * pixel).round();
        for eye in &eyes {
            let tall = eye.height as f32 * pixel;
            let open = (tall * (1.0 - gaze.shut.clamp(0.0, 1.0)))
                .round()
                .max((pixel * 0.25).ceil());
            let square = SkRect::from_xywh(
                (left + eye.x as f32 * pixel + aside(gaze.towards.0)) / scale,
                (top + (eye.y - first_row) as f32 * pixel + aside(gaze.towards.1) + ((tall - open) / 2.0).round())
                    / scale,
                pixel / scale,
                open / scale,
            );
            canvas.draw_rect(square, &paint);
        }
    });
    rect()
        .width(Size::px(size))
        .height(Size::px(size))
        .background(Fill::Callback(painter))
}

/// A profile's avatar, its symbol, or its name's letter, on its colour. It pops in when it changes.
#[derive(Clone, PartialEq)]
pub struct ProfileMark {
    /// None for a profile without a name yet.
    look: Option<ProfileLook>,
    letter: String,
    size: f32,
    busy: bool,
    lands: bool,
    gaze: Gaze,
    key: DiffKey,
}

impl KeyExt for ProfileMark {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl ProfileMark {
    pub fn new(look: ProfileLook, name: &str) -> Self {
        Self {
            look: Some(look),
            letter: letter_of(name),
            size: 42.0,
            busy: false,
            lands: false,
            gaze: Gaze::default(),
            key: DiffKey::None,
        }
    }

    pub fn of(profile: &ProfileSummary) -> Self {
        Self::new(profile.look, &profile.name)
    }

    /// The mark an icon's name stands for (`ProfileLook::icon_name`).
    pub fn from_icon_name(icon: &str) -> Option<Self> {
        ProfileLook::from_icon_name(icon).map(|(look, letter)| Self::new(look, letter))
    }

    /// The place a mark will be.
    pub fn empty() -> Self {
        Self {
            look: None,
            ..Self::new(ProfileLook::default(), "")
        }
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// A ring turns round it while its profile opens.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    /// It springs into its place when it first shows.
    pub fn lands(mut self) -> Self {
        self.lands = true;
        self
    }

    /// Where its eyes look, if it has some.
    pub fn gaze(mut self, gaze: Gaze) -> Self {
        self.gaze = gaze;
        self
    }

    fn icon_size(&self) -> IconSize {
        match self.size {
            size if size < 32.0 => IconSize::Small,
            size if size < 56.0 => IconSize::Large,
            size => IconSize::display((size * 0.52) as u16),
        }
    }
}

impl Component for ProfileMark {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let still = use_glass_appearance().reduce_motion;
        let symbol = self.look.map(|look| look.symbol);
        let shown = (
            symbol,
            if symbol == Some(ProfileSymbol::Letter) {
                self.letter.clone()
            } else {
                String::new()
            },
        );
        let pop = use_animation_with_dependencies(&shown, |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.55, 1.0)
                .duration(Duration::from_millis(300))
                .ease(Ease::Out)
                .function(Function::Back)
        });
        let scale = if still { 1.0 } else { pop.get().value() };
        let land = use_animation(move |conf| {
            conf.on_creation(OnCreation::Run);
            AnimNum::new(0.0, 1.0)
                .duration(Duration::from_millis(480))
                .ease(Ease::Out)
                .function(Function::Back)
        });
        let landed = if self.lands && !still { land.get().value() } else { 1.0 };

        let fill = match self.look {
            Some(look) => mark_color(look.colour),
            None => theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(),
        };
        let background = use_gliding_colour(fill);

        let ink = if self.look.is_some() {
            MARK_INK
        } else {
            theme.color(ThemeRole::Text)
        };
        let glyph: Element = match symbol {
            Some(ProfileSymbol::Avatar(avatar)) => {
                let colour = self.look.unwrap_or_default().colour;
                avatar_picture(avatar, colour, self.size, self.gaze).into_element()
            }
            None => Icon::new("account").size(self.icon_size()).color(ink).into_element(),
            Some(symbol) => match symbol.icon() {
                Some(icon) => SpaceIcon::new(icon).size(self.icon_size()).color(ink).into_element(),
                None => label()
                    .text(self.letter.clone())
                    .font_size(self.size * 0.46)
                    .font_weight(FontWeight::BOLD)
                    .line_height(1.0)
                    .max_lines(1)
                    .color(ink)
                    .into_element(),
            },
        };
        let radius = CornerRadius::new_all(self.size / 2.0);
        rect()
            .width(Size::px(self.size))
            .height(Size::px(self.size))
            .scale(landed)
            .corner_radius(radius)
            .background(background)
            .maybe(self.look.is_some(), |mark| {
                mark.border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(Color::from_argb(56, 255, 255, 255)),
                )
            })
            .center()
            .child(rect().scale(scale).child(glyph))
            .maybe_child(self.busy.then(|| {
                let ring = self.size + 10.0;
                rect()
                    .position(Position::new_absolute().left(-5.0).top(-5.0))
                    .width(Size::px(ring))
                    .height(Size::px(ring))
                    .interactive(Interactive::No)
                    .child(Spinner::new(ring, theme.color(ThemeRole::Text)))
            }))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_avatar_is_large_and_still_has_space_around_it() {
        for size in 16..=160 {
            let width = size as f32;
            let part = avatar_pixel(width) * AVATAR_SIDE as f32 / width;
            assert!((0.6..=0.7).contains(&part), "{size}: {part}");
        }
    }
}
