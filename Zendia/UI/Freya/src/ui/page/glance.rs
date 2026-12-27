/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Glance: a page previewed in a card over the current page, with close, expand and split buttons beside it.
//!
//! It follows the old Zendia's `ZenGlanceManager.mjs` and `zen-glance.css`. The card is 80% of the page's width and
//! all of its height. It arcs out of the link that opened it, showing a picture of the link until the page fades in,
//! and arcs back into it on close; the page behind shrinks and fades meanwhile. The buttons ride on the card, beside
//! it away from the sidebar. The motion's numbers are in [`glance_motion`](super::glance_motion), and
//! [`PageArea`](super::page_area::PageArea) keeps the clock.

use crate::ui::chrome::layout::PAGE_CARD_RADIUS;
use crate::ui::core_view::use_core;
use crate::ui::kit::surface_glass;
use crate::ui::kit::{Icon, IconSize, use_surface_theme};
use crate::ui::page::glance_motion::{
    self as gm, ArcSequence, Box2, CardFrame, Direction as ArcDirection, Spring, ease, ease_in_out,
};
use crate::ui::page::page_area::{PaneMode, PlaceholderPage};
use crate::ui::page::surface::PageSurface;
use crate::ui::page::surface_store::PageSurfaceContext;
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::SidebarSide;
use zendia_browser_core::split::Glance;

/// The buttons' size (`--size-item-large`), the space around them and their icons' padding.
const BUTTON_SIZE: f32 = 32.0;
const BUTTON_PADDING: f32 = 8.0;
const BUTTONS_TOP: f32 = 15.0;
const BUTTONS_INSET: f32 = 12.0;
const BUTTONS_GAP: f32 = 12.0;
/// `max-width: 56px` on the buttons' column.
const BUTTONS_COLUMN_WIDTH: f32 = 56.0;
const BUTTON_TRANSITION: Duration = Duration::from_millis(50);
/// The close button's label grows in and out over 200ms (`max-width 0.2s ease, margin-left 0.2s ease`).
const CONFIRM_LABEL: Duration = Duration::from_millis(200);
const CONFIRM_LABEL_MAX: f32 = 64.0;
/// "Confirm" at the label's 13px, which `fit-content` sizes the close button to.
const CONFIRM_LABEL_WIDTH: f32 = 50.0;
const CONFIRM_LABEL_GAP: f32 = 8.0;
/// How long the close button waits for a confirming `<Esc>` or click.
pub const CONFIRM_TIMEOUT: Duration = Duration::from_secs(3);

/// Where Glance's animation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlancePhase {
    /// Arcing out of its link.
    Opening,
    /// Open in place.
    Open,
    /// Arcing back into its link, its tab already closed.
    Closing,
}

#[derive(Clone, PartialEq)]
pub struct GlanceLayer {
    pub glance: Glance,
    pub phase: GlancePhase,
    /// Milliseconds since the phase started.
    pub elapsed_ms: f32,
    /// The page area's size.
    pub area: (f32, f32),
    /// Where the parent's page is in the page area (its split view pane), which the link's box is a part of.
    pub parent_box: Box2,
    /// The parent page's Hub view, whose picture of the link the card shows while it moves.
    pub parent_view: Option<u64>,
    pub window_height: f32,
    pub sidebar_side: SidebarSide,
    pub mode: PaneMode,
}

impl GlanceLayer {
    /// The link's box in the page area (Zen's `lastLinkClickData`, all zero when nothing was pressed).
    fn link_box(&self) -> Box2 {
        let parent = self.parent_box;
        self.glance.origin.map_or(Box2::default(), |origin| Box2 {
            x: parent.x + origin.x * parent.width,
            y: parent.y + origin.y * parent.height,
            width: origin.width * parent.width,
            height: origin.height * parent.height,
        })
    }
}

impl Component for GlanceLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let page_ctx = try_consume_context::<PageSurfaceContext>();
        let tab_id = self.glance.tab_id;

        let mut cached_meta = use_state(|| (String::new(), String::new()));
        let (title, url) = {
            let model = core.read_slices(crate::ui::core_view::SliceMask::TABS);
            match model.tab(tab_id).map(|tab| (tab.display_title(), tab.url.clone())) {
                Some((title, url)) => {
                    if !title.is_empty() && *cached_meta.peek() != (title.clone(), url.clone()) {
                        cached_meta.set((title.clone(), url.clone()));
                    }
                    (title, url)
                }
                None => cached_meta.read().clone(),
            }
        };

        let (width, height) = self.area;
        let ref_width = width * gm::WIDTH_PERCENT;
        let ref_height = height;
        let link = self.link_box();
        let elapsed = self.elapsed_ms;

        // The link's picture, cut from the parent's page (Zen draws a snapshot of it).
        // Cache one snapshot per Glance opening/closing phase so animating the card does not
        // perform a GPU readback on every animation tick.
        let cached_picture = use_hook(|| {
            std::rc::Rc::new(std::cell::RefCell::new(
                None::<(u64, GlancePhase, freya::elements::image::ImageHandle, (f32, f32))>,
            ))
        });
        let picture = (self.mode == PaneMode::Live && link.width > 0.0 && link.height > 0.0)
            .then(|| {
                let view = self.parent_view?;
                let mut cache = cached_picture.borrow_mut();
                if let Some((cached_view, cached_phase, frame, page_size)) = cache.as_ref()
                    && *cached_view == view
                    && *cached_phase == self.phase
                {
                    return Some((frame.clone(), *page_size));
                }
                let (frame, size, dpr) = crate::frames::latest_image_handle(view)?;
                let dpr = dpr.max(0.1);
                let page_size = ((size.0 as f64 / dpr) as f32, (size.1 as f64 / dpr) as f32);
                *cache = Some((view, self.phase, frame.clone(), page_size));
                Some((frame, page_size))
            })
            .flatten();
        let with_preview = picture.is_some();

        let frame: CardFrame = match self.phase {
            GlancePhase::Opening => {
                ArcSequence::new(link, ArcDirection::Opening, self.area, self.window_height, with_preview).at(elapsed)
            }
            GlancePhase::Open => gm::open_frame(self.area),
            GlancePhase::Closing => {
                ArcSequence::new(link, ArcDirection::Closing, self.area, self.window_height, with_preview).at(elapsed)
            }
        };
        let opening_arc_done = elapsed >= gm::opening_spring().duration_ms;

        // With a picture, the page fades in over it on open; on close it fades out and the picture flies back.
        let content_opacity = match self.phase {
            GlancePhase::Opening if with_preview => ease_in_out((elapsed / gm::CONTENT_IN_MS).clamp(0.0, 1.0)),
            GlancePhase::Opening | GlancePhase::Open => 1.0,
            GlancePhase::Closing => 1.0 - ease_in_out((elapsed / gm::CONTENT_OUT_MS).clamp(0.0, 1.0)),
        };
        let show_picture = match self.phase {
            GlancePhase::Opening => !opening_arc_done,
            GlancePhase::Open => false,
            GlancePhase::Closing => true,
        };

        // The buttons come in late from beside their place, and fade out at once on close.
        let buttons_offset_sign = if self.sidebar_side == SidebarSide::Right {
            1.0
        } else {
            -1.0
        };
        let (buttons_opacity, buttons_offset) = match self.phase {
            GlancePhase::Opening => {
                let spring = Spring::new(gm::BUTTONS_IN_MS, 0.0);
                let delayed = elapsed - (gm::ANIMATION_MS - gm::BUTTONS_IN_MS);
                if delayed <= 0.0 {
                    (0.0, buttons_offset_sign * gm::BUTTONS_IN_OFFSET)
                } else {
                    let p = spring.at(delayed);
                    (
                        p.clamp(0.0, 1.0),
                        buttons_offset_sign * gm::BUTTONS_IN_OFFSET * (1.0 - p),
                    )
                }
            }
            GlancePhase::Open => (1.0, 0.0),
            GlancePhase::Closing => {
                let p = Spring::new(gm::BUTTONS_OUT_MS, gm::BUTTONS_OUT_BOUNCE).at(elapsed);
                ((1.0 - p).clamp(0.0, 1.0), 0.0)
            }
        };

        let page: Element = match self.mode {
            PaneMode::Live => PageSurface::for_tab(tab_id)
                .key(tab_id.0)
                .width(Size::fill())
                .height(Size::fill())
                .into_element(),
            PaneMode::Placeholder => PlaceholderPage { title, url }.into_element(),
        };

        // `.browserStack`: the page in its rounded card, over the browser's own background.
        let browser_background = match theme.scheme {
            ResolvedScheme::Light => Color::from_rgb(255, 255, 255),
            ResolvedScheme::Dark => Color::from_rgb(17, 17, 17),
        };
        let stack = rect()
            // NB: Freya paints by depth, and the picture is nested deeper than the page: lift the page over it.
            .layer(Layer::Relative(6))
            .position(Position::new_absolute().left(0.0).top(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .opacity(content_opacity)
            .corner_radius(CornerRadius::new_all(PAGE_CARD_RADIUS))
            .overflow(Overflow::Clip)
            .background(browser_background)
            .shadow(
                Shadow::new()
                    .x(0.0)
                    .y(3.0)
                    .blur(8.0)
                    .color(Color::from_argb(61, 0, 0, 0)),
            )
            .a11y_role(AccessibilityRole::Dialog)
            .a11y_alt("Glance")
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_press(|e: Event<PressEventData>| e.stop_propagation())
            .child(page);

        // `.zen-glance-element-preview`: the picture fills the card's width, centered, under the page.
        let preview = (show_picture)
            .then_some(picture)
            .flatten()
            .map(|(frame_image, (page_width, page_height))| {
                let parent = self.parent_box;
                let origin = self.glance.origin.unwrap_or_default();
                let link_page = (
                    origin.x * page_width,
                    origin.y * page_height,
                    (origin.width * page_width).max(0.5),
                    (origin.height * page_height).max(0.5),
                );
                let _ = parent;
                let picture_width = ref_width;
                let picture_height = (ref_width * link_page.3 / link_page.2).min(ref_height);
                let scale_x = picture_width / link_page.2;
                let scale_y = picture_height / link_page.3;
                rect()
                    .layer(Layer::Relative(-2))
                    .position(Position::new_absolute().left(0.0).top(0.0))
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .interactive(Interactive::No)
                    .center()
                    .child(
                        rect()
                            .width(Size::px(picture_width))
                            .height(Size::px(picture_height))
                            .corner_radius(CornerRadius::new_all(PAGE_CARD_RADIUS))
                            .overflow(Overflow::Clip)
                            .child(
                                rect()
                                    .position(
                                        Position::new_absolute()
                                            .left(-link_page.0 * scale_x)
                                            .top(-link_page.1 * scale_y),
                                    )
                                    .width(Size::px(page_width * scale_x))
                                    .height(Size::px(page_height * scale_y))
                                    .child(
                                        image(frame_image)
                                            .width(Size::px(page_width * scale_x))
                                            .height(Size::px(page_height * scale_y)),
                                    ),
                            ),
                    )
                    .into_element()
            });

        // `.zen-glance-sidebar-container`: beside the card, away from the sidebar, riding on it.
        let interactive = self.phase != GlancePhase::Closing;
        let column_left = if self.sidebar_side == SidebarSide::Right {
            -BUTTONS_COLUMN_WIDTH
        } else {
            ref_width
        };
        let buttons = rect()
            .layer(Layer::Relative(8))
            .position(
                Position::new_absolute()
                    .left(column_left + buttons_offset)
                    .top(BUTTONS_TOP),
            )
            .padding(Gaps::new_all(BUTTONS_INSET))
            .spacing(BUTTONS_GAP)
            .opacity(buttons_opacity)
            .interactive(if interactive && buttons_opacity > 0.0 {
                Interactive::Yes
            } else {
                Interactive::No
            })
            .child(GlanceButton {
                action: GlanceAction::Close,
                confirming: self.glance.confirming,
            })
            .child(GlanceButton {
                action: GlanceAction::Expand,
                confirming: false,
            })
            .child(GlanceButton {
                action: GlanceAction::Split,
                confirming: false,
            });

        // `.browserContainer`: 80% by 100% of the page, scaled from its top-left corner along the arc.
        let card = rect()
            .position(Position::new_absolute().left(frame.x).top(frame.y))
            .width(Size::px(ref_width.max(0.0)))
            .height(Size::px(ref_height.max(0.0)))
            .transform_origin(TransformOrigin::top_left())
            .scale((frame.scale_x.max(0.0001), frame.scale_y.max(0.0001)))
            // NB: The picture keeps its slot when it goes, or the page after it would remount and lose the focus.
            .child(preview.unwrap_or_else(|| rect().into_element()))
            .child(stack)
            .child(buttons);

        // The Glance's page has the keys while it is shown, as Zen selects the Glance's tab.
        let glance_view = core.model().peek().tab(tab_id).and_then(|tab| tab.view_id);
        let focus_ctx = page_ctx.clone();
        let shown = self.phase != GlancePhase::Closing;
        use_side_effect_with_deps(&(glance_view, shown), move |(view, shown)| {
            if *shown && let (Some(view), Some(ctx)) = (*view, focus_ctx.as_ref()) {
                ctx.focus_view(view);
            }
        });

        // The confirmation ends after three seconds (`#confirmationTimeout`).
        let confirming = self.glance.confirming;
        let timeout_core = core.clone();
        use_side_effect_with_deps(&(tab_id.0, confirming), move |(_, confirming)| {
            if *confirming {
                let core = timeout_core.clone();
                spawn(async move {
                    timer(CONFIRM_TIMEOUT).await;
                    let still = core
                        .model()
                        .peek()
                        .glance
                        .as_ref()
                        .is_some_and(|glance| glance.tab_id == tab_id && glance.confirming);
                    if still {
                        core.invoke_or_log(Command::GlanceCancelConfirm);
                    }
                });
            }
        });

        // Clicking around the card closes it (`onOverlayClick`).
        let close_core = core.clone();
        let mut root = rect()
            .layer(Layer::Relative(8))
            .position(Position::new_absolute().left(0.0).top(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .interactive(if interactive { Interactive::Yes } else { Interactive::No });
        if interactive {
            root = root.on_press(move |_| {
                close_core.invoke_or_log(Command::GlanceClose { has_focused: false });
            });
        }
        root.child(card)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum GlanceAction {
    Close,
    Expand,
    Split,
}

impl GlanceAction {
    fn icon(self) -> &'static str {
        match self {
            Self::Close => "close",
            Self::Expand => "fullscreen",
            Self::Split => "split",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Close => "Close Glance",
            Self::Expand => "Expand Glance",
            Self::Split => "Split Glance",
        }
    }

    fn command(self) -> Command {
        match self {
            Self::Close => Command::GlanceClose { has_focused: false },
            Self::Expand => Command::GlanceExpand,
            Self::Split => Command::GlanceSplit,
        }
    }
}

/// The colors the old Zendia drew the buttons in, from the active space (`zen-glance.css`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct ButtonColors {
    /// `--zen-primary-color`: the icons.
    primary: Rgba,
    /// `color-mix(in srgb, light-dark(rgb(24, 24, 24), rgb(231, 231, 231)) 96%, var(--zen-primary-color))`.
    rest: Rgba,
    /// `light-dark(rgb(41, 41, 41), rgb(204, 204, 204))`.
    hover: Rgba,
}

impl ButtonColors {
    /// `light-dark()` follows the toolbar's scheme (`--toolbar-color-scheme`), which the space's colors decide, not
    /// the system's. A space without gradient dots uses the system scheme and the theme's accent, as Zen used the
    /// system accent color then.
    fn for_active_space(
        model: &zendia_browser_core::model::BrowserModel,
        scheme: ResolvedScheme,
        theme_accent: Rgba,
    ) -> Self {
        use zendia_browser_core::space_appearance::{accent_color_for_ui, compute_gradient};
        let system_dark = scheme == ResolvedScheme::Dark;
        let resolved = model
            .active_space
            .and_then(|space| model.space_appearances.get(&space))
            .filter(|appearance| !appearance.dots.is_empty())
            .map(|appearance| compute_gradient(appearance, system_dark));
        let (dominant, toolbar_dark) = match resolved
            .as_ref()
            .and_then(|r| r.dominant_rgb.map(|d| (d, r.should_be_dark)))
        {
            Some(found) => found,
            None => ((theme_accent.r, theme_accent.g, theme_accent.b), system_dark),
        };
        let (r, g, b) = accent_color_for_ui(dominant, toolbar_dark, system_dark);
        let primary = Rgba::rgb(r, g, b);
        let (base, hover) = if toolbar_dark {
            (Rgba::rgb(231, 231, 231), Rgba::rgb(204, 204, 204))
        } else {
            (Rgba::rgb(24, 24, 24), Rgba::rgb(41, 41, 41))
        };
        Self {
            primary,
            rest: base.mix(primary, 0.04),
            hover,
        }
    }
}

#[derive(Clone, PartialEq)]
struct GlanceButton {
    action: GlanceAction,
    /// The close button waits for confirmation: red, with its "Confirm" label.
    confirming: bool,
}

impl Component for GlanceButton {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let mut hovered = use_state(|| false);
        let mut pressed = use_state(|| false);
        let a11y_id = use_hook(AccessibilityId::new_unique);
        let focus = use_focus(a11y_id);

        let target_scale = if *pressed.read() && *hovered.read() {
            0.98f32
        } else if *hovered.read() {
            1.02f32
        } else {
            1.0f32
        };
        let mut prev_scale = use_state(|| target_scale);
        let from_scale = *prev_scale.peek();
        let scale_anim = use_animation_with_dependencies(&target_scale.to_bits(), move |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(from_scale, target_scale)
                .duration(BUTTON_TRANSITION)
                .function(Function::Fn(|t, _| ease(t)))
        });
        if (*prev_scale.peek() - target_scale).abs() > f32::EPSILON {
            prev_scale.set(target_scale);
        }

        let confirming = self.confirming;
        let label_anim = use_animation_with_dependencies(&confirming, move |conf, confirming| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *confirming { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(CONFIRM_LABEL)
                .function(Function::Fn(|t, _| ease(t)))
        });
        let label_t = label_anim.get().value().clamp(0.0, 1.0);

        let colors = ButtonColors::for_active_space(
            &core.read_slices(crate::ui::core_view::SliceMask::SPACES),
            theme.scheme,
            theme.rgba(ThemeRole::Accent),
        );
        let (_background, foreground) = if confirming {
            (Color::from_rgb(220, 53, 69), Color::WHITE)
        } else if *hovered.read() {
            (colors.hover.to_color(), colors.primary.to_color())
        } else {
            (colors.rest.to_color(), colors.primary.to_color())
        };

        let action = self.action;
        let run = move || core.invoke_or_log(action.command());
        let run_key = run.clone();

        let label_width = CONFIRM_LABEL_WIDTH.min(CONFIRM_LABEL_MAX) * label_t;
        let label = (action == GlanceAction::Close && label_t > 0.0).then(|| {
            rect()
                .width(Size::px(label_width))
                .margin(Gaps::new(0.0, 0.0, 0.0, CONFIRM_LABEL_GAP * label_t))
                .overflow(Overflow::Clip)
                .child(label().text("Confirm").font_size(13.0).max_lines(1).color(Color::WHITE))
        });

        let width = BUTTON_SIZE
            + if action == GlanceAction::Close {
                label_width + CONFIRM_LABEL_GAP * label_t
            } else {
                0.0
            };
        let mut button = rect().scale(scale_anim.get().value()).child(
            surface_glass(999.0).child(
                rect()
                    .width(Size::px(width))
                    .height(Size::px(BUTTON_SIZE))
                    .padding(Gaps::new_all(BUTTON_PADDING))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::Center)
                    .corner_radius(CornerRadius::new_all(999.0))
                    .cursor(CursorIcon::Pointer)
                    .a11y_id(a11y_id)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(action.label())
                    .a11y_focusable(true)
                    .on_pointer_over(move |_| hovered.set(true))
                    .on_pointer_out(move |_| {
                        hovered.set(false);
                        pressed.set(false);
                    })
                    .on_pointer_down(move |e: Event<PointerEventData>| {
                        e.stop_propagation();
                        pressed.set(true);
                    })
                    .on_global_pointer_up(move |_| {
                        pressed.set_if_modified(false);
                    })
                    .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        run();
                    })
                    .on_key_down(move |e: Event<KeyboardEventData>| {
                        if matches!(e.key, Key::Named(NamedKey::Enter)) || e.key == Key::Character(" ".into()) {
                            e.stop_propagation();
                            e.prevent_default();
                            run_key();
                        }
                    })
                    .child(Icon::new(action.icon()).size(IconSize::Regular).color(foreground))
                    .maybe_child(label),
            ),
        );
        if focus() != Focus::Not {
            button = button.border(
                Border::new()
                    .width(2.0)
                    .alignment(BorderAlignment::Outer)
                    .fill(theme.color(ThemeRole::FocusRing)),
            );
        }
        let _ = motion::HOVER;
        button
    }
}
