/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Settings → Look and Feel: the browser's layout as pictures of it, the colour scheme, the glass with its two tall
//! sliders, compact mode, tabs, the touchpad, and media.

use crate::ui::core_view::{CoreView, use_core};
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::tile::{DETAIL_TILE_HEIGHT, Plate, detail_color, plate_color, plate_edge};
use crate::ui::kit::{
    FillSlider, IconDisc, IconSize, TILE_GAP, focus_ring_border, mix_color, use_interactive_feedback, use_vivid,
};
use crate::ui::liquid_glass::Corners;
use crate::ui::liquid_glass::spring::{EASE, use_transition};
use crate::ui::settings::controls::{
    SettingsButton, SettingsChoiceRow, section_heading_with_action, settings_card, settings_group_section,
    subsection_heading,
};
use crate::ui::settings::tiles::{CARD_RADIUS, PickSetting, SettingTile, tile_grid, tile_row, use_page_width};
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{CompactHide, SidebarSide, ThemeScheme, ToolbarLayout};
use zendia_browser_core::settings::SettingsGroupId;

/// The glass sliders rest on every this many percent.
const GLASS_STEP: usize = 5;
/// The most a glass slider goes to: tint in percent of the whole, blur in percent of its usual strength.
const MOST_TINT: usize = 100;
const MOST_BLUR: usize = 200;

#[derive(Clone, PartialEq)]
pub struct LookAndFeelGroup;

/// A glass slider: the setting `key`, in steps up to `most` percent.
fn glass_slider(
    core: &CoreView,
    key: &'static str,
    icon: &'static str,
    title: &'static str,
    percent: usize,
    most: usize,
    disabled: bool,
) -> Element {
    let core = core.clone();
    let step = GLASS_STEP * most / 100;
    FillSlider::new(
        icon,
        title,
        (0..=most / step).map(|index| format!("{}%", index * step)).collect(),
        (percent + step / 2) / step,
        move |index: usize| {
            core.invoke_or_log(Command::SettingsSet {
                key: key.to_string(),
                value: (index * step).to_string(),
            });
        },
    )
    // The glass changes under the hand.
    .live(true)
    .disabled(disabled)
    // As tall as the two rows of tiles beside it, with its name under it.
    .size(78.0, 2.0 * DETAIL_TILE_HEIGHT + TILE_GAP - 20.0)
    .key(key)
    .into_element()
}

impl Component for LookAndFeelGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let width = use_page_width();
        let (layout, settings, theme_settings) = {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(SliceMask::LAYOUT | SliceMask::SETTINGS | SliceMask::THEME);
            (model.layout.clone(), model.settings.clone(), model.theme.clone())
        };
        // Either of these fixes the glass at a near-opaque coat.
        let glass_fixed = settings.glass_reduce_transparency || settings.glass_increase_contrast;

        let reset_core = core.clone();
        let head = section_heading_with_action(
            "Look and Feel",
            Some("Where tabs and toolbars go, light or dark, and how the glass looks."),
            Some(
                SettingsButton::new("Reset", move |_| {
                    reset_core.invoke_or_log(Command::SettingsResetGroup {
                        group: SettingsGroupId::LookAndFeel,
                    });
                })
                .icon("reset")
                .key("reset-look-and-feel")
                .into_element(),
            ),
        );

        let pictures = [
            (ToolbarLayout::Single, "Sidebar only", "layout-single"),
            (ToolbarLayout::Multiple, "Sidebar and toolbar", "layout-multiple"),
            (ToolbarLayout::Collapsed, "Collapsed sidebar", "layout-collapsed"),
        ]
        .into_iter()
        .map(|(option, title, key)| {
            let core = core.clone();
            LayoutPicture {
                layout: option,
                side: layout.sidebar_side,
                title,
                selected: layout.toolbar_layout == option,
                on_press: EventHandler::new(move |()| {
                    core.invoke_or_log(Command::LayoutSetToolbarLayout { layout: option });
                }),
                key: DiffKey::from(&key),
            }
            .into_element()
        })
        .collect();
        let side_core = core.clone();
        let side = SettingsChoiceRow::new(
            "Sidebar position",
            match layout.sidebar_side {
                SidebarSide::Left => "left",
                SidebarSide::Right => "right",
            },
            vec![
                ("left".to_string(), "Left".to_string()),
                ("right".to_string(), "Right".to_string()),
            ],
            move |value: String| {
                side_core.invoke_or_log(Command::SidebarSetSide {
                    side: if value == "right" {
                        SidebarSide::Right
                    } else {
                        SidebarSide::Left
                    },
                });
            },
        )
        .key("sidebar-side")
        .into_element();

        let scheme_core = core.clone();
        let scheme = PickSetting {
            options: vec![
                (
                    "system".into(),
                    "auto-appearance",
                    "System".into(),
                    "As the desktop".into(),
                ),
                ("light".into(), "light", "Light".into(), "Tokyonight Day".into()),
                ("dark".into(), "dark", "Dark".into(), "Tokyonight Moon".into()),
            ],
            selected: theme_settings.scheme.as_str().to_string(),
            on_select: EventHandler::new(move |value: String| {
                scheme_core.invoke_or_log(Command::ThemeSet {
                    scheme: ThemeScheme::parse(&value),
                    overrides: None,
                });
            }),
        };
        let websites_core = core.clone();
        let websites = SettingsChoiceRow::new(
            "Websites",
            theme_settings.websites.as_str(),
            vec![
                ("system".to_string(), "Same as Zendia".to_string()),
                ("light".to_string(), "Light".to_string()),
                ("dark".to_string(), "Dark".to_string()),
            ],
            move |value: String| {
                if let Some(scheme) = ThemeScheme::parse(&value) {
                    websites_core.invoke_or_log(Command::ThemeSetWebsites { scheme });
                }
            },
        )
        .description("Some sites change only when you reload them")
        .key("theme-websites")
        .into_element();

        let sliders = [
            glass_slider(
                &core,
                "glass.tinting",
                "tint",
                "Tint",
                usize::from(settings.glass_tinting_percent),
                MOST_TINT,
                glass_fixed,
            ),
            glass_slider(
                &core,
                "glass.blur",
                "blur",
                "Blur",
                usize::from(settings.glass_blur_percent),
                MOST_BLUR,
                glass_fixed,
            ),
        ];
        let glass_tiles = vec![
            SettingTile::new("glass.adaptive", "adaptive-glass", "Adaptive")
                .detail("Bars and menus turn light or dark with the page behind them")
                .into_element(),
            SettingTile::new("glass.reduce_transparency", "transparency", "Less transparency")
                .detail("Glass becomes a nearly solid, frosted coat")
                .into_element(),
            SettingTile::new("glass.increase_contrast", "contrast-more", "More contrast")
                .detail("Stronger text and crisp edges round every control")
                .into_element(),
            SettingTile::new("glass.reduce_motion", "motion-off", "Less motion")
                .detail("Plain fades instead of springs and stretching")
                .into_element(),
        ];
        let glass = if width >= 560.0 {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .spacing(TILE_GAP)
                .children(sliders)
                .child(rect().width(Size::flex(1.0)).child(tile_grid(width, glass_tiles)))
                .into_element()
        } else {
            rect()
                .width(Size::fill())
                .spacing(TILE_GAP)
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .spacing(TILE_GAP)
                        .children(sliders),
                )
                .child(tile_grid(width, glass_tiles))
                .into_element()
        };

        let compact = layout.compact_mode;
        let hide_core = core.clone();
        let hides = PickSetting {
            options: vec![
                ("both".into(), "hide-both", "Both".into(), "Only the page".into()),
                (
                    "sidebar".into(),
                    "hide-tab-bar",
                    "Tab bar".into(),
                    "Toolbar stays".into(),
                ),
                ("toolbar".into(), "hide-top-bar", "Top bar".into(), "Tabs stay".into()),
            ],
            selected: layout.compact_hide.as_str().to_string(),
            on_select: EventHandler::new(move |value: String| {
                if let Some(hide) = CompactHide::parse(&value) {
                    hide_core.invoke_or_log(Command::LayoutSetCompactHide { hide });
                }
            }),
        };

        rect()
            .width(Size::fill())
            .spacing(24.0)
            .child(head)
            .child(settings_group_section(vec![
                subsection_heading("Layout", None),
                tile_row(pictures),
                settings_card(vec![side]),
            ]))
            .child(settings_group_section(vec![
                subsection_heading("Colour scheme", None),
                scheme.into_element(),
                settings_card(vec![websites]),
            ]))
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(TILE_GAP)
                    .child(subsection_heading("Liquid Glass", None))
                    .child(glass)
                    .maybe_child(glass_fixed.then(|| {
                        rect().padding(Gaps::new(0.0, 8.0, 0.0, 8.0)).child(
                            label()
                                .text("Tint and blur are fixed while Less transparency or More contrast is on.")
                                .font_size(11.5)
                                .color(detail_color(&theme)),
                        )
                    })),
            )
            .child(settings_group_section(vec![
                subsection_heading("Tabs and motion", None),
                tile_grid(
                    width,
                    vec![
                        SettingTile::new("tabs.show_newtab_vertical", "new-tab", "New tab button")
                            .detail("A button for a new tab in the list of tabs")
                            .into_element(),
                        SettingTile::new("tabs.newtab_button_top", "new-tab-top", "Button at the top")
                            .detail("The new tab button goes over the tabs, not under them")
                            .disabled(!settings.show_new_tab_on_tab_list)
                            .into_element(),
                        SettingTile::new("layout.tab_switch_motion", "motion", "Animate switching")
                            .detail("The page moves as you go from tab to tab")
                            .into_element(),
                        SettingTile::new("display.limit_60fps", "frame-rate", "Limit to 60 fps")
                            .detail("Saves power on a display that is faster, such as 144 Hz")
                            .into_element(),
                    ],
                ),
            ]))
            .child(settings_group_section(vec![
                subsection_heading("Compact mode", Some("The bars tuck away and the page has the window.")),
                tile_row(vec![
                    SettingTile::new("layout.compact_mode", "compact-mode", "Compact mode").into_element(),
                    SettingTile::new("fullscreen.autohide", "fullscreen", "Hide in full screen").into_element(),
                ]),
                hides.into_element(),
                tile_grid(
                    width,
                    vec![
                        SettingTile::new("compact.show_on_hover", "edge-hover", "Show on hover")
                            .detail("Bars come back when the pointer nears the window's edge")
                            .disabled(!compact)
                            .into_element(),
                        SettingTile::new("compact.toolbar_flash_popup", "flash-toolbar", "Show on tab change")
                            .detail("The toolbar shows for a moment as you switch or open tabs")
                            .disabled(!compact)
                            .into_element(),
                        SettingTile::new("compact.animate_sidebar", "slide-sidebar", "Slide the sidebar")
                            .detail("The sidebar slides into view instead of appearing")
                            .disabled(!compact)
                            .into_element(),
                        SettingTile::new(
                            "compact.show_background_tab_toast",
                            "background-tab",
                            "Say when a tab opens",
                        )
                        .detail("A short notice when a tab opens behind this one")
                        .disabled(!compact)
                        .into_element(),
                    ],
                ),
            ]))
            .child(settings_group_section(vec![
                subsection_heading("Touchpad and window", None),
                tile_grid(
                    width,
                    vec![
                        SettingTile::new("gestures.swipe_navigation", "swipe", "Swipe to go back")
                            .detail("Two fingers sideways, when the page can't scroll that way")
                            .into_element(),
                        SettingTile::new("gestures.pinch_zoom", "pinch", "Pinch to zoom")
                            .detail("Hold Shift while pinching to go back to 100%")
                            .into_element(),
                        SettingTile::new("window.drag_from_content", "move", "Drag by the page")
                            .detail("Empty space at the top of a website moves the window, as a title bar does")
                            .into_element(),
                    ],
                ),
            ]))
            .child(settings_group_section(vec![
                subsection_heading("Media", None),
                tile_grid(
                    width,
                    vec![
                        SettingTile::new("media.controls_enabled", "media", "Controls in the sidebar")
                            .detail("Play, pause and skip what plays in another tab")
                            .into_element(),
                        SettingTile::new("media.hardware_keys_enabled", "media-keys", "Media keys")
                            .detail("Your keyboard, headset and desktop control playback")
                            .into_element(),
                        SettingTile::new("pip.video_toggle_enabled", "picture-in-picture", "Picture-in-Picture")
                            .detail("A button on videos that floats them over other windows")
                            .into_element(),
                        SettingTile::new("pip.enable_when_switching_tabs", "video-out", "Float by itself")
                            .detail("A playing video floats when you go to another tab")
                            .into_element(),
                        SettingTile::new("pip.respect_disable_pip", "globe", "Let sites refuse it")
                            .detail("No floating where a website has turned Picture-in-Picture off")
                            .into_element(),
                    ],
                ),
            ]))
    }
}

/// The narrowest page on which the pictures of the layouts have their names on one line.
const NARROW_PICTURES: f32 = 470.0;
/// How tall the picture of a layout is.
const PICTURE_HEIGHT: f32 = 118.0;

/// A browser layout as a small picture of it, with the sidebar on the side it is on. The chosen one has a green ring
/// and a lit tick.
#[derive(Clone, PartialEq)]
struct LayoutPicture {
    layout: ToolbarLayout,
    side: SidebarSide,
    title: &'static str,
    selected: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl Component for LayoutPicture {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let on_press = self.on_press.clone();
        let target = if self.selected { 1.0 } else { 0.0 };
        let mut chosen = use_transition(target);
        if chosen.target() != target {
            chosen.set(target, 0.2, EASE);
        }
        // Too narrow for a name on one line: it takes as many as it needs, and the ring alone marks the choice.
        let narrow = use_page_width() < NARROW_PICTURES;

        let (chrome, page, pill) = match theme.scheme {
            ResolvedScheme::Dark => (
                Rgba::rgb(44, 48, 70).to_color(),
                Rgba::rgb(24, 26, 38).to_color(),
                Rgba::from_rgb_alpha(255, 255, 255, 0.20).to_color(),
            ),
            ResolvedScheme::Light => (
                Rgba::rgb(228, 231, 242).to_color(),
                Rgba::rgb(255, 255, 255).to_color(),
                Rgba::from_rgb_alpha(20, 24, 42, 0.16).to_color(),
            ),
        };
        let bar = move |width: Size, height: f32, colour: Color| {
            rect()
                .width(width)
                .height(Size::px(height))
                .corner_radius(CornerRadius::new_all(height / 2.0))
                .background(colour)
        };
        let has_top = self.layout != ToolbarLayout::Single;
        let sidebar_width = if self.layout == ToolbarLayout::Collapsed {
            12.0
        } else {
            46.0
        };
        let sidebar = rect()
            .width(Size::px(sidebar_width))
            .height(Size::fill())
            .padding(Gaps::new(3.0, 0.0, 0.0, 0.0))
            .spacing(5.0)
            .maybe_child((!has_top).then(|| bar(Size::fill(), 9.0, pill)))
            .child(bar(Size::fill(), 9.0, vivid.on.to_color()))
            .child(bar(Size::fill(), 9.0, pill))
            .child(bar(Size::fill(), 9.0, pill));
        let content = rect()
            .width(Size::flex(1.0))
            .height(Size::fill())
            .corner_radius(CornerRadius::new_all(7.0))
            .background(page);
        let body = rect()
            .width(Size::fill())
            .height(Size::flex(1.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .spacing(6.0);
        let body = match self.side {
            SidebarSide::Left => body.child(sidebar).child(content),
            SidebarSide::Right => body.child(content).child(sidebar),
        };
        let browser = rect()
            .width(Size::fill())
            .height(Size::px(PICTURE_HEIGHT))
            .corner_radius(CornerRadius::new_all(CARD_RADIUS - 9.0))
            .background(chrome)
            .padding(Gaps::new_all(6.0))
            .spacing(6.0)
            .content(Content::Flex)
            .maybe_child(has_top.then(|| {
                rect()
                    .width(Size::fill())
                    .height(Size::px(9.0))
                    .direction(Direction::Horizontal)
                    .spacing(5.0)
                    .child(bar(Size::px(14.0), 9.0, pill))
                    .child(bar(Size::percent(55.0), 9.0, pill))
            }))
            .child(body);

        let t = chosen.value();
        let rest = plate_color(&theme, Plate::Rest);
        let ring = Border::new()
            .width(2.5)
            .alignment(BorderAlignment::Inner)
            .fill(mix_color(Color::TRANSPARENT, vivid.on.to_color(), t));
        let edge = if t > 0.0 { ring } else { plate_edge(&theme) };
        let padding = Gaps::new(9.0, 9.0, 10.0, 9.0);
        liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(liquid.lift_in(Corners::Fixed(CARD_RADIUS), padding))
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::RadioButton)
                .a11y_alt(format!("Browser layout: {}", self.title))
                .width(Size::flex(1.0))
                .padding(padding)
                .spacing(9.0)
                .corner_radius(CornerRadius::new_all(CARD_RADIUS))
                .background(feedback.background(
                    rest,
                    plate_color(&theme, Plate::Hover),
                    plate_color(&theme, Plate::Open),
                ))
                .border(focus_ring_border(focus() == Focus::Keyboard, &theme, edge))
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |_| on_press.call(()))
                .on_key_down(move |e: Event<KeyboardEventData>| {
                    if e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " ") {
                        e.stop_propagation();
                    }
                })
                .child(browser)
                .child(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(0.0, 2.0, 0.0, 4.0))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(6.0)
                        .child(
                            label()
                                .width(Size::flex(1.0))
                                .text(self.title)
                                .font_size(if narrow { 11.5 } else { 13.0 })
                                .font_weight(FontWeight::SEMI_BOLD)
                                .max_lines(if narrow { 3 } else { 1 })
                                .text_align(if narrow { TextAlign::Center } else { TextAlign::Start })
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(theme.color(ThemeRole::Text)),
                        )
                        .maybe_child((!narrow).then(|| {
                            // Holds its place, so choosing a layout moves nothing.
                            rect().width(Size::px(20.0)).height(Size::px(20.0)).maybe_child(
                                self.selected
                                    .then(|| IconDisc::new("check").size(20.0).icon_size(IconSize::Small).on(true)),
                            )
                        })),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone()
    }
}
