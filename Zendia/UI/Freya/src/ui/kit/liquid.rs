/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Liquid glass in Zendia's own controls (Documentation/LiquidGlassEverywhere.md).
//!
//! - [`use_liquid_press`]: a control's press as glass answers one. While it's held the control lifts into a piece of
//!   glass ([`LiquidPress::lift`]) that is lit under the pointer, grows a few px, stretches along a drag and follows
//!   it a little, on glass's springs; let go, it springs back past rest and the glass dissolves. Apple's rule: controls
//!   aren't glass at rest, they lift into glass while they're used.
//! - [`surface_glass`]: the frosted glass every floating surface (menu, popover, panel, dialog, toast) is made of.
//! - [`chip_glass`]: small glass for a floating button or capsule over the window or a page.

use freya::prelude::*;

use crate::ui::kit::interactive::InteractiveFeedback;
use crate::ui::liquid_glass::{
    Corners, Glass, GlassTune, GlassVariant, Press, use_glass_appearance, use_glass_tokens, use_press,
};
use crate::ui::theme::ink::{adapted_for, use_raw_theme};
use crate::ui::theme::{ResolvedTheme, use_theme};

/// A box covering a control whose padding is `padding`, for a child of that control: Freya lays an absolute child out
/// inside its parent's padding, so it reaches back out by as much.
pub fn full_box(padding: Gaps) -> Rect {
    let (top, right, bottom, left) = (padding.top(), padding.right(), padding.bottom(), padding.left());
    let key = |a: f32, b: f32| ((a * 64.0) as i32, (b * 64.0) as i32);
    rect()
        .position(Position::new_absolute().top(-top).left(-left))
        .width(Size::func_data(
            move |ctx| Some(ctx.parent + left + right),
            &key(left, right),
        ))
        .height(Size::func_data(
            move |ctx| Some(ctx.parent + top + bottom),
            &key(top, bottom),
        ))
}

/// The layer for glass laid under a control's content (see [`LiquidPress::lift`]).
pub const UNDER_CONTENT: Layer = Layer::Relative(-5);

/// How much of its tint a floating surface's glass keeps (see [`Glass::clarity`]).
const SURFACE_CLARITY: f32 = 0.45;

/// The most a pressed control grows.
const MOST_GROWTH: f32 = 1.16;

/// A control's press, as glass answers one (see the module's notes).
#[derive(Clone, Copy, PartialEq)]
pub struct LiquidPress {
    press: Press,
    enabled: bool,
    flex: bool,
}

/// Call at the top of a control's `render`, unconditionally. With Reduce Motion the control only lights; it doesn't
/// grow, stretch or bounce.
pub fn use_liquid_press(enabled: bool) -> LiquidPress {
    let flex = !use_glass_appearance().reduce_motion;
    LiquidPress {
        press: use_press(enabled, flex),
        enabled,
        flex,
    }
}

impl LiquidPress {
    /// Whether the pointer is down on it.
    pub fn pressed(&self) -> bool {
        self.press.pressed()
    }

    /// How far it has lifted into glass: 1 the moment it's pressed, back to 0 over 200ms after.
    pub fn lifted(&self) -> f32 {
        self.press.active()
    }

    /// The press itself, for glass drawn by hand.
    pub fn press(&self) -> Press {
        self.press
    }

    /// Adds the press's motion and handlers to the control's rect, together with `feedback`'s (hover and pressed
    /// colours), if any. Replaces the rect's pointer-down, global pointer-move and global pointer-up handlers, and
    /// measures the control (keeping any size handler it had).
    pub fn attach(self, element: Rect, feedback: Option<InteractiveFeedback>) -> Rect {
        let press = self.press;
        // glisse grows glass by 6px on its longer side; on a control smaller than a glass button that would be a
        // lurch, so the growth is capped.
        let (sx, sy) = press.scale((1.0, 1.0));
        let (sx, sy) = (sx.clamp(0.85, MOST_GROWTH), sy.clamp(0.85, MOST_GROWTH));
        let (tx, ty) = press.translate();
        // The control's own size, measured on it (an absolute child of an auto-sized control is given the space
        // around it, not its size), calling on to any size handler it already had.
        let mut element = element;
        let previous = element
            .event_handlers_mut()
            .remove(&freya_core::events::name::EventName::Sized);
        let mut element = element
            .on_sized(move |event: Event<SizedEventData>| {
                press.note_size((event.area.width(), event.area.height()));
                if let Some(freya_core::element::EventHandlerType::Sized(handler)) = &previous {
                    handler.call(event);
                }
            })
            .on_pointer_down(move |event: Event<PointerEventData>| {
                if let Some(feedback) = feedback {
                    let mut pressed = feedback.pressed;
                    pressed.set_if_modified(true);
                }
                let global = event.global_location();
                let local = event.element_location();
                press.begin((global.x as f32, global.y as f32), (local.x as f32, local.y as f32));
            })
            .on_global_pointer_move(move |event: Event<PointerEventData>| {
                let global = event.global_location();
                press.follow((global.x as f32, global.y as f32));
            })
            .on_global_pointer_up(move |_: Event<PointerEventData>| {
                if let Some(feedback) = feedback {
                    let mut pressed = feedback.pressed;
                    pressed.set_if_modified(false);
                }
                press.release();
            });
        if !self.enabled {
            return element;
        }
        if self.flex {
            if (sx, sy) != (1.0, 1.0) {
                element = element.scale((sx, sy));
            }
            if (tx, ty) != (0.0, 0.0) {
                element = element.offset_x(tx).offset_y(ty);
            }
        }
        element
    }

    /// The glass the control lifts into while it's pressed. Put it first among the control's children, under its
    /// content; it fills the control and takes `corners`.
    pub fn lift(&self, corners: Corners) -> Element {
        self.lift_in(corners, Gaps::new_all(0.0))
    }

    /// [`LiquidPress::lift`] for a control with `padding`.
    pub fn lift_in(&self, corners: Corners, padding: Gaps) -> Element {
        let press = self.press;
        let lifted = press.active();
        // Sized from the control as `attach` measured it; laid out from inside its padding, so reaching back out.
        let (width, height) = press.size();
        rect()
            .position(Position::new_absolute().top(-padding.top()).left(-padding.left()))
            .width(Size::px(width))
            .height(Size::px(height))
            .interactive(Interactive::No)
            // Freya paints by depth: the glass's face is drawn four levels under this, so lowered by five it lands on
            // the control's own background, under its icon and label.
            .layer(UNDER_CONTENT)
            .maybe_child((lifted > 0.0).then(|| {
                Glass::new()
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .corners(corners)
                    // A press is short: measuring what's behind every button would cost more than it shows.
                    .adaptive(false)
                    .pressed_by(press)
                    .presence(lifted)
            }))
            .into_element()
    }
}

/// The frosted glass a floating surface is made of (a menu, popover, panel, dialog, toast), with `radius` corners.
/// Large glass adapts to what's behind it but never flips light and dark: it keeps the theme's.
///
/// Its content keeps the theme's colours, so it never flips light and dark (small glass otherwise would); use
/// [`chip_glass`] for glass whose content takes the glass's own colours. A component that builds what goes on this
/// glass itself takes its colours from [`use_surface_theme`].
pub fn surface_glass(radius: f32) -> Glass {
    Glass::new()
        .variant(GlassVariant::Regular)
        .corner_radius(radius)
        .flips(false)
        .elevated(true)
        .pops_in(true)
        // As clear as the main window's glass (a light wash, about 0.45 at the default transparency) and lightly
        // frosted, with a brighter rim: a surface this large shows the colours of what's behind it and catches the
        // light along its edge, rather than reading as a white card.
        .clarity(SURFACE_CLARITY)
        .tune(GlassTune {
            blur: Some(10.0),
            saturate: Some(1.9),
            rim_shine: Some(0.5),
            ..GlassTune::default()
        })
}

/// The theme for what a component puts on its own [`surface_glass`]. `use_theme` there gives the colours for whatever
/// the glass floats over, as the component isn't on its glass itself: on a dark menu over a white page, shortcuts and
/// icons then nearly had the colour of the glass. Text, icons, lines and status colours are solved for the glass; the
/// accent and what is made of it (highlights, chosen rows) stay the theme's.
pub fn use_surface_theme() -> ResolvedTheme {
    // `ink_enabled()` is a process-wide `OnceLock<bool>`, so branching before hooks is invariant for the process
    // lifetime and avoids subscribing every surface component to `ThemeContext` + cloning `ResolvedTheme` only to drop it.
    if !crate::ui::liquid_glass::ink::ink_enabled() {
        return use_theme();
    }
    let raw = use_raw_theme();
    let tokens = use_glass_tokens();
    let appearance = use_glass_appearance();

    type SurfaceKey = (
        bool,
        crate::ui::theme::SemanticColors,
        crate::ui::theme::SemanticColors,
        crate::ui::liquid_glass::GlassScheme,
        bool,
        u32,
        bool,
        bool,
        bool,
    );
    thread_local! {
        static SURFACE_MEMO: std::cell::RefCell<Vec<(SurfaceKey, ResolvedTheme)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let key: SurfaceKey = (
        raw.scheme.is_dark(),
        raw.colors,
        raw.other_scheme,
        tokens.scheme,
        appearance.increase_contrast,
        appearance.tinting.to_bits(),
        appearance.reduce_transparency,
        appearance.adaptive,
        appearance.window_focused,
    );
    if let Some(cached) = SURFACE_MEMO.with(|memo| {
        let mut memo = memo.borrow_mut();
        let pos = memo.iter().position(|(k, _)| *k == key)?;
        if pos != 0 {
            let entry = memo.remove(pos);
            let out = entry.1.clone();
            memo.insert(0, entry);
            Some(out)
        } else {
            Some(memo[0].1.clone())
        }
    }) {
        return cached;
    }

    let tokens = if appearance.increase_contrast {
        tokens.contrasted()
    } else {
        tokens
    };
    let mut theme = adapted_for(&raw, &surface_glass(0.0).steady_ink(&tokens, &appearance));
    let own = if theme.scheme == raw.scheme {
        raw.colors
    } else {
        raw.other_scheme
    };
    let colours = &mut theme.colors;
    colours.accent = own.accent;
    colours.text_on_accent = own.text_on_accent;
    colours.ink = own.ink;
    colours.selection = own.selection;
    colours.hover = own.hover;
    colours.focus_ring = own.focus_ring;
    SURFACE_MEMO.with(|memo| {
        let mut memo = memo.borrow_mut();
        memo.truncate(7);
        memo.insert(0, (key, theme.clone()));
    });
    theme
}

/// Small glass for a button or capsule floating over the window or a page: it flips light and dark with what's
/// behind it, and whatever's on it in [`crate::ui::liquid_glass::GlassText`] / [`crate::ui::liquid_glass::GlassIcon`]
/// flips with it.
pub fn chip_glass() -> Glass {
    Glass::new().variant(GlassVariant::Default).interactive(true)
}

/// The glass a control lifts into while it's pressed, as a child of its own: for controls built where a hook can't
/// be called (rows made in a loop, buttons in a closure). Put it first among the control's children; the control
/// keeps its own press, hover and keyboard handlers.
///
/// A transparent layer over the control takes the pointer's press (and passes it on: the click still reaches the
/// control), and the glass is drawn under the control's content, lit, grown and stretched with the press. Only for a
/// control with no other control inside it, which the layer would cover.
#[derive(Clone, PartialEq)]
pub struct PressLift {
    corners: Corners,
    padding: Gaps,
    key: DiffKey,
}

impl KeyExt for PressLift {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl PressLift {
    pub fn new(corners: Corners) -> Self {
        Self {
            corners,
            padding: Gaps::new_all(0.0),
            key: DiffKey::None,
        }
    }

    /// The control's padding, so the glass covers its whole box.
    pub fn padding(mut self, padding: Gaps) -> Self {
        self.padding = padding;
        self
    }
}

/// How high the press layer stands over the control, above anything a control draws inside itself.
const OVER_CONTENT: i16 = 8;

impl Component for PressLift {
    fn render(&self) -> impl IntoElement {
        let flex = !use_glass_appearance().reduce_motion;
        let press = use_press(true, flex);
        let lifted = press.active();
        let (sx, sy) = press.scale((1.0, 1.0));
        let (sx, sy) = (sx.clamp(0.85, MOST_GROWTH), sy.clamp(0.85, MOST_GROWTH));
        let (tx, ty) = press.translate();

        let mut glass_layer = rect()
            .position(Position::new_absolute().top(0.0).left(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .interactive(Interactive::No)
            // From over the content down to the control's own background: the face is drawn four levels under this.
            .layer(Layer::Relative(-OVER_CONTENT - 6))
            .maybe_child((lifted > 0.0).then(|| {
                Glass::new()
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .corners(self.corners)
                    .adaptive(false)
                    .pressed_by(press)
                    .presence(lifted)
            }));
        if flex && (sx, sy) != (1.0, 1.0) {
            glass_layer = glass_layer.scale((sx, sy));
        }
        if flex && (tx, ty) != (0.0, 0.0) {
            glass_layer = glass_layer.offset_x(tx).offset_y(ty);
        }

        full_box(self.padding)
            .layer(Layer::Relative(OVER_CONTENT))
            .cursor(CursorIcon::Pointer)
            .on_sized(move |event: Event<SizedEventData>| {
                press.note_size((event.area.width(), event.area.height()));
            })
            .on_pointer_down(move |event: Event<PointerEventData>| {
                let global = event.global_location();
                let local = event.element_location();
                press.begin((global.x as f32, global.y as f32), (local.x as f32, local.y as f32));
            })
            .on_global_pointer_move(move |event: Event<PointerEventData>| {
                let global = event.global_location();
                press.follow((global.x as f32, global.y as f32));
            })
            .on_global_pointer_up(move |_: Event<PointerEventData>| press.release())
            .child(glass_layer)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Whether a popup that's mounted only while open should still be mounted: for a short while after it closes too,
/// so its glass (given `.shown(open)`) can dematerialize instead of vanishing. Call at the top level of `render`.
pub fn use_glass_linger(open: bool) -> bool {
    let mut lingering = use_state(|| false);
    let mut was_open = use_state(|| open);
    let mut generation = use_state(|| 0u64);
    if *was_open.peek() != open {
        was_open.set(open);
        let next = generation.peek().wrapping_add(1);
        generation.set(next);
        if open {
            lingering.set(false);
        } else {
            lingering.set(true);
            // Glass dematerializes over 0.26s; slowed with glass's motion when it is.
            let wait = std::time::Duration::from_secs_f32(0.32 / crate::ui::liquid_glass::motion::time_scale());
            spawn(async move {
                timer(wait).await;
                if *generation.peek() == next {
                    lingering.set(false);
                }
            });
        }
    }
    open || *lingering.read()
}

/// [`use_glass_linger`] for a list of popups (a stack of toasts): an item that leaves stays in the list, flagged
/// `false`, at the place it had, while its glass (given `.shown(flag)`) dematerializes. Items keep their order.
pub fn use_glass_linger_list<T, K>(items: &[T], key: impl Fn(&T) -> K) -> Vec<(T, bool)>
where
    T: Clone + PartialEq + 'static,
    K: Clone + PartialEq + 'static,
{
    let mut leaving = use_state(Vec::<(K, T, usize)>::new);
    let mut last = use_state(Vec::<T>::new);
    if last.peek().as_slice() != items {
        let now: Vec<K> = items.iter().map(&key).collect();
        let gone: Vec<(K, T, usize)> = last
            .peek()
            .iter()
            .enumerate()
            .filter_map(|(pos, old)| {
                let k = key(old);
                (!now.contains(&k)).then(|| (k, old.clone(), pos))
            })
            .collect();
        let returned = leaving.peek().iter().any(|(k, _, _)| now.contains(k));
        if !gone.is_empty() || returned {
            let gone_keys: Vec<K> = gone.iter().map(|(k, _, _)| k.clone()).collect();
            {
                let mut list = leaving.write();
                list.retain(|(k, _, _)| !now.contains(k));
                list.extend(gone);
            }
            if !gone_keys.is_empty() {
                // Glass dematerializes over 0.26s; slowed with glass's motion when it is.
                let wait = std::time::Duration::from_secs_f32(0.32 / crate::ui::liquid_glass::motion::time_scale());
                spawn(async move {
                    timer(wait).await;
                    leaving.write().retain(|(k, _, _)| !gone_keys.contains(k));
                });
            }
        }
        last.set(items.to_vec());
    }
    let mut out: Vec<(T, bool)> = items.iter().cloned().map(|item| (item, true)).collect();
    for (_, item, pos) in leaving.read().iter() {
        let at = (*pos).min(out.len());
        out.insert(at, (item.clone(), false));
    }
    out
}

/// The press lift as a wrapper around a control of any size: it measures itself (an auto-sized row included, which
/// [`PressLift`] can't), takes the press as it bubbles up from anything inside (so buttons inside a row keep
/// working), and draws the glass under the control, sized to it.
#[derive(Clone, PartialEq)]
pub struct PressWrap {
    corners: Corners,
    width: Size,
    height: Size,
    position: Option<Position>,
    layer: Option<Layer>,
    margin: Option<Gaps>,
    children: Vec<Element>,
    key: DiffKey,
}

impl ChildrenExt for PressWrap {
    fn children_mut(&mut self) -> &mut Vec<Element> {
        &mut self.children
    }
}

impl KeyExt for PressWrap {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl PressWrap {
    pub fn new(corners: Corners) -> Self {
        Self {
            corners,
            width: Size::auto(),
            height: Size::auto(),
            position: None,
            layer: None,
            margin: None,
            children: Vec::new(),
            key: DiffKey::None,
        }
    }

    /// Where the control is placed, when it isn't in the flow: the wrapper takes its place, so the control keeps it.
    pub fn position(mut self, position: Position) -> Self {
        self.position = Some(position);
        self
    }

    /// The control's paint layer, taken by the wrapper.
    pub fn layer(mut self, layer: Layer) -> Self {
        self.layer = Some(layer);
        self
    }

    /// The control's margin, taken by the wrapper.
    pub fn margin(mut self, margin: impl Into<Gaps>) -> Self {
        self.margin = Some(margin.into());
        self
    }

    /// The control's width when it fills or flexes (the control inside then fills the wrapper).
    pub fn width(mut self, width: Size) -> Self {
        self.width = width;
        self
    }

    pub fn height(mut self, height: Size) -> Self {
        self.height = height;
        self
    }
}

impl Component for PressWrap {
    fn render(&self) -> impl IntoElement {
        let flex = !use_glass_appearance().reduce_motion;
        let press = use_press(true, flex);
        let lifted = press.active();
        let (width, height) = press.size();
        let (sx, sy) = press.scale((1.0, 1.0));
        let (sx, sy) = (sx.clamp(0.85, MOST_GROWTH), sy.clamp(0.85, MOST_GROWTH));
        let (tx, ty) = press.translate();

        let glass_layer = rect()
            .position(Position::new_absolute().top(0.0).left(0.0))
            .width(Size::px(width))
            .height(Size::px(height))
            .interactive(Interactive::No)
            // The glass's face lands on the control's own layer, over its fill and under its content.
            .layer(Layer::Relative(-4))
            .maybe_child((lifted > 0.0).then(|| {
                Glass::new()
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .corners(self.corners)
                    .adaptive(false)
                    .pressed_by(press)
                    .presence(lifted)
            }));

        let mut wrapper = rect().width(self.width.clone()).height(self.height.clone());
        if let Some(position) = self.position.clone() {
            wrapper = wrapper.position(position);
        }
        if let Some(layer) = self.layer {
            wrapper = wrapper.layer(layer);
        }
        if let Some(margin) = self.margin {
            wrapper = wrapper.margin(margin);
        }
        let mut wrapper = wrapper
            .on_sized(move |event: Event<SizedEventData>| {
                press.note_size((event.area.width(), event.area.height()));
            })
            .on_pointer_down(move |event: Event<PointerEventData>| {
                let global = event.global_location();
                let local = event.element_location();
                press.begin((global.x as f32, global.y as f32), (local.x as f32, local.y as f32));
            })
            .on_global_pointer_move(move |event: Event<PointerEventData>| {
                let global = event.global_location();
                press.follow((global.x as f32, global.y as f32));
            })
            .on_global_pointer_up(move |_: Event<PointerEventData>| press.release())
            .child(glass_layer)
            .children(self.children.clone());
        if flex && (sx, sy) != (1.0, 1.0) {
            wrapper = wrapper.scale((sx, sy));
        }
        if flex && (tx, ty) != (0.0, 0.0) {
            wrapper = wrapper.offset_x(tx).offset_y(ty);
        }
        wrapper
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::liquid_glass::ink::{Rgb, wcag_ratio};
    use crate::ui::liquid_glass::{GlassAppearance, GlassTokens, adapt::Adaptation};
    use crate::ui::theme::ink::rgb;

    /// On a dark menu over a white page, shortcuts and icons nearly had the colour of the glass.
    #[test]
    fn text_on_surface_glass_reads_over_any_page() {
        let appearance = GlassAppearance::default();
        for dark in [false, true] {
            let raw = ResolvedTheme::resolve(&zendia_browser_core::model::ThemeSettings::default(), dark);
            let tokens = if dark { GlassTokens::DARK } else { GlassTokens::LIGHT };
            let glass = surface_glass(12.0);
            let theme = adapted_for(&raw, &glass.steady_ink(&tokens, &appearance));
            assert_eq!(theme.scheme, raw.scheme);
            for step in 0..=20 {
                let page = step as f32 / 20.0;
                let behind = Adaptation {
                    light: page,
                    darkest: page,
                    lightest: page,
                    active: true,
                    ..Adaptation::fixed(tokens.scheme)
                };
                let [r, g, b, a] = glass
                    .resting_material(&tokens, &appearance)
                    .adapted(&behind)
                    .tint
                    .unit();
                let seen = Rgb::new(page, page, page).under(Rgb::new(r, g, b), a);
                for (colour, least) in [(theme.colors.text, 5.5), (theme.colors.text_muted, 3.5)] {
                    let ratio = wcag_ratio(rgb(colour), seen);
                    assert!(ratio >= least, "{colour:?} over {page} reaches {ratio} (dark {dark})");
                }
            }
        }
    }
}
