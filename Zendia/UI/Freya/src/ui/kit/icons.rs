/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The [`Icon`] component: an interface meaning drawn at one of the fixed sizes, in a theme colour
//! (`Documentation/IconGuide.md`). Code asks for icons by meaning (`Icon::new("new-tab")`); `ICON_TABLE` is the one
//! place that maps meanings to drawings. [`SpaceIcon`] draws the separate set people pick for their spaces.

use crate::ui::kit::icon_set::{
    GLASS_EXTRA_WEIGHT, IconSet, IconSize, IconStyle, LayerFx, drawing, entry_in, paint_icon,
};
use crate::ui::liquid_glass::appearance::GlassAppearance;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use skia_safe::Color4f;

pub use crate::ui::kit::icon_set::{ICON_TABLE, IconEntry, IconMotion, SPACE_ICON_TABLE, icon_entry, space_icon_entry};

/// The canonical meaning for a name or one of its synonyms.
pub fn canonical_icon_name(name: &str) -> Option<&'static str> {
    icon_entry(name).map(|entry| entry.name)
}

/// Whether Increase Contrast is on, as the glass settings provided above say.
pub fn use_increase_contrast() -> bool {
    try_consume_context::<State<GlassAppearance>>()
        .map(|state| state.read().increase_contrast)
        .unwrap_or(false)
}

/// Whether Reduce Motion is on, as the glass settings provided above say.
pub fn use_reduce_motion() -> bool {
    try_consume_context::<State<GlassAppearance>>()
        .map(|state| state.read().reduce_motion)
        .unwrap_or(false)
}

/// What an icon is drawn with, once its colour and settings are known.
#[derive(Clone, PartialEq)]
pub(crate) struct Painted {
    pub set: IconSet,
    pub name: String,
    pub size: IconSize,
    pub style: IconStyle,
}

/// How an animation moves each layer of a drawing.
pub(crate) type LayerMotion = std::rc::Rc<dyn Fn(&crate::ui::kit::icon_set::IconLayer) -> LayerFx>;

/// An element `size` square drawing `painted`, with `fx` moving its layers (for animation).
pub(crate) fn icon_element(painted: Painted, fx: Option<LayerMotion>) -> Element {
    icon_element_with_room(painted, 0.0, fx)
}

/// Like [`icon_element`], with `room` px free on each side for `fx` to move layers into. What leaves the element is
/// cut off.
pub(crate) fn icon_element_with_room(painted: Painted, room: f32, fx: Option<LayerMotion>) -> Element {
    let px = painted.size.px();
    // A name from data rather than code (a space's own icon shown in a picker, a list row, a share preview) may be a
    // space icon: it is content, and shown as the space set draws it. Names written in code are checked by
    // `Meta/icons/build.py --check` to be interface meanings.
    let entry = entry_in(painted.set, &painted.name).or_else(|| match painted.set {
        IconSet::Interface => entry_in(IconSet::Spaces, &painted.name),
        IconSet::Spaces => None,
    });
    let Some(entry) = entry else {
        return missing(px, painted.style.colour, &painted.name);
    };
    let Some(found) = drawing(entry, painted.size) else {
        return missing(px, painted.style.colour, &painted.name);
    };
    let style = painted.style;
    let callback = RenderCallback::new(move |ctx| {
        if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
            let fx = fx.as_deref();
            // NB: The canvas is saved and restored around this callback.
            canvas.translate((room, room));
            paint_icon(canvas, &found, px, &style, fx);
        }
    });
    rect()
        .width(Size::px(px + 2.0 * room))
        .height(Size::px(px + 2.0 * room))
        .background(Fill::Callback(callback))
        .into_element()
}

thread_local! {
    static REPORTED: std::cell::RefCell<std::collections::HashSet<String>> = Default::default();
}

/// A box in place of an icon nobody drew (an agent's unknown name), so callers never fail. Each unknown name is
/// reported once, so a meaning missing from the set shows up in the log.
fn missing(px: f32, colour: Color4f, name: &str) -> Element {
    REPORTED.with(|reported| {
        if reported.borrow_mut().insert(name.to_string()) {
            eprintln!("zendia: no icon for `{name}` (IconGuide.md: ask for a meaning, or draw one in Meta/icons)");
        }
    });
    rect()
        .width(Size::px(px))
        .height(Size::px(px))
        .corner_radius(CornerRadius::new_all(3.0))
        .border(Border::new().width(1.0).fill(Color::from_af32rgb(
            colour.a,
            (colour.r * 255.0) as u8,
            (colour.g * 255.0) as u8,
            (colour.b * 255.0) as u8,
        )))
        .into_element()
}

/// An interface icon: a meaning, at a size of the fixed scale, in a theme colour.
#[derive(Clone, PartialEq)]
pub struct Icon {
    name: String,
    set: IconSet,
    size: IconSize,
    role: ThemeRole,
    /// A color outside the theme's roles, which wins over `role`.
    color: Option<Color>,
    duotone: bool,
    on_glass: bool,
    progress: Option<f32>,
    halo: Option<(Color, f32)>,
    key: DiffKey,
}

impl KeyExt for Icon {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Icon {
    /// The icon for a meaning (or a synonym of one).
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            set: IconSet::Interface,
            size: IconSize::Regular,
            role: ThemeRole::Text,
            color: None,
            duotone: false,
            on_glass: false,
            progress: None,
            halo: None,
            key: DiffKey::None,
        }
    }

    /// Draws the icon in `color` rather than a theme role's.
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    pub fn size(mut self, size: IconSize) -> Self {
        self.size = size;
        self
    }

    pub fn role(mut self, role: ThemeRole) -> Self {
        self.role = role;
        self
    }

    /// The duotone variant, where the guide allows it: 20px and up, on a solid surface. Elsewhere the icon stays
    /// mono.
    pub fn duotone(mut self, duotone: bool) -> Self {
        self.duotone = duotone;
        self
    }

    /// On glass: a quarter pixel heavier, and always mono (except progress).
    pub fn on_glass(mut self, on_glass: bool) -> Self {
        self.on_glass = on_glass;
        self
    }

    /// Progress (`IconGuide.md`, section 6): this share drawn at full strength from the bottom, the rest faint.
    pub fn progress(mut self, progress: Option<f32>) -> Self {
        self.progress = progress;
        self
    }

    /// An outline `width` px wide around the icon, for an icon drawn over any content.
    pub fn halo(mut self, color: Color, width: f32) -> Self {
        self.halo = Some((color, width));
        self
    }

    pub(crate) fn resolve(&self) -> Painted {
        let theme = use_theme();
        let contrast = use_increase_contrast();
        let colour: Color4f = self.color.unwrap_or_else(|| theme.color(self.role)).into();
        let duotone_allowed =
            self.duotone && !self.on_glass && !matches!(self.size, IconSize::Small | IconSize::Regular);
        let mut style = IconStyle::mono(colour);
        style.duotone = duotone_allowed.then_some(theme.icon_secondary);
        style.hide_secondary = contrast;
        style.extra_weight = if self.on_glass { GLASS_EXTRA_WEIGHT } else { 0.0 };
        style.progress = self.progress;
        style.halo = self.halo.map(|(color, width)| (color.into(), width));
        style.progress_secondary = if self.on_glass {
            crate::ui::kit::icon_set::GLASS_PROGRESS_SECONDARY
        } else {
            theme.icon_secondary
        };
        Painted {
            set: self.set,
            name: self.name.clone(),
            size: self.size,
            style,
        }
    }
}

impl Component for Icon {
    fn render(&self) -> impl IntoElement {
        icon_element(self.resolve(), None)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Whether either set draws `name`. A name from data (a synced folder, a tab's favicon) may be in neither.
pub fn icon_exists(name: &str) -> bool {
    icon_entry(name).is_some() || space_icon_entry(name).is_some()
}

/// An emoji somebody picked as an icon, in the square an icon of `size` takes.
fn emoji_glyph(emoji: &str, size: IconSize, color: Color) -> Element {
    let px = size.px();
    rect()
        .width(Size::px(px))
        .height(Size::px(px))
        .center()
        .child(
            label()
                .text(emoji.trim().to_string())
                .font_size(px * 0.78)
                .max_lines(1)
                .color(color),
        )
        .into_element()
}

/// The glyph for a tab or site without a favicon of its own: an interface meaning (a website, a file), or a space's
/// own icon when the tab stands for one (which may be an emoji), or the website meaning.
pub fn favicon_glyph(name: &str, size: IconSize, color: Color) -> Element {
    if !name.is_ascii() {
        emoji_glyph(name, size, color)
    } else if icon_entry(name).is_some() {
        Icon::new(name).size(size).color(color).into_element()
    } else if space_icon_entry(name).is_some() {
        SpaceIcon::new(name).size(size).color(color).into_element()
    } else {
        Icon::new("globe").size(size).color(color).into_element()
    }
}

/// An icon from the space set (`IconGuide.md`, section 9): what a person picked to name a space, which may also be an
/// emoji. A name nobody drew (synced from elsewhere) shows the icon for spaces.
#[derive(Clone, PartialEq)]
pub struct SpaceIcon {
    inner: Icon,
}

impl SpaceIcon {
    pub fn new(name: impl Into<String>) -> Self {
        let mut inner = Icon::new(name);
        inner.set = IconSet::Spaces;
        Self { inner }
    }

    pub fn size(mut self, size: IconSize) -> Self {
        self.inner = self.inner.size(size);
        self
    }

    pub fn role(mut self, role: ThemeRole) -> Self {
        self.inner = self.inner.role(role);
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.inner = self.inner.color(color);
        self
    }

    /// Whether `name` is a space icon (or a name a space was given before the redesign).
    pub fn exists(name: &str) -> bool {
        space_icon_entry(name).is_some()
    }
}

impl KeyExt for SpaceIcon {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.inner.key
    }
}

impl Component for SpaceIcon {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut painted = self.inner.resolve();
        if !painted.name.is_ascii() {
            let color = self.inner.color.unwrap_or_else(|| theme.color(self.inner.role));
            return emoji_glyph(&painted.name, painted.size, color);
        }
        if space_icon_entry(&painted.name).is_none() {
            painted.set = IconSet::Interface;
            if icon_entry(&painted.name).is_none() {
                painted.name = "spaces".to_string();
            }
        }
        icon_element(painted, None)
    }

    fn render_key(&self) -> DiffKey {
        self.inner.key.clone().or(self.default_key())
    }
}
