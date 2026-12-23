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
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::profiles::ProfileSummary;
use zendia_browser_core::profiles::look::{ProfileColour, ProfileLook, letter_of};

/// The ink on a mark, dark on every colour a mark can have.
const MARK_INK: Color = Color::from_rgb(0x17, 0x14, 0x1f);

pub fn mark_color(colour: ProfileColour) -> Color {
    let (r, g, b) = colour.rgb();
    Color::from_rgb(r, g, b)
}

/// A profile's symbol, or its name's letter, on its colour. The symbol pops in when it changes.
#[derive(Clone, PartialEq)]
pub struct ProfileMark {
    /// None for a profile without a name yet.
    look: Option<ProfileLook>,
    letter: String,
    size: f32,
    busy: bool,
    lands: bool,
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
            if symbol.is_some_and(|symbol| symbol.icon().is_none()) {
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
        let mut from = use_state(|| fill);
        let mut to = use_state(|| fill);
        let mut turned = use_transition(1.0);
        if *to.peek() != fill {
            let now = mix_color(*from.peek(), *to.peek(), turned.peek());
            from.set(now);
            to.set(fill);
            turned.set(0.0, 0.0, EASE);
            turned.set(1.0, 0.28, EASE);
        }
        let background = mix_color(*from.read(), *to.read(), turned.value());

        let ink = if self.look.is_some() {
            MARK_INK
        } else {
            theme.color(ThemeRole::Text)
        };
        let glyph: Element = match symbol {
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
