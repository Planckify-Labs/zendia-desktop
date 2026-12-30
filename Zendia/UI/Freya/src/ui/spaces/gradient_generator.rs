/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The space colour picker (`#PanelUI-zen-gradient-generator`), on control tiles (`LiquidGlassEverywhere.md`, "The
//! space colour picker"):
//!
//! - the wheel: every colour a dot can have, painted where the dot has it, with light and dark at its left and what can
//!   be done with the dots at its right;
//! - ready-made colours, a page at a time;
//! - the texture, and two sliders for how strong the colour and the texture are.
//!
//! What is changed shows on the window as it changes.

use crate::ui::chrome::menus::state::clamp_popup_origin;
use crate::ui::core_view::{CoreView, use_core};
use crate::ui::downloads::fields::WellField;
use crate::ui::kit::animated_icon::{AnimatedIcon, IconAnimation, IconEvent};
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::reveal::Reveal;
use crate::ui::kit::tile::{Plate, plate_color, plate_edge, well_color};
use crate::ui::kit::{
    CapsuleButton, FillSlider, Icon, IconSize, KitTooltip, TILE_GAP, TILE_RADIUS, Tile, focus_ring_border,
    surface_glass, use_interactive_feedback, use_vivid,
};
use crate::ui::liquid_glass::Corners;
use crate::ui::liquid_glass::motion::tokens as feel;
use crate::ui::liquid_glass::skia::image_from_premul;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::liquid_glass::use_glass_appearance;
use crate::ui::spaces::state::{SpaceEditingState, try_use_space_editing_state};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, ThemeRole, motion, use_theme};
use crate::ui::vim::use_vim_colour_warning;
use freya::animation::*;
use freya::engine::prelude::{Canvas, Paint, PaintStyle, PathBuilder, Rect as SkRect, SkColor, SkPoint};
use freya::prelude::*;
use skia_safe::{FilterMode, Image, Matrix, MipmapMode, SamplingOptions, TileMode};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{SpaceId, ThemeScheme};
use zendia_browser_core::space_appearance::{
    DEFAULT_TEXTURE_AMOUNT, DotColorMode, GRADIENT_PRESET_PAGES, GradientDot, GradientPreset, MAX_GRADIENT_DOTS,
    MAX_GRADIENT_OPACITY, MIN_GRADIENT_OPACITY, PAD_COORD_SIZE, SpaceAppearance, SpaceColorScheme, TEXTURE_STEPS,
    TextureKind, color_from_pad_position, layer_intensity,
};

/// Parses a `#RGB` or `#RRGGBB` hex string into `(r, g, b)` (`GRD-03`).
pub fn parse_custom_hex_color(raw: &str) -> Option<(u8, u8, u8)> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() == 6 {
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some((r, g, b))
    } else if hex.len() == 3 {
        let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
        let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
        let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
        Some((r, g, b))
    } else {
        None
    }
}

/// Zen's `--panel-width`.
pub const GRADIENT_PANEL_WIDTH: f32 = 364.0;
const PANEL_PADDING: f32 = 10.0;
const INNER_WIDTH: f32 = GRADIENT_PANEL_WIDTH - PANEL_PADDING * 2.0;
/// The panel's height until it has been measured.
const PANEL_HEIGHT: f32 = 526.0;
/// Across the colour wheel. A dot's place in it is `PAD_COORD_SIZE` across.
const WHEEL: f32 = 216.0;
const WHEEL_SCALE: f32 = WHEEL / PAD_COORD_SIZE;
const WHEEL_BUTTON: f32 = 34.0;
const SWATCH: f32 = 28.0;
const SAMPLE: f32 = 40.0;
const SLIDER: (f32, f32) = (74.0, 128.0);
/// Under a slider: the gap to its name, and the name.
const SLIDER_NAME: f32 = 20.0;
/// How many settings the strength of the colour has, 0% and 100% among them.
const STRENGTH_STEPS: usize = 21;
/// How far an arrow key moves a dot.
const DOT_STEP: f32 = 6.0;

/// What is being given colours: a space, or the one being made, which has them as a draft.
#[derive(Clone, PartialEq)]
struct Target {
    core: CoreView,
    space_id: Option<SpaceId>,
    draft: Option<State<SpaceAppearance>>,
}

impl Target {
    /// Takes `next` in a draft, or else sends `command`.
    fn change(&self, next: SpaceAppearance, command: impl FnOnce(Option<SpaceId>) -> Command) {
        if let Some(mut draft) = self.draft {
            draft.set(next);
        } else {
            self.core.invoke_or_log(command(self.space_id));
        }
    }

    fn set(&self, next: SpaceAppearance) {
        self.change(next.clone(), |space_id| Command::SpaceAppearanceSet {
            space_id,
            appearance: next,
        });
    }

    fn set_scheme(&self, now: &SpaceAppearance, scheme: SpaceColorScheme) {
        let mut next = now.clone();
        next.scheme = scheme;
        self.change(next, |space_id| Command::SpaceAppearanceSetScheme { space_id, scheme });
        if self.draft.is_some() {
            self.core.invoke_or_log(Command::ThemeSet {
                scheme: Some(scheme.to_theme_scheme()),
                overrides: None,
            });
        }
    }

    fn cycle_harmony(&self, now: &SpaceAppearance) {
        let mut next = now.clone();
        next.cycle_harmony();
        self.change(next, |space_id| Command::SpaceAppearanceCycleHarmony { space_id });
    }

    fn apply_preset(&self, now: &SpaceAppearance, page: usize, index: usize) {
        let Some(mut next) = SpaceAppearance::from_preset(page, index) else {
            return;
        };
        next.opacity = now.opacity;
        next.texture_kind = now.texture_kind;
        next.texture_amount = now.texture_amount;
        next.scheme = now.scheme;
        next.profile = now.profile.clone();
        self.change(next, |space_id| Command::SpaceAppearanceApplyPreset {
            space_id,
            page,
            index,
        });
    }

    fn set_opacity(&self, now: &SpaceAppearance, opacity: f32) {
        let opacity = opacity.clamp(MIN_GRADIENT_OPACITY, MAX_GRADIENT_OPACITY);
        let mut next = now.clone();
        next.set_opacity(opacity);
        self.change(next, |space_id| Command::SpaceAppearanceSetOpacity {
            space_id,
            opacity,
        });
    }

    /// Sets how much texture there is. The first of it is grain.
    fn set_texture_amount(&self, now: &SpaceAppearance, amount: f32) {
        let kind = match now.texture_kind {
            TextureKind::None if amount > 0.0 => TextureKind::Grain,
            kind => kind,
        };
        let mut next = now.clone();
        next.set_texture(kind, amount);
        self.texture(next);
    }

    /// Puts a texture on, as strong as the one before it.
    fn set_texture_kind(&self, now: &SpaceAppearance, kind: TextureKind) {
        self.texture(with_texture(now, kind));
    }

    fn cycle_texture(&self, now: &SpaceAppearance, forward: bool) {
        let mut next = now.clone();
        next.cycle_texture(forward);
        self.texture(next);
    }

    fn texture(&self, next: SpaceAppearance) {
        let (kind, amount) = (next.texture_kind, next.texture_amount);
        self.change(next, |space_id| Command::SpaceAppearanceSetTexture {
            space_id,
            kind,
            amount,
        });
    }
}

/// `now` with another texture on. One that comes on after none is strong enough to see.
fn with_texture(now: &SpaceAppearance, kind: TextureKind) -> SpaceAppearance {
    let amount = if now.texture_amount > 0.0 {
        now.texture_amount
    } else {
        DEFAULT_TEXTURE_AMOUNT
    };
    let mut next = now.clone();
    next.set_texture(kind, amount);
    next
}

/// Window-root overlay rendering [`GradientGeneratorCard`] when `SpaceEditingState::theme_picker_open` is true.
#[derive(Clone, PartialEq)]
pub struct GradientGeneratorOverlay;

impl Component for GradientGeneratorOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let editing = try_use_space_editing_state();
        // It grows with the custom colours, and moves up where there is no room for them.
        let mut height = use_state(|| PANEL_HEIGHT);
        let is_open = editing.is_some_and(|s| *s.theme_picker_open.read());

        if !is_open {
            return rect().into_element();
        }
        let editing = editing.expect("checked above");
        let for_draft = *editing.theme_picker_for_draft.read();
        let target_space_id = *editing.theme_picker_space_id.read();
        let anchor = *editing.theme_picker_anchor.read();

        let (appearance, resolved_space_id) = if for_draft {
            (editing.draft_appearance.read().clone(), None)
        } else {
            let model = core.read_slices(crate::ui::core_view::SliceMask::SPACES);
            let sid = target_space_id
                .or(model.active_space)
                .or_else(|| model.spaces.first().map(|s| s.id));
            let app = sid.map(|id| model.space_appearance(id)).unwrap_or_default();
            (app, sid)
        };

        let root_size = *Platform::get().current_window().root_size.read();
        let window_size = (root_size.width.max(400.0), root_size.height.max(540.0));
        let (x, y) = clamp_popup_origin(anchor, (GRADIENT_PANEL_WIDTH, *height.read()), window_size, 12.0);

        let esc_core = core.clone();
        let scrim_core = core.clone();

        rect()
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .position(Position::new_global().left(0.0).top(0.0))
            .width(Size::window_percent(100.0))
            .height(Size::window_percent(100.0))
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if matches!(e.key, Key::Named(NamedKey::Escape)) {
                    e.stop_propagation();
                    esc_core.invoke_or_log(Command::ThemePickerClose);
                }
            })
            .child(
                rect()
                    .position(Position::new_global().left(0.0).top(0.0))
                    .width(Size::window_percent(100.0))
                    .height(Size::window_percent(100.0))
                    .on_mouse_down(move |_| {
                        scrim_core.invoke_or_log(Command::ThemePickerClose);
                    }),
            )
            .child(
                rect()
                    .position(Position::new_global().left(x).top(y))
                    .on_sized(move |e: Event<SizedEventData>| {
                        let measured = e.area.height();
                        if measured > 0.0 && (*height.peek() - measured).abs() > 0.5 {
                            height.set(measured);
                        }
                    })
                    .child(GradientGeneratorCard {
                        appearance,
                        space_id: resolved_space_id,
                        for_draft,
                        editing: Some(editing),
                        key: DiffKey::from(&"gradient-generator-popup"),
                    }),
            )
            .into_element()
    }
}

/// The panel itself, in [`GradientGeneratorOverlay`] and in the gallery.
#[derive(Clone, PartialEq)]
pub struct GradientGeneratorCard {
    pub appearance: SpaceAppearance,
    pub space_id: Option<SpaceId>,
    pub for_draft: bool,
    pub editing: Option<SpaceEditingState>,
    pub key: DiffKey,
}

impl KeyExt for GradientGeneratorCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl GradientGeneratorCard {
    pub fn standalone(appearance: SpaceAppearance, space_id: Option<SpaceId>) -> Self {
        Self {
            appearance,
            space_id,
            for_draft: false,
            editing: None,
            key: DiffKey::None,
        }
    }
}

impl Component for GradientGeneratorCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let draft = self
            .editing
            .filter(|_| self.for_draft)
            .map(|editing| editing.draft_appearance);
        // The tiles are a component of their own, so they read the ink of the glass they lie on.
        surface_glass(TILE_RADIUS + PANEL_PADDING).child(PickerTiles {
            appearance: self.appearance.clone(),
            target: Target {
                core,
                space_id: self.space_id,
                draft,
            },
            shared_page: self.editing.map(|editing| editing.preset_page),
        })
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// What the panel holds.
#[derive(Clone, PartialEq)]
struct PickerTiles {
    appearance: SpaceAppearance,
    target: Target,
    /// The page of ready-made colours, where it outlives the panel.
    shared_page: Option<State<usize>>,
}

impl Component for PickerTiles {
    fn render(&self) -> impl IntoElement {
        let warning = use_vim_colour_warning();
        let mut custom_open = use_state(|| false);
        let own_page = use_state(|| 0usize);

        let now = &self.appearance;
        let target = &self.target;
        let dots = now.dots.len();

        // The scheme in use, where the space follows the window's.
        let scheme = match now.scheme {
            SpaceColorScheme::Auto => match target
                .core
                .read_slices(crate::ui::core_view::SliceMask::THEME)
                .theme
                .scheme
            {
                ThemeScheme::System => SpaceColorScheme::Auto,
                ThemeScheme::Light => SpaceColorScheme::Light,
                ThemeScheme::Dark => SpaceColorScheme::Dark,
            },
            explicit => explicit,
        };
        let schemes = SpaceColorScheme::ALL.into_iter().map(|option| {
            let (target, now) = (target.clone(), now.clone());
            WheelButton {
                icon: match option {
                    SpaceColorScheme::Auto => "auto-appearance",
                    SpaceColorScheme::Light => "light",
                    SpaceColorScheme::Dark => "dark",
                },
                name: format!("{} color scheme", option.label()),
                chosen: Some(scheme == option),
                disabled: false,
                on_press: EventHandler::new(move |_| target.set_scheme(&now, option)),
            }
            .into_element()
        });

        let edit = |change: fn(&mut SpaceAppearance)| {
            let (target, now) = (target.clone(), now.clone());
            EventHandler::new(move |_| {
                let mut next = now.clone();
                change(&mut next);
                target.set(next);
            })
        };
        let harmony = {
            let (target, now) = (target.clone(), now.clone());
            EventHandler::new(move |_| target.cycle_harmony(&now))
        };
        let actions = [
            WheelButton {
                icon: "add-color",
                name: "Add color dot".to_string(),
                chosen: None,
                disabled: dots == 0 || dots >= MAX_GRADIENT_DOTS,
                on_press: edit(|next| next.add_dot(None)),
            },
            WheelButton {
                icon: "remove-color",
                name: "Remove color dot".to_string(),
                chosen: None,
                disabled: dots == 0,
                on_press: edit(|next| next.remove_dot(None)),
            },
            WheelButton {
                icon: "harmony",
                name: format!("Cycle color harmony ({})", now.harmony.label()),
                chosen: None,
                disabled: dots < 2,
                on_press: harmony,
            },
            WheelButton {
                icon: "code",
                name: "Toggle custom hex color input".to_string(),
                chosen: Some(custom_open()),
                disabled: false,
                on_press: EventHandler::new(move |_| custom_open.toggle()),
            },
        ];
        let column = |buttons: Vec<Element>| {
            rect()
                .width(Size::flex(1.0))
                .height(Size::px(WHEEL))
                .center()
                .spacing(12.0)
                .children(buttons)
        };

        rect()
            .a11y_role(AccessibilityRole::Dialog)
            .a11y_alt("Space theme gradient generator")
            .width(Size::px(GRADIENT_PANEL_WIDTH))
            .padding(Gaps::new_all(PANEL_PADDING))
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(TILE_GAP)
                    .child(
                        Tile::new().padding(Gaps::new(14.0, 0.0, 14.0, 0.0)).child(
                            rect()
                                .width(Size::fill())
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .child(column(schemes.collect()))
                                .child(ColourWheel {
                                    appearance: now.clone(),
                                    target: target.clone(),
                                })
                                .child(column(actions.map(IntoElement::into_element).to_vec())),
                        ),
                    )
                    .maybe_child(warning)
                    .child(Presets {
                        appearance: now.clone(),
                        target: target.clone(),
                        page: self.shared_page.unwrap_or(own_page),
                    })
                    .child(Strengths {
                        appearance: now.clone(),
                        target: target.clone(),
                    }),
            )
            // Under the rest, with its gap: it has no height while it is closed.
            .child(
                Reveal::new(custom_open()).child(
                    rect()
                        .width(Size::px(INNER_WIDTH))
                        .padding(Gaps::new(TILE_GAP, 0.0, 0.0, 0.0))
                        .child(CustomColours {
                            appearance: now.clone(),
                            target: target.clone(),
                        }),
                ),
            )
    }
}

/// The wheel of every colour a dot can have, and the dots. A press puts the first dot there, or moves it there.
#[derive(Clone, PartialEq)]
struct ColourWheel {
    appearance: SpaceAppearance,
    target: Target,
}

impl Component for ColourWheel {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut origin = use_state(|| (0.0f32, 0.0f32));
        let mut dragging = use_state(|| false);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        // The colours are those of the first dot: a preset may keep to one lightness, or to greys.
        let (mode, lightness) = self
            .appearance
            .dots
            .first()
            .map_or((DotColorMode::Standard, 50.0), |dot| (dot.mode, dot.lightness));
        let wheel = use_wheel_image(mode, lightness);
        let painter = RenderCallback::new(move |ctx| {
            if let (RenderTarget::Background { canvas, .. }, Some(wheel)) = (&mut ctx.target, &wheel) {
                paint_wheel(canvas, ctx.size.width, wheel);
            }
        });

        let is_dragging = dragging();
        let dots: Vec<Element> = self
            .appearance
            .dots
            .iter()
            .map(|dot| {
                let (target, now, id) = (self.target.clone(), self.appearance.clone(), dot.id);
                PadColorDot {
                    dot: dot.clone(),
                    is_dragging: is_dragging && dot.is_primary,
                    on_drag_start: EventHandler::new(move |()| {
                        a11y_id.request_focus();
                        dragging.set(true);
                    }),
                    on_remove: EventHandler::new(move |_| {
                        let mut next = now.clone();
                        next.remove_dot(Some(id));
                        target.set(next);
                    }),
                    key: DiffKey::from(&dot.id),
                }
                .into_element()
            })
            .collect();

        // From the pointer to where a dot is kept.
        let place = move |e: &Event<PointerEventData>| {
            let (left, top) = *origin.peek();
            (
                (e.global_location().x as f32 - left) / WHEEL_SCALE,
                (e.global_location().y as f32 - top) / WHEEL_SCALE,
            )
        };
        let put = {
            let (target, now) = (self.target.clone(), self.appearance.clone());
            move |x: f32, y: f32| {
                let mut next = now.clone();
                if next.dots.is_empty() {
                    next.add_dot(Some((x, y)));
                } else {
                    next.move_primary_dot(x, y);
                }
                target.set(next);
            }
        };
        let put_moved = put.clone();
        let put_key = put.clone();
        let primary = self.appearance.dots.first().map(|dot| (dot.x, dot.y));

        rect()
            .a11y_id(a11y_id)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Group)
            .a11y_alt("Gradient color pad")
            .width(Size::px(WHEEL))
            .height(Size::px(WHEEL))
            .corner_radius(CornerRadius::new_all(WHEEL / 2.0))
            .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
            .on_sized(move |e: Event<SizedEventData>| {
                origin.set_if_modified((e.area.min_x(), e.area.min_y()));
            })
            .on_pointer_down(move |e: Event<PointerEventData>| {
                if e.button() != Some(MouseButton::Left) {
                    return;
                }
                e.stop_propagation();
                let (x, y) = place(&e);
                let middle = PAD_COORD_SIZE / 2.0;
                if (x - middle).hypot(y - middle) > middle {
                    return;
                }
                // The arrow keys go on from here.
                a11y_id.request_focus();
                put(x, y);
                dragging.set(true);
            })
            .on_global_pointer_move(move |e: Event<PointerEventData>| {
                if *dragging.peek() {
                    let (x, y) = place(&e);
                    put_moved(x, y);
                }
            })
            .on_global_pointer_up(move |_| dragging.set_if_modified(false))
            .on_key_down(move |e: Event<KeyboardEventData>| {
                let (across, down) = match e.key {
                    Key::Named(NamedKey::ArrowLeft) => (-DOT_STEP, 0.0),
                    Key::Named(NamedKey::ArrowRight) => (DOT_STEP, 0.0),
                    Key::Named(NamedKey::ArrowUp) => (0.0, -DOT_STEP),
                    Key::Named(NamedKey::ArrowDown) => (0.0, DOT_STEP),
                    _ => return,
                };
                e.stop_propagation();
                if let Some((x, y)) = primary {
                    put_key(x + across, y + down);
                }
            })
            .child(
                rect()
                    .position(Position::new_absolute().left(0.0).top(0.0))
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .background(Fill::Callback(painter)),
            )
            .children(dots)
            .maybe_child(self.appearance.dots.is_empty().then(|| {
                // A plate of its own: the words would not read on every colour of the wheel.
                rect()
                    .position(Position::new_absolute().left(0.0).top(0.0))
                    .interactive(false)
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .center()
                    .child(
                        rect()
                            .padding(Gaps::new(7.0, 13.0, 7.0, 13.0))
                            .corner_radius(CornerRadius::new_all(16.0))
                            .background(Color::from_argb(190, 18, 20, 28))
                            .child(
                                label()
                                    .text("Click to add a color")
                                    .font_size(12.5)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .max_lines(1)
                                    .color(Color::WHITE),
                            ),
                    )
            }))
    }
}

/// The wheel's picture, painted again only when its colours are other ones.
fn use_wheel_image(mode: DotColorMode, lightness: f32) -> Option<Image> {
    type Painted = Option<((DotColorMode, i32), Option<Image>)>;
    let painted = use_hook(|| Rc::new(RefCell::new(None::<((DotColorMode, i32), Option<Image>)>)));
    // Only one of the ways to colour a dot keeps to a lightness.
    let fixed = match mode {
        DotColorMode::ExplicitLightness => lightness.round() as i32,
        _ => 0,
    };
    let mut painted: std::cell::RefMut<'_, Painted> = painted.borrow_mut();
    match painted.as_ref() {
        Some((of, image)) if *of == (mode, fixed) => image.clone(),
        _ => {
            let side = WHEEL as usize;
            let image = image_from_premul(side, side, &wheel_pixels(side, mode, fixed as f32));
            *painted = Some(((mode, fixed), image.clone()));
            image
        }
    }
}

/// `side` by `side` pixels, each the colour a dot has there.
fn wheel_pixels(side: usize, mode: DotColorMode, lightness: f32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(side * side * 4);
    for row in 0..side {
        for column in 0..side {
            let ((r, g, b), _) =
                color_from_pad_position(column as f32 + 0.5, row as f32 + 0.5, side as f32, mode, lightness);
            pixels.extend([r, g, b, 255]);
        }
    }
    pixels
}

/// Ready-made colours, a page at a time. The wheel of a mouse, or a swipe, turns the pages.
#[derive(Clone, PartialEq)]
struct Presets {
    appearance: SpaceAppearance,
    target: Target,
    page: State<usize>,
}

impl Component for Presets {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let mut page = self.page;
        let last = GRADIENT_PRESET_PAGES.len() - 1;
        let shown = (*page.read()).min(last);

        // A new page comes in from the side it was on.
        let mut slide = use_spring_spec(0.0, feel::MOVE);
        let mut before = use_state(|| shown);
        if *before.peek() != shown {
            let from = if shown > *before.peek() { 1.0 } else { -1.0 };
            before.set(shown);
            if !reduce_motion {
                slide.set(from * 26.0, true, None);
                slide.set(0.0, false, None);
            }
        }

        let mut turn = move |forward: bool| {
            let now = (*page.peek()).min(last);
            page.set_if_modified(if forward {
                (now + 1).min(last)
            } else {
                now.saturating_sub(1)
            });
        };
        let mut turn_back = turn;
        let mut turn_wheel = turn;

        Tile::new()
            .padding(Gaps::new(8.0, 12.0, 12.0, 12.0))
            .spacing(8.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(4.0)
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text(GRADIENT_PRESET_PAGES[shown].label)
                            .font_size(13.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .spacing(4.0)
                            .padding(Gaps::new(0.0, 6.0, 0.0, 0.0))
                            .children((0..=last).map(|index| {
                                rect()
                                    .width(Size::px(5.0))
                                    .height(Size::px(5.0))
                                    .corner_radius(CornerRadius::new_all(2.5))
                                    .background(
                                        theme
                                            .rgba(ThemeRole::Text)
                                            .with_alpha(if index == shown { 0.9 } else { 0.25 })
                                            .to_color(),
                                    )
                                    .into_element()
                            })),
                    )
                    .child(PageButton {
                        forward: false,
                        disabled: shown == 0,
                        on_press: EventHandler::new(move |_| turn_back(false)),
                    })
                    .child(PageButton {
                        forward: true,
                        disabled: shown == last,
                        on_press: EventHandler::new(move |_| turn(true)),
                    }),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(SWATCH))
                    .offset_x(slide.value())
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .main_align(Alignment::SpaceBetween)
                    .on_wheel(move |e: Event<WheelEventData>| {
                        // GRD-02: the wheel or a sideways swipe over the swatches turns the page.
                        let delta = if e.delta_x.abs() >= e.delta_y.abs() {
                            e.delta_x
                        } else {
                            e.delta_y
                        };
                        if delta.abs() >= 0.15 {
                            e.stop_propagation();
                            turn_wheel(delta < 0.0);
                        }
                    })
                    .children(
                        GRADIENT_PRESET_PAGES[shown]
                            .presets
                            .iter()
                            .enumerate()
                            .map(|(index, preset)| {
                                let (target, now) = (self.target.clone(), self.appearance.clone());
                                PresetSwatch {
                                    preset: *preset,
                                    selected: now.preset == Some((shown, index)),
                                    page: shown,
                                    index,
                                    on_press: EventHandler::new(move |_| target.apply_preset(&now, shown, index)),
                                    key: DiffKey::from(&(shown * 32 + index)),
                                }
                                .into_element()
                            }),
                    ),
            )
    }
}

/// The texture to choose, and the sliders of how strong the colour and the texture are.
#[derive(Clone, PartialEq)]
struct Strengths {
    appearance: SpaceAppearance,
    target: Target,
}

impl Component for Strengths {
    fn render(&self) -> impl IntoElement {
        let now = &self.appearance;
        let no_colour = now.dots.is_empty();

        let share = |index: usize| index as f32 / (STRENGTH_STEPS - 1) as f32;
        let strength = (layer_intensity(now.opacity) * (STRENGTH_STEPS - 1) as f32).round() as usize;
        let set_strength = {
            let (target, now) = (self.target.clone(), now.clone());
            move |index: usize| {
                let range = MAX_GRADIENT_OPACITY - MIN_GRADIENT_OPACITY;
                target.set_opacity(&now, MIN_GRADIENT_OPACITY + range * share(index));
            }
        };
        let wheel_strength = set_strength.clone();

        let texture = (now.texture_amount * TEXTURE_STEPS as f32).round() as usize;
        let set_texture = {
            let (target, now) = (self.target.clone(), now.clone());
            move |index: usize| target.set_texture_amount(&now, index as f32 / TEXTURE_STEPS as f32)
        };
        // GRD-02: over the textures, a swipe goes through them and the wheel sets how strong the texture is.
        let wheel_texture = {
            let (target, now, set_texture) = (self.target.clone(), now.clone(), set_texture.clone());
            move |e: Event<WheelEventData>| {
                e.stop_propagation();
                if e.delta_x.abs() >= e.delta_y.abs() && e.delta_x.abs() >= 0.15 {
                    target.cycle_texture(&now, e.delta_x < 0.0);
                } else if let Some(index) = stepped(texture, TEXTURE_STEPS, e.delta_y) {
                    set_texture(index);
                }
            }
        };

        // With none of it, no texture is on, whichever was last.
        let shown_texture = if now.texture_amount > 0.0 {
            now.texture_kind
        } else {
            TextureKind::None
        };
        let samples: Vec<Element> = TextureKind::ALL
            .into_iter()
            .map(|kind| {
                let (target, now) = (self.target.clone(), now.clone());
                TextureSample {
                    kind,
                    chosen: shown_texture == kind,
                    on_press: EventHandler::new(move |_| target.set_texture_kind(&now, kind)),
                }
                .into_element()
            })
            .collect();
        let row = |samples: &[Element]| {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .main_align(Alignment::center())
                .children(samples.to_vec())
                .into_element()
        };

        rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .spacing(TILE_GAP)
            .child(
                Tile::new()
                    .width(Size::flex(1.0))
                    .height(Size::px(SLIDER.1 + SLIDER_NAME))
                    .padding(Gaps::new_all(8.0))
                    .child(
                        rect()
                            .a11y_role(AccessibilityRole::RadioGroup)
                            .a11y_alt("Texture")
                            .width(Size::fill())
                            .height(Size::fill())
                            .center()
                            .spacing(8.0)
                            .on_wheel(wheel_texture.clone())
                            .child(row(&samples[..3]))
                            .child(row(&samples[3..])),
                    ),
            )
            .child(
                rect()
                    .on_wheel(move |e: Event<WheelEventData>| {
                        e.stop_propagation();
                        if let Some(index) = stepped(strength, STRENGTH_STEPS - 1, e.delta_y).filter(|_| !no_colour) {
                            wheel_strength(index);
                        }
                    })
                    .child(
                        FillSlider::new(
                            "tint",
                            "Strength",
                            (0..STRENGTH_STEPS)
                                .map(|index| format!("{}%", (share(index) * 100.0).round()))
                                .collect(),
                            strength,
                            set_strength,
                        )
                        .live(true)
                        .disabled(no_colour)
                        .size(SLIDER.0, SLIDER.1),
                    ),
            )
            .child(
                rect().on_wheel(wheel_texture).child(
                    FillSlider::new(
                        "texture",
                        "Texture",
                        (0..=TEXTURE_STEPS)
                            .map(|index| match index {
                                0 => "Off".to_string(),
                                _ => format!("{}%", (index as f32 / TEXTURE_STEPS as f32 * 100.0).round()),
                            })
                            .collect(),
                        texture,
                        set_texture,
                    )
                    .live(true)
                    .empty_when_zero(true)
                    .size(SLIDER.0, SLIDER.1),
                ),
            )
    }
}

/// One step up or down from `index` for a turn of the mouse's wheel, unless it is at the end already.
fn stepped(index: usize, last: usize, delta: f64) -> Option<usize> {
    if delta.abs() < 0.15 {
        return None;
    }
    let next = if delta > 0.0 {
        (index + 1).min(last)
    } else {
        index.saturating_sub(1)
    };
    (next != index).then_some(next)
}

/// GRD-03: a colour by its hex code, and the ones typed before, to use again or remove.
#[derive(Clone, PartialEq)]
struct CustomColours {
    appearance: SpaceAppearance,
    target: Target,
}

impl Component for CustomColours {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut draft = use_state(String::new);
        let mut colours = use_state(Vec::<(u8, u8, u8)>::new);

        // The first dot takes the colour, in the middle of the wheel's upper half if there is none yet.
        let apply = {
            let (target, now) = (self.target.clone(), self.appearance.clone());
            move |rgb: (u8, u8, u8)| {
                let mut next = now.clone();
                if next.dots.is_empty() {
                    next.add_dot(Some((180.0, 140.0)));
                }
                if let Some(first) = next.dots.first_mut() {
                    first.rgb = rgb;
                }
                target.set(next);
            }
        };
        let add = {
            let apply = apply.clone();
            move || {
                let Some(rgb) = parse_custom_hex_color(&draft.peek()) else {
                    return;
                };
                if !colours.peek().contains(&rgb) {
                    colours.write().push(rgb);
                }
                draft.set(String::new());
                apply(rgb);
            }
        };
        let mut add_typed = add.clone();
        let mut add_pressed = add;

        Tile::new()
            .padding(Gaps::new_all(8.0))
            .spacing(8.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        WellField::new(draft, "Custom hex (#RRGGBB)")
                            .focused()
                            .on_submit(move |_| add_typed()),
                    )
                    .child(
                        CapsuleButton::new("Add", move |_| add_pressed())
                            .icon("add")
                            .height(32.0)
                            .primary(true)
                            .disabled(parse_custom_hex_color(&draft.read()).is_none()),
                    ),
            )
            .maybe_child((!colours.read().is_empty()).then(|| {
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::wrap_spacing(6.0))
                    .spacing(6.0)
                    .children(colours.read().iter().map(|&rgb| {
                        let apply = apply.clone();
                        let hex = format!("#{:02X}{:02X}{:02X}", rgb.0, rgb.1, rgb.2);
                        rect()
                            .key(hex.clone())
                            .a11y_focusable(true)
                            .a11y_role(AccessibilityRole::Button)
                            .a11y_alt(format!("Use {hex}"))
                            .height(Size::px(28.0))
                            .padding(Gaps::new(0.0, 6.0, 0.0, 7.0))
                            .spacing(6.0)
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .corner_radius(CornerRadius::new_all(14.0))
                            .background(well_color(&theme))
                            .cursor(CursorIcon::Pointer)
                            .on_press(move |e: Event<PressEventData>| {
                                e.stop_propagation();
                                apply(rgb);
                            })
                            .child(
                                rect()
                                    .width(Size::px(15.0))
                                    .height(Size::px(15.0))
                                    .corner_radius(CornerRadius::new_all(7.5))
                                    .background(Color::from_rgb(rgb.0, rgb.1, rgb.2))
                                    .border(
                                        Border::new()
                                            .width(1.5)
                                            .alignment(BorderAlignment::Inner)
                                            .fill(Color::WHITE),
                                    ),
                            )
                            .child(label().text(hex).font_size(11.5).color(theme.color(ThemeRole::Text)))
                            .child(
                                rect()
                                    .a11y_focusable(true)
                                    .a11y_role(AccessibilityRole::Button)
                                    .a11y_alt("Remove custom color")
                                    .width(Size::px(18.0))
                                    .height(Size::px(18.0))
                                    .center()
                                    .on_press(move |e: Event<PressEventData>| {
                                        e.stop_propagation();
                                        colours.write().retain(|colour| *colour != rgb);
                                    })
                                    .child(Icon::new("close").size(IconSize::Small).role(ThemeRole::TextMuted)),
                            )
                            .into_element()
                    }))
            }))
    }
}

/// Procedural surface texture overlay (`Grain`, `Sand`, `Denim`, `Tweed`, `Hexagon`) tiled over the window shell
/// backdrop via a cached seamless Skia shader.
#[derive(Clone, PartialEq)]
pub struct SpaceTextureOverlay {
    pub kind: TextureKind,
    pub amount: f32,
}

impl Component for SpaceTextureOverlay {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let kind = self.kind;
        let amount = self.amount.clamp(0.0, 1.0);
        if kind == TextureKind::None || amount <= 0.005 {
            return rect().into_element();
        }
        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let cb = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_backdrop_texture(canvas, ctx.size.width, ctx.size.height, kind, amount, is_dark);
            }
        });
        rect()
            .position(Position::new_absolute().left(0.0).top(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .interactive(Interactive::No)
            .background(Fill::Callback(cb))
            .into_element()
    }
}

/// A round button beside the wheel. It is green while it is the choice, or what it opens is open.
#[derive(Clone, PartialEq)]
struct WheelButton {
    icon: &'static str,
    name: String,
    chosen: Option<bool>,
    disabled: bool,
    on_press: EventHandler<()>,
}

impl Component for WheelButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let liquid = use_liquid_press(enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let mut presses = use_state(|| 0u64);
        let chosen = self.chosen == Some(true);
        let (background, ink) = if chosen {
            let green = vivid.on;
            (
                feedback.background(
                    green.to_color(),
                    green.with_alpha(0.9).to_color(),
                    green.with_alpha(0.8).to_color(),
                ),
                vivid.ink.to_color(),
            )
        } else {
            (
                feedback.background(
                    well_color(&theme),
                    plate_color(&theme, Plate::Hover),
                    plate_color(&theme, Plate::Open),
                ),
                theme.color(ThemeRole::Text),
            )
        };
        let on_press = self.on_press.clone();
        KitTooltip::new(self.name.clone()).beside(false).child(
            liquid.attach(
                rect()
                    // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                    .child(liquid.lift(Corners::Capsule))
                    .a11y_id(a11y_id)
                    .a11y_enabled(enabled)
                    .a11y_focusable(enabled)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(self.name.clone())
                    .width(Size::px(WHEEL_BUTTON))
                    .height(Size::px(WHEEL_BUTTON))
                    .corner_radius(CornerRadius::new_all(WHEEL_BUTTON / 2.0))
                    .background(background)
                    .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
                    .opacity(if enabled { 1.0 } else { 0.4 })
                    .center()
                    .cursor(if enabled {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    })
                    .on_pointer_over(feedback.on_pointer_over())
                    .on_pointer_out(feedback.on_pointer_out())
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        if enabled {
                            *presses.write() += 1;
                            on_press.call(());
                        }
                    })
                    .on_key_down(|e: Event<KeyboardEventData>| {
                        // Freya turns these into a press; what is around the button must not take them too.
                        if e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " ") {
                            e.stop_propagation();
                        }
                    })
                    .child(
                        AnimatedIcon::new(self.icon)
                            .size(IconSize::Regular)
                            .color(ink)
                            .animation(IconAnimation::Event {
                                trigger: *presses.read(),
                                event: IconEvent::Enable,
                            }),
                    ),
                Some(feedback),
            ),
        )
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.icon)
    }
}

/// A texture as a disc with it on, over its name.
#[derive(Clone, PartialEq)]
struct TextureSample {
    kind: TextureKind,
    chosen: bool,
    on_press: EventHandler<()>,
}

impl Component for TextureSample {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let kind = self.kind;
        let dark = theme.scheme == ResolvedScheme::Dark;
        let painter = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_texture_sample(canvas, ctx.size.width, kind, dark);
            }
        });
        let border = if self.chosen {
            Border::new()
                .width(2.5)
                .alignment(BorderAlignment::Inner)
                .fill(vivid.on.to_color())
        } else {
            plate_edge(&theme)
        };
        let on_press = self.on_press.clone();
        rect()
            .width(Size::px(52.0))
            .cross_align(Alignment::center())
            .spacing(3.0)
            .child(
                liquid.attach(
                    rect()
                        // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                        .child(liquid.lift(Corners::Capsule))
                        .a11y_id(a11y_id)
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::RadioButton)
                        .a11y_alt(format!(
                            "{} texture{}",
                            kind.label(),
                            if self.chosen { " (selected)" } else { "" }
                        ))
                        .width(Size::px(SAMPLE))
                        .height(Size::px(SAMPLE))
                        .corner_radius(CornerRadius::new_all(SAMPLE / 2.0))
                        .background(feedback.background(
                            well_color(&theme),
                            plate_color(&theme, Plate::Hover),
                            plate_color(&theme, Plate::Open),
                        ))
                        .border(focus_ring_border(focus() == Focus::Keyboard, &theme, border))
                        .cursor(CursorIcon::Pointer)
                        .on_pointer_over(feedback.on_pointer_over())
                        .on_pointer_out(feedback.on_pointer_out())
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            on_press.call(());
                        })
                        .on_key_down(|e: Event<KeyboardEventData>| {
                            if e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " ") {
                                e.stop_propagation();
                            }
                        })
                        .child(
                            rect()
                                .interactive(false)
                                .width(Size::fill())
                                .height(Size::fill())
                                .background(Fill::Callback(painter)),
                        ),
                    Some(feedback),
                ),
            )
            .child(
                label()
                    .text(kind.label())
                    .font_size(10.5)
                    .font_weight(FontWeight::MEDIUM)
                    .max_lines(1)
                    .color(theme.color(if self.chosen {
                        ThemeRole::Text
                    } else {
                        ThemeRole::TextMuted
                    })),
            )
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.kind.as_str())
    }
}

#[derive(Clone, PartialEq)]
struct PadColorDot {
    dot: GradientDot,
    is_dragging: bool,
    on_drag_start: EventHandler<()>,
    on_remove: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for PadColorDot {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for PadColorDot {
    fn render(&self) -> impl IntoElement {
        let mut hovered = use_state(|| false);
        let size = if self.dot.is_primary { 32.0 } else { 20.0 };
        let border_w = if self.dot.is_primary { 4.5 } else { 3.0 };
        // Over the very colour it has, also at the wheel's edge.
        let target_left = self.dot.x * WHEEL_SCALE - size * 0.5;
        let target_top = self.dot.y * WHEEL_SCALE - size * 0.5;
        let is_primary = self.dot.is_primary;
        let is_dragging = self.is_dragging;
        let on_drag_start = self.on_drag_start.clone();
        let on_remove = self.on_remove.clone();

        // GRD-01: Spring-interpolate dot coordinates over 400ms on add/remove/harmony/preset changes; snap while dragging.
        let last_pos = use_hook(|| Cell::new((target_left, target_top)));
        let (from_left, from_top) = last_pos.get();
        let pos_key = (target_left.round() as i32, target_top.round() as i32);
        let pos_anim = use_animation_with_dependencies(&pos_key, move |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let dur = if is_dragging {
                Duration::from_millis(1)
            } else {
                motion::GRADIENT_DOT_SPRING
            };
            (
                AnimNum::new(from_left, target_left)
                    .duration(dur)
                    .ease(Ease::Out)
                    .function(motion::ease_out_fn()),
                AnimNum::new(from_top, target_top)
                    .duration(dur)
                    .ease(Ease::Out)
                    .function(motion::ease_out_fn()),
            )
        });
        let (cur_left, cur_top) = if is_dragging {
            (target_left, target_top)
        } else {
            let a = pos_anim.get();
            (a.0.value(), a.1.value())
        };
        last_pos.set((cur_left, cur_top));

        // GRD-01: Center-anchored dot scale (1.05 hover over 200ms, 1.20 dragging).
        let target_scale: f32 = if is_dragging {
            1.20
        } else if hovered() && is_primary {
            1.05
        } else {
            1.0
        };
        let last_scale = use_hook(|| Cell::new(target_scale));
        let from_scale = last_scale.get();
        let scale_anim = use_animation_with_dependencies(&((target_scale * 100.0).round() as i32), move |conf, pct| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let to = (*pct as f32) / 100.0;
            AnimNum::new(from_scale, to)
                .duration(motion::GRADIENT_DOT_HOVER)
                .ease(Ease::Out)
                .function(Function::Quad)
        });
        let cur_scale = scale_anim.get().value();
        last_scale.set(cur_scale);

        rect()
            // NB: Over the wheel, and over the buttons beside it when at its edge.
            .layer(Layer::Relative(1))
            .position(Position::new_absolute().left(cur_left).top(cur_top))
            .width(Size::px(size))
            .height(Size::px(size))
            .scale(cur_scale)
            .corner_radius(CornerRadius::new_all(999.0))
            .background(Color::from_rgb(self.dot.rgb.0, self.dot.rgb.1, self.dot.rgb.2))
            .border(
                Border::new()
                    .width(border_w)
                    .alignment(BorderAlignment::Inner)
                    .fill(Color::WHITE),
            )
            .shadow(
                Shadow::new()
                    .x(0.0)
                    .y(2.0)
                    .blur(8.0)
                    .color(Color::from_argb(100, 0, 0, 0)),
            )
            .cursor(if is_dragging {
                CursorIcon::Grabbing
            } else if is_primary {
                CursorIcon::Grab
            } else {
                CursorIcon::Pointer
            })
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| hovered.set_if_modified(false))
            .on_pointer_down(move |e: Event<PointerEventData>| {
                e.stop_propagation();
                if e.button() == Some(MouseButton::Right) {
                    on_remove.call(());
                } else if e.button() == Some(MouseButton::Left) && is_primary {
                    on_drag_start.call(());
                }
            })
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct PresetSwatch {
    preset: GradientPreset,
    selected: bool,
    page: usize,
    index: usize,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for PresetSwatch {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for PresetSwatch {
    fn render(&self) -> impl IntoElement {
        let vivid = use_vivid();
        let mut hovered = use_state(|| false);
        let mut pressed = use_state(|| false);
        let preset = self.preset;
        let on_press = self.on_press.clone();

        // GRD-05: Preset swatch scales 1.05 on hover / 0.95 on active press over 100ms.
        let target_scale: f32 = if pressed() {
            0.95
        } else if hovered() {
            1.05
        } else {
            1.0
        };
        let last_scale = use_hook(|| Cell::new(target_scale));
        let from_scale = last_scale.get();
        let scale_anim = use_animation_with_dependencies(&((target_scale * 100.0).round() as i32), move |conf, pct| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let to = (*pct as f32) / 100.0;
            AnimNum::new(from_scale, to)
                .duration(Duration::from_millis(100))
                .ease(Ease::Out)
                .function(Function::Quad)
        });
        let cur_scale = scale_anim.get().value();
        last_scale.set(cur_scale);

        let swatch_cb = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_preset_swatch(canvas, ctx.size.width, ctx.size.height, preset);
            }
        });

        let ring_color = if self.selected {
            vivid.on.to_color()
        } else if hovered() {
            Color::from_argb(200, 255, 255, 255)
        } else {
            Color::from_argb(110, 255, 255, 255)
        };

        rect()
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(format!("Color preset page {} item {}", self.page + 1, self.index + 1))
            .width(Size::px(SWATCH))
            .height(Size::px(SWATCH))
            .scale(cur_scale)
            .corner_radius(CornerRadius::new_all(999.0))
            .overflow(Overflow::Clip)
            .background(Fill::Callback(swatch_cb))
            .border(
                Border::new()
                    .width(if self.selected { 3.0 } else { 1.0 })
                    .alignment(BorderAlignment::Inner)
                    .fill(ring_color),
            )
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| {
                hovered.set_if_modified(false);
                pressed.set_if_modified(false);
            })
            .on_pointer_down(move |_| pressed.set_if_modified(true))
            .on_global_pointer_up(move |_| pressed.set_if_modified(false))
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Turns the page of ready-made colours.
#[derive(Clone, PartialEq)]
struct PageButton {
    forward: bool,
    disabled: bool,
    on_press: EventHandler<()>,
}

impl Component for PageButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let liquid = use_liquid_press(enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let on_press = self.on_press.clone();
        liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(liquid.lift(Corners::Capsule))
                .a11y_id(a11y_id)
                .a11y_enabled(enabled)
                .a11y_focusable(enabled)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(if self.forward {
                    "Next preset page"
                } else {
                    "Previous preset page"
                })
                .width(Size::px(26.0))
                .height(Size::px(26.0))
                .corner_radius(CornerRadius::new_all(13.0))
                .background(feedback.background(
                    well_color(&theme),
                    plate_color(&theme, Plate::Hover),
                    plate_color(&theme, Plate::Open),
                ))
                .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
                .opacity(if enabled { 1.0 } else { 0.4 })
                .center()
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if enabled {
                        on_press.call(());
                    }
                })
                .on_key_down(|e: Event<KeyboardEventData>| {
                    if e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " ") {
                        e.stop_propagation();
                    }
                })
                .child(
                    Icon::new(if self.forward { "chevron-right" } else { "chevron-left" })
                        .size(IconSize::Small)
                        .role(ThemeRole::Text),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.forward)
    }
}

/// The wheel's picture in a circle `side` across, with a light rim that parts it from the tile.
fn paint_wheel(canvas: &Canvas, side: f32, wheel: &Image) {
    let middle = SkPoint::new(side * 0.5, side * 0.5);
    let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::None);
    let mut matrix = Matrix::new_identity();
    matrix.set_scale((side / wheel.width() as f32, side / wheel.height() as f32), None);
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_shader(wheel.to_shader((TileMode::Clamp, TileMode::Clamp), sampling, &matrix));
    canvas.draw_circle(middle, side * 0.5, &paint);

    let mut rim = Paint::default();
    rim.set_anti_alias(true);
    rim.set_style(PaintStyle::Stroke);
    rim.set_stroke_width(1.0);
    rim.set_color(SkColor::from_argb(60, 0, 0, 0));
    canvas.draw_circle(middle, side * 0.5 - 0.5, &rim);
}

fn paint_preset_swatch(canvas: &Canvas, width: f32, height: f32, preset: GradientPreset) {
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_style(PaintStyle::Fill);

    if let Some([c1, c2, c3]) = preset.preview_colors {
        // Fill base with c1, left-top bloom with c2, bottom glow with c3.
        paint.set_color(SkColor::from_rgb(c1.0, c1.1, c1.2));
        canvas.draw_rect(SkRect::from_wh(width, height), &paint);

        paint.set_color(SkColor::from_argb(190, c2.0, c2.1, c2.2));
        canvas.draw_circle(SkPoint::new(width * 0.85, height * 0.25), width * 0.65, &paint);

        paint.set_color(SkColor::from_argb(195, c3.0, c3.1, c3.2));
        canvas.draw_circle(SkPoint::new(width * 0.35, height * 0.92), width * 0.68, &paint);
    } else {
        paint.set_color(SkColor::from_rgb(preset.rgb.0, preset.rgb.1, preset.rgb.2));
        canvas.draw_rect(SkRect::from_wh(width, height), &paint);
    }
}

fn texture_hash(x: u32, y: u32, seed: u32) -> u32 {
    let mut h = x
        .wrapping_mul(374_761_393)
        .wrapping_add(y.wrapping_mul(668_265_263))
        .wrapping_add(seed.wrapping_mul(1_442_695_041));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^ (h >> 16)
}

fn premul_pixel(lum: u8, alpha: u8) -> [u8; 4] {
    let p = ((lum as u16 * alpha as u16 + 127) / 255) as u8;
    [p, p, p, alpha]
}

/// Builds a seamless premultiplied RGBA tile `(width, height, bytes)` for `kind` at full strength (`amount = 1.0`).
fn build_texture_tile_pixels(kind: TextureKind, is_dark: bool) -> (usize, usize, Vec<u8>) {
    let (light_gain, dark_gain) = if is_dark { (1.0f32, 0.85f32) } else { (0.85f32, 1.0f32) };
    let write_signed = |signed: f32, max_alpha: f32| -> [u8; 4] {
        let s = signed.clamp(-1.0, 1.0);
        if s >= 0.0 {
            let a = (s * max_alpha * light_gain).round().clamp(0.0, 255.0) as u8;
            premul_pixel(255, a)
        } else {
            let a = (-s * max_alpha * dark_gain).round().clamp(0.0, 255.0) as u8;
            premul_pixel(0, a)
        }
    };

    match kind {
        TextureKind::None => (1, 1, vec![0, 0, 0, 0]),
        TextureKind::Grain => {
            // Fine organic photographic film grain (64×64 seamless tile).
            let (w, h) = (64usize, 64usize);
            let mut buf = vec![0u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let n1 = (texture_hash(x as u32, y as u32, 11) & 0xFF) as f32 / 255.0;
                    let n2 = (texture_hash(x as u32, y as u32, 29) & 0xFF) as f32 / 255.0;
                    // Triangular distribution centered at 0 for smooth, non-blocky film grain.
                    let signed = (n1 + n2 - 1.0) * 1.15;
                    let px = write_signed(signed, 74.0);
                    let i = (y * w + x) * 4;
                    buf[i..i + 4].copy_from_slice(&px);
                }
            }
            (w, h, buf)
        }
        TextureKind::Sand => {
            // Coarser matte mineral sandstone stipple (64×64 seamless tile with 2×2 clustered grains).
            let (w, h) = (64usize, 64usize);
            let mut buf = vec![0u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let cx = (x / 2) as u32;
                    let cy = (y / 2) as u32;
                    let coarse = (texture_hash(cx, cy, 47) & 0xFF) as f32 / 255.0 * 2.0 - 1.0;
                    let fine = (texture_hash(x as u32, y as u32, 83) & 0xFF) as f32 / 255.0 * 2.0 - 1.0;
                    let raw = coarse * 0.72 + fine * 0.36;
                    // Emphasize mineral speckles over smooth voids.
                    let signed = if raw.abs() < 0.16 { 0.0 } else { raw };
                    let px = write_signed(signed, 92.0);
                    let i = (y * w + x) * 4;
                    buf[i..i + 4].copy_from_slice(&px);
                }
            }
            (w, h, buf)
        }
        TextureKind::Denim => {
            // Authentic 45° diagonal twill weave (24×24 seamless tile; 24 is divisible by twill period 6).
            let (w, h) = (24usize, 24usize);
            let mut buf = vec![0u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let diag = (x + y) % 6;
                    let twill = match diag {
                        0 => 0.78,
                        1 => 0.42,
                        2 => -0.10,
                        3 => -0.68,
                        4 => -0.35,
                        _ => 0.18,
                    };
                    let warp = if y % 2 == 0 { 0.14 } else { -0.14 };
                    let slub = ((texture_hash(x as u32, (y / 2) as u32, 131) & 0xFF) as f32 / 255.0 - 0.5) * 0.32;
                    let px = write_signed(twill + warp + slub, 74.0);
                    let i = (y * w + x) * 4;
                    buf[i..i + 4].copy_from_slice(&px);
                }
            }
            (w, h, buf)
        }
        TextureKind::Tweed => {
            // Classic woven basket/herringbone tweed (32×32 seamless tile of interlocking 4×4 yarn blocks).
            let (w, h) = (32usize, 32usize);
            let mut buf = vec![0u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let bx = (x / 4) % 2;
                    let by = (y / 4) % 2;
                    let lx = x % 4;
                    let ly = y % 4;
                    let (along, across) = if (bx ^ by) == 0 { (lx, ly) } else { (ly, lx) };
                    // Yarn strand crown in middle rows, shadow groove between strands, soft taper at weave crossing.
                    let strand = match across {
                        0 => -0.78,
                        1 => 0.58,
                        2 => 0.72,
                        _ => -0.18,
                    };
                    let crossing = if along == 0 || along == 3 { 0.72 } else { 1.0 };
                    let wool = ((texture_hash(x as u32, y as u32, 197) & 0xFF) as f32 / 255.0 - 0.5) * 0.28;
                    let px = write_signed(strand * crossing + wool, 78.0);
                    let i = (y * w + x) * 4;
                    buf[i..i + 4].copy_from_slice(&px);
                }
            }
            (w, h, buf)
        }
        TextureKind::Hexagon => {
            // Crisp 2× supersampled periodic pointy-top hexagonal tile (28×48 texels, drawn at 0.5× = 14×24 logical px)
            // with clean transparent gaps between individual beveled micro-hexagon cells.
            let (w, h) = (28usize, 48usize);
            let apothem = 14.0f32;
            let row_h = 24.0f32;
            // Leave a ~3.4px logical gap (6.8 texels wall-to-wall) between neighboring hexagons.
            let inner_apothem = 10.6f32;
            let y_aspect = (apothem * 3.0_f32.sqrt()) / row_h;
            let sqrt3_half = 0.866_025_4_f32;
            let mut buf = vec![0u8; w * h * 4];

            for y in 0..h {
                for x in 0..w {
                    let px = x as f32 + 0.5;
                    let py = y as f32 + 0.5;
                    let mut best_d = f32::INFINITY;
                    let mut best_dx = 0.0f32;
                    let mut best_dy = 0.0f32;
                    let mut best_row = 0i32;

                    for r in -1i32..=3i32 {
                        let cy = r as f32 * row_h;
                        let x_shift = if r.rem_euclid(2) == 1 { apothem } else { 0.0 };
                        for c in -1i32..=2i32 {
                            let cx = c as f32 * (apothem * 2.0) + x_shift;
                            let dx = px - cx;
                            let dy = (py - cy) * y_aspect;
                            let adx = dx.abs();
                            let ady = dy.abs();
                            let hex_d = adx.max(0.5 * adx + sqrt3_half * ady);
                            if hex_d < best_d {
                                best_d = hex_d;
                                best_dx = dx;
                                best_dy = dy;
                                best_row = r.rem_euclid(2);
                            }
                        }
                    }

                    // Smooth anti-aliased edge around each spaced hexagon; pure transparent gap outside.
                    let aa = 0.85f32;
                    let mask = ((inner_apothem + aa - best_d) / (2.0 * aa)).clamp(0.0, 1.0);
                    let px_bytes = if mask <= 0.001 {
                        [0, 0, 0, 0]
                    } else {
                        let inset = (inner_apothem - best_d).max(0.0);
                        let rim = (1.0 - (inset / 2.2)).clamp(0.0, 1.0);
                        let bevel = ((-best_dx - best_dy) / (inner_apothem * 1.35)).clamp(-1.0, 1.0);
                        let row_tint = if best_row == 0 { 0.08 } else { -0.05 };
                        let base = if is_dark {
                            0.30 + row_tint + 0.18 * bevel + (0.48 + 0.24 * bevel) * rim
                        } else {
                            -0.28 + row_tint + 0.16 * bevel + (-0.46 + 0.22 * bevel) * rim
                        };
                        write_signed(base * mask, 96.0)
                    };
                    let i = (y * w + x) * 4;
                    buf[i..i + 4].copy_from_slice(&px_bytes);
                }
            }
            (w, h, buf)
        }
    }
}

fn cached_texture_tile(kind: TextureKind, is_dark: bool) -> Option<Image> {
    thread_local! {
        static CACHE: RefCell<std::collections::HashMap<(TextureKind, bool), Image>> =
            RefCell::new(std::collections::HashMap::new());
    }
    CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if let Some(img) = map.get(&(kind, is_dark)) {
            return Some(img.clone());
        }
        let (w, h, pixels) = build_texture_tile_pixels(kind, is_dark);
        let img = image_from_premul(w, h, &pixels)?;
        map.insert((kind, is_dark), img.clone());
        Some(img)
    })
}

/// A texture as it looks on a disc `side` across.
fn paint_texture_sample(canvas: &Canvas, side: f32, kind: TextureKind, is_dark: bool) {
    if kind == TextureKind::None {
        return;
    }
    let Some(tile) = cached_texture_tile(kind, is_dark) else {
        return;
    };
    let radius = side * 0.5 - 3.0;
    let middle = side * 0.5;
    let save = canvas.save();
    let mut circle = PathBuilder::new();
    circle.add_circle(SkPoint::new(middle, middle), radius, None);
    canvas.clip_path(&circle.detach(), None, true);

    let scale = match kind {
        TextureKind::Hexagon => 0.34,
        TextureKind::Tweed | TextureKind::Denim => 0.85,
        _ => 1.0,
    };
    let mut matrix = Matrix::new_identity();
    matrix.set_scale((scale, scale), None);
    let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::None);
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_shader(tile.to_shader((TileMode::Repeat, TileMode::Repeat), sampling, &matrix));
    // Preview discs render at crisp full contrast so each texture pattern is immediately recognizable.
    paint.set_alpha_f(1.0);
    canvas.draw_rect(SkRect::from_wh(side, side), &paint);
    // Double-pass subtle boost in the tiny disc swatch so delicate textures read clearly at 38px.
    paint.set_alpha_f(0.65);
    canvas.draw_rect(SkRect::from_wh(side, side), &paint);

    canvas.restore_to_count(save);
}

fn paint_backdrop_texture(canvas: &Canvas, width: f32, height: f32, kind: TextureKind, amount: f32, is_dark: bool) {
    if kind == TextureKind::None || width <= 0.5 || height <= 0.5 {
        return;
    }
    let strength = amount.clamp(0.0, 1.0);
    if strength <= 0.005 {
        return;
    }
    let Some(tile) = cached_texture_tile(kind, is_dark) else {
        return;
    };
    let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::None);
    let mut matrix = Matrix::new_identity();
    if kind == TextureKind::Hexagon {
        // 2× supersampled tile drawn at 0.5× for crisp ~10.6px micro-hexagons with ~3.4px gaps.
        matrix.set_scale((0.5, 0.5), None);
    }
    let mut paint = Paint::default();
    paint.set_anti_alias(false);
    paint.set_shader(tile.to_shader((TileMode::Repeat, TileMode::Repeat), sampling, &matrix));
    // Single GPU-tiled draw call across the whole window backdrop; calibrated so textures are clearly visible
    // over both dark and light Liquid Glass without hurting chrome readability.
    paint.set_alpha_f(strength);
    canvas.draw_rect(SkRect::from_wh(width, height), &paint);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_hex_color_parser_handles_3_and_6_digit_hex() {
        assert_eq!(parse_custom_hex_color("#ff8040"), Some((255, 128, 64)));
        assert_eq!(parse_custom_hex_color("0f8"), Some((0, 255, 136)));
        assert_eq!(parse_custom_hex_color("not-a-color"), None);
    }

    #[test]
    fn the_wheel_shows_the_colour_a_dot_gets_where_it_is_put() {
        let side = 90;
        let pixels = wheel_pixels(side, DotColorMode::Standard, 50.0);
        assert_eq!(pixels.len(), side * side * 4);
        for (column, row) in [(70, 30), (20, 45), (45, 80)] {
            let mut appearance = SpaceAppearance::empty();
            let scale = PAD_COORD_SIZE / side as f32;
            appearance.add_dot(Some(((column as f32 + 0.5) * scale, (row as f32 + 0.5) * scale)));
            let (r, g, b) = appearance.dots[0].rgb;
            let at = (row * side + column) * 4;
            for (painted, given) in pixels[at..at + 3].iter().zip([r, g, b]) {
                assert!(
                    painted.abs_diff(given) <= 6,
                    "{column}, {row}: {painted} is not {given}"
                );
            }
        }
    }

    #[test]
    fn a_texture_that_is_pressed_shows_even_if_it_was_the_last_one() {
        let mut now = SpaceAppearance::empty();
        now.set_texture(TextureKind::Grain, 0.0);
        assert_eq!(
            with_texture(&now, TextureKind::Grain).texture_amount,
            DEFAULT_TEXTURE_AMOUNT
        );

        now.set_texture(TextureKind::Grain, 0.25);
        let sand = with_texture(&now, TextureKind::Sand);
        assert_eq!((sand.texture_kind, sand.texture_amount), (TextureKind::Sand, 0.25));
        assert_eq!(with_texture(&now, TextureKind::None).texture_amount, 0.0);
    }

    #[test]
    fn a_turn_of_the_wheel_is_one_step_and_stops_at_the_ends() {
        assert_eq!(stepped(4, 16, 1.0), Some(5));
        assert_eq!(stepped(4, 16, -1.0), Some(3));
        assert_eq!(stepped(16, 16, 1.0), None);
        assert_eq!(stepped(0, 16, -1.0), None);
        assert_eq!(stepped(4, 16, 0.05), None);
    }

    #[test]
    fn every_texture_kind_produces_distinct_non_empty_tile() {
        let mut tiles = Vec::new();
        for kind in [
            TextureKind::Grain,
            TextureKind::Sand,
            TextureKind::Denim,
            TextureKind::Tweed,
            TextureKind::Hexagon,
        ] {
            let (w, h, pixels) = build_texture_tile_pixels(kind, true);
            assert!(w >= 16 && h >= 16);
            assert_eq!(pixels.len(), w * h * 4);
            let non_zero_alpha = pixels.chunks_exact(4).filter(|p| p[3] > 0).count();
            assert!(
                non_zero_alpha > (w * h) / 4,
                "{kind:?} tile should be visibly populated"
            );
            if kind == TextureKind::Hexagon {
                let transparent_gap = pixels.chunks_exact(4).filter(|p| p[3] == 0).count();
                assert!(
                    transparent_gap > (w * h) / 4,
                    "Hexagon tile should leave visible transparent gaps between cells"
                );
            }
            tiles.push((kind, pixels));
        }
        for i in 0..tiles.len() {
            for j in (i + 1)..tiles.len() {
                assert_ne!(
                    tiles[i].1, tiles[j].1,
                    "{:?} and {:?} must render distinct patterns",
                    tiles[i].0, tiles[j].0
                );
            }
        }
    }
}
