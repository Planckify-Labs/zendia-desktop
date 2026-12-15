/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Look and Feel settings group: Browser Layout preview cards, vertical tabs, compact mode, window dragging, and theme.

use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::{KitSlider, focus_ring_border, use_interactive_feedback};
use crate::ui::liquid_glass::Corners;
use crate::ui::settings::controls::{
    SettingsButton, SettingsCheckboxRow, SettingsChoiceRow, SettingsToggleRow, section_heading,
    section_heading_with_action, settings_group_section, subsection_heading,
};
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{CompactHide, SidebarSide, ThemeScheme, ToolbarLayout};
use zendia_browser_core::settings::SettingsGroupId;

#[derive(Clone, PartialEq)]
pub struct LookAndFeelGroup;

impl Component for LookAndFeelGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let (layout, browser_settings, theme_settings) = {
            let model = core.model().read();
            (model.layout.clone(), model.settings.clone(), model.theme.clone())
        };

        let glass_sliders_overridden =
            browser_settings.glass_reduce_transparency || browser_settings.glass_increase_contrast;

        let core_single = core.clone();
        let core_multi = core.clone();
        let core_collapsed = core.clone();
        let core_side = core.clone();
        let core_newtab = core.clone();
        let core_newtab_top = core.clone();
        let core_compact = core.clone();
        let core_compact_hide = core.clone();
        let core_flash = core.clone();
        let core_hover = core.clone();
        let core_animate = core.clone();
        let core_toast = core.clone();
        let core_fs_autohide = core.clone();
        let core_swipe_nav = core.clone();
        let core_pinch_zoom = core.clone();
        let core_drag = core.clone();
        let core_fps = core.clone();
        let core_media_controls = core.clone();
        let core_media_hw_keys = core.clone();
        let core_pip_toggle = core.clone();
        let core_pip_auto = core.clone();
        let core_pip_respect = core.clone();
        let core_motion = core.clone();
        let core_scheme = core.clone();
        let core_glass_tinting = core.clone();
        let core_glass_blur = core.clone();
        let core_glass_adaptive = core.clone();
        let core_glass_reduce_trans = core.clone();
        let core_glass_contrast = core.clone();
        let core_glass_motion = core.clone();
        let core_reset = core.clone();

        let scheme_str = match theme_settings.scheme {
            ThemeScheme::System => "system",
            ThemeScheme::Light => "light",
            ThemeScheme::Dark => "dark",
        };
        let side_str = match layout.sidebar_side {
            SidebarSide::Left => "left",
            SidebarSide::Right => "right",
        };

        rect()
            .width(Size::fill())
            .spacing(22.0)
            .child(section_heading_with_action(
                "Sidebar and tabs layout",
                Some("Configure how toolbars, vertical tabs, compact mode, and theme colors appear."),
                Some(
                    SettingsButton::new("Reset defaults", move |_| {
                        core_reset.invoke_or_log(Command::SettingsResetGroup {
                            group: SettingsGroupId::LookAndFeel,
                        });
                    })
                    .icon("reload")
                    .key("reset-look-and-feel")
                    .into_element(),
                ),
            ))
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(12.0)
                    .child(subsection_heading(
                        "Browser Layout",
                        Some("Choose the layout that suits you best"),
                    ))
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::wrap())
                            .spacing(20.0)
                            .child(LayoutPreviewCard {
                                layout: ToolbarLayout::Single,
                                title: "Only Sidebar",
                                selected: layout.toolbar_layout == ToolbarLayout::Single,
                                on_press: EventHandler::new(move |_| {
                                    core_single.invoke_or_log(Command::LayoutSetToolbarLayout {
                                        layout: ToolbarLayout::Single,
                                    });
                                }),
                                key: DiffKey::from(&"layout-single"),
                            })
                            .child(LayoutPreviewCard {
                                layout: ToolbarLayout::Multiple,
                                title: "Sidebar and Top Toolbar",
                                selected: layout.toolbar_layout == ToolbarLayout::Multiple,
                                on_press: EventHandler::new(move |_| {
                                    core_multi.invoke_or_log(Command::LayoutSetToolbarLayout {
                                        layout: ToolbarLayout::Multiple,
                                    });
                                }),
                                key: DiffKey::from(&"layout-multiple"),
                            })
                            .child(LayoutPreviewCard {
                                layout: ToolbarLayout::Collapsed,
                                title: "Collapsed Sidebar",
                                selected: layout.toolbar_layout == ToolbarLayout::Collapsed,
                                on_press: EventHandler::new(move |_| {
                                    core_collapsed.invoke_or_log(Command::LayoutSetToolbarLayout {
                                        layout: ToolbarLayout::Collapsed,
                                    });
                                }),
                                key: DiffKey::from(&"layout-collapsed"),
                            }),
                    ),
            )
            .child(settings_group_section(vec![
                subsection_heading("Vertical Tabs", Some("Manage your tabs in a vertical layout")),
                SettingsChoiceRow::new(
                    "Sidebar position",
                    side_str,
                    vec![
                        ("left".to_string(), "Left side".to_string()),
                        ("right".to_string(), "Right side".to_string()),
                    ],
                    move |val: String| {
                        let side = if val == "right" {
                            SidebarSide::Right
                        } else {
                            SidebarSide::Left
                        };
                        core_side.invoke_or_log(Command::SidebarSetSide { side });
                    },
                )
                .key("sidebar-side")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Show New Tab Button on Tab List",
                    browser_settings.show_new_tab_on_tab_list,
                    move |next: bool| {
                        core_newtab.invoke_or_log(Command::SettingsSet {
                            key: "tabs.show_newtab_vertical".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .key("show-newtab")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Move the new tab button to the top",
                    browser_settings.new_tab_button_top,
                    move |next: bool| {
                        core_newtab_top.invoke_or_log(Command::SettingsSet {
                            key: "tabs.newtab_button_top".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .indent(true)
                .disabled(!browser_settings.show_new_tab_on_tab_list)
                .key("newtab-top")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Animate page transition when switching tabs",
                    layout.tab_switch_motion,
                    move |next| {
                        core_motion.invoke_or_log(Command::LayoutSetTabSwitchMotion { enabled: next });
                    },
                )
                .key("tab-motion")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Limit to 60 frames per second",
                    browser_settings.limit_frame_rate_60,
                    move |next: bool| {
                        core_fps.invoke_or_log(Command::SettingsSet {
                            key: "display.limit_60fps".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .description(
                    "Scrolling and animations follow your display's refresh rate, such as 100 or 144 Hz. Limit them \
                     to 60 to save power.",
                )
                .key("limit-60fps")
                .into_element(),
            ]))
            .child(section_heading("Theme Settings", None))
            .child(settings_group_section(vec![
                subsection_heading(
                    "Tokyonight Appearance",
                    Some("Switch between system appearance, Dark (Tokyonight Moon), and Light (Tokyonight Day)."),
                ),
                SettingsChoiceRow::new(
                    "Color scheme",
                    scheme_str,
                    vec![
                        ("system".to_string(), "System".to_string()),
                        ("dark".to_string(), "Dark".to_string()),
                        ("light".to_string(), "Light".to_string()),
                    ],
                    move |val: String| {
                        let scheme = match val.as_str() {
                            "light" => ThemeScheme::Light,
                            "dark" => ThemeScheme::Dark,
                            _ => ThemeScheme::System,
                        };
                        core_scheme.invoke_or_log(Command::ThemeSet {
                            scheme: Some(scheme),
                            overrides: None,
                        });
                    },
                )
                .key("theme-scheme")
                .into_element(),
            ]))
            .child(settings_group_section(vec![
                subsection_heading(
                    "Liquid Glass",
                    Some("Tune transparency, frost blur, adaptive backdrop probing, and accessibility for Liquid Glass surfaces."),
                ),
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(4.0, 4.0, 6.0, 4.0))
                    .spacing(6.0)
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .main_align(Alignment::SpaceBetween)
                            .spacing(16.0)
                            .child(
                                rect()
                                    .width(Size::flex(1.0))
                                    .spacing(4.0)
                                    .child(
                                        label()
                                            .text(format!(
                                                "Glass tinting · {}% (Clear → Tinted)",
                                                browser_settings.glass_tinting_percent
                                            ))
                                            .font_size(12.5)
                                            .color(if glass_sliders_overridden {
                                                theme.color(ThemeRole::TextMuted)
                                            } else {
                                                theme.color(ThemeRole::Text)
                                            }),
                                    )
                                    .child(
                                        KitSlider::new(browser_settings.glass_tinting())
                                            .range(0.0, 1.0)
                                            .step(Some(0.05))
                                            .disabled(glass_sliders_overridden)
                                            .width(Size::fill())
                                            .key("glass-tinting-slider")
                                            .on_change(move |val: f32| {
                                                let pct = (val.clamp(0.0, 1.0) * 100.0).round() as u8;
                                                core_glass_tinting.invoke_or_log(Command::SettingsSet {
                                                    key: "glass.tinting".to_string(),
                                                    value: pct.to_string(),
                                                });
                                            }),
                                    ),
                            )
                            .child(
                                rect()
                                    .width(Size::flex(1.0))
                                    .spacing(4.0)
                                    .child(
                                        label()
                                            .text(format!("Glass blur · {}%", browser_settings.glass_blur_percent))
                                            .font_size(12.5)
                                            .color(if glass_sliders_overridden {
                                                theme.color(ThemeRole::TextMuted)
                                            } else {
                                                theme.color(ThemeRole::Text)
                                            }),
                                    )
                                    .child(
                                        KitSlider::new(browser_settings.glass_blur_scale())
                                            .range(0.0, 2.0)
                                            .step(Some(0.1))
                                            .disabled(glass_sliders_overridden)
                                            .width(Size::fill())
                                            .key("glass-blur-slider")
                                            .on_change(move |val: f32| {
                                                let pct = (val.clamp(0.0, 2.0) * 100.0).round() as u16;
                                                core_glass_blur.invoke_or_log(Command::SettingsSet {
                                                    key: "glass.blur".to_string(),
                                                    value: pct.to_string(),
                                                });
                                            }),
                                    ),
                            ),
                    )
                    .maybe_child(glass_sliders_overridden.then(|| {
                        label()
                            .text(
                                "Locked to a near-opaque frosted coat while Reduce transparency or Increase contrast \
                                 is on.",
                            )
                            .font_size(11.5)
                            .color(theme.color(ThemeRole::TextMuted))
                    }))
                    .into_element(),
                SettingsToggleRow::new(
                    "Adaptive floating glass",
                    browser_settings.glass_adaptive,
                    move |next: bool| {
                        core_glass_adaptive.invoke_or_log(Command::SettingsSet {
                            key: "glass.adaptive".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .description("Adapt floating glass bars, buttons, and menus to light or dark page content behind them.")
                .key("glass-adaptive")
                .into_element(),
                SettingsToggleRow::new(
                    "Reduce transparency",
                    browser_settings.glass_reduce_transparency,
                    move |next: bool| {
                        core_glass_reduce_trans.invoke_or_log(Command::SettingsSet {
                            key: "glass.reduce_transparency".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .description("Use frostier, near-opaque glass coats across windows and floating surfaces.")
                .key("glass-reduce-transparency")
                .into_element(),
                SettingsToggleRow::new(
                    "Increase contrast",
                    browser_settings.glass_increase_contrast,
                    move |next: bool| {
                        core_glass_contrast.invoke_or_log(Command::SettingsSet {
                            key: "glass.increase_contrast".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .description("Raise APCA ink contrast targets and add crisp borders around glass controls.")
                .key("glass-increase-contrast")
                .into_element(),
                SettingsToggleRow::new(
                    "Reduce glass motion",
                    browser_settings.glass_reduce_motion,
                    move |next: bool| {
                        core_glass_motion.invoke_or_log(Command::SettingsSet {
                            key: "glass.reduce_motion".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .description("Replace spring flex and gel overshoot on glass controls with plain fades.")
                .key("glass-reduce-motion")
                .into_element(),
            ]))
            .child(settings_group_section(vec![
                subsection_heading("Show in compact view", Some("Only show the toolbars you use!")),
                SettingsCheckboxRow::new("Enable Zendia's compact mode", layout.compact_mode, move |next| {
                    core_compact.invoke_or_log(Command::LayoutSetCompactMode { enabled: next });
                })
                .key("compact-enabled")
                .into_element(),
                SettingsChoiceRow::new(
                    "Compact mode hides",
                    layout.compact_hide.as_str(),
                    vec![
                        ("both".to_string(), "Hide Both".to_string()),
                        ("sidebar".to_string(), "Hide Tab Bar".to_string()),
                        ("toolbar".to_string(), "Hide Top Bar".to_string()),
                    ],
                    move |val: String| {
                        if let Some(hide) = CompactHide::parse(&val) {
                            core_compact_hide.invoke_or_log(Command::LayoutSetCompactHide { hide });
                        }
                    },
                )
                .key("compact-hide")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Briefly make the toolbar popup when switching or opening new tabs in compact mode",
                    browser_settings.compact_toolbar_flash_popup,
                    move |next: bool| {
                        core_flash.invoke_or_log(Command::SettingsSet {
                            key: "compact.toolbar_flash_popup".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .indent(true)
                .key("compact-flash")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Show hidden toolbars when hovering near the window edge",
                    browser_settings.compact_show_on_hover,
                    move |next: bool| {
                        core_hover.invoke_or_log(Command::SettingsSet {
                            key: "compact.show_on_hover".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .indent(true)
                .key("compact-hover")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Animate sidebar reveal in compact mode",
                    browser_settings.compact_animate_sidebar,
                    move |next: bool| {
                        core_animate.invoke_or_log(Command::SettingsSet {
                            key: "compact.animate_sidebar".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .indent(true)
                .key("compact-animate")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Show notification toast when opening a tab in the background",
                    browser_settings.compact_show_background_tab_toast,
                    move |next: bool| {
                        core_toast.invoke_or_log(Command::SettingsSet {
                            key: "compact.show_background_tab_toast".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .indent(true)
                .key("compact-toast")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Hide toolbars in full screen",
                    browser_settings.fullscreen_autohide,
                    move |next: bool| {
                        core_fs_autohide.invoke_or_log(Command::SettingsSet {
                            key: "fullscreen.autohide".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .key("fullscreen-autohide")
                .into_element(),
            ]))
            .child(settings_group_section(vec![
                subsection_heading(
                    "Touchpad Gestures",
                    Some("Navigate history and zoom pages directly from your touchpad."),
                ),
                SettingsToggleRow::new(
                    "Swipe to go back and forward",
                    browser_settings.touchpad_swipe_navigation,
                    move |next: bool| {
                        core_swipe_nav.invoke_or_log(Command::SettingsSet {
                            key: "gestures.swipe_navigation".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .description("Swipe horizontally with two fingers when the page is at its scroll edge.")
                .key("gestures-swipe-nav")
                .into_element(),
                SettingsToggleRow::new(
                    "Pinch to zoom",
                    browser_settings.touchpad_pinch_zoom,
                    move |next: bool| {
                        core_pinch_zoom.invoke_or_log(Command::SettingsSet {
                            key: "gestures.pinch_zoom".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .description("Pinch with two fingers to zoom pages smoothly; hold Shift while pinching to reset zoom.")
                .key("gestures-pinch-zoom")
                .into_element(),
            ]))
            .child(settings_group_section(vec![
                subsection_heading(
                    "Window dragging",
                    Some("Move the window by dragging empty space at the top of websites, just like the titlebar."),
                ),
                SettingsCheckboxRow::new(
                    "Allow dragging the window from web pages",
                    browser_settings.window_drag_from_content,
                    move |next: bool| {
                        core_drag.invoke_or_log(Command::SettingsSet {
                            key: "window.drag_from_content".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .key("window-drag")
                .into_element(),
            ]))
            .child(section_heading("Media & Picture-in-Picture", None))
            .child(settings_group_section(vec![
                subsection_heading(
                    "Media Controls",
                    Some("Control background audio and video playback from the sidebar and system media keys."),
                ),
                SettingsCheckboxRow::new(
                    "Show media controls in the sidebar",
                    browser_settings.media_controls_enabled,
                    move |next: bool| {
                        core_media_controls.invoke_or_log(Command::SettingsSet {
                            key: "media.controls_enabled".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .key("media-controls-enabled")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Control media via keyboard, headset, or virtual interface",
                    browser_settings.media_hardware_keys_enabled,
                    move |next: bool| {
                        core_media_hw_keys.invoke_or_log(Command::SettingsSet {
                            key: "media.hardware_keys_enabled".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .key("media-hardware-keys-enabled")
                .into_element(),
                subsection_heading(
                    "Picture-in-Picture",
                    Some("Pop videos out into an always-on-top floating window while browsing other tabs."),
                ),
                SettingsCheckboxRow::new(
                    "Enable Picture-in-Picture video controls",
                    browser_settings.pip_video_toggle_enabled,
                    move |next: bool| {
                        core_pip_toggle.invoke_or_log(Command::SettingsSet {
                            key: "pip.video_toggle_enabled".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .key("pip-video-toggle-enabled")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Enable Picture-in-Picture automatically when switching tabs",
                    browser_settings.pip_enable_when_switching_tabs,
                    move |next: bool| {
                        core_pip_auto.invoke_or_log(Command::SettingsSet {
                            key: "pip.enable_when_switching_tabs".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .key("pip-auto-tab-switch")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Respect sites' disablePictureInPicture attribute",
                    browser_settings.pip_respect_disable_pip,
                    move |next: bool| {
                        core_pip_respect.invoke_or_log(Command::SettingsSet {
                            key: "pip.respect_disable_pip".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .key("pip-respect-disable-pip")
                .into_element(),
            ]))
    }
}

/// Visual layout picker card matching Zen's three Browser Layout preview tiles (`250px` wide, `4px` selected border,
/// `3px` label gap, bold title, no `"Active"` pill badge).
#[derive(Clone, PartialEq)]
struct LayoutPreviewCard {
    layout: ToolbarLayout,
    title: &'static str,
    selected: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for LayoutPreviewCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for LayoutPreviewCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let feedback_liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let on_press = self.on_press.clone();

        let backdrop = LinearGradient::new()
            .angle(135.0)
            .stop((Rgba::rgb(214, 118, 168).to_color(), 0.0))
            .stop((Rgba::rgb(138, 92, 184).to_color(), 52.0))
            .stop((Rgba::rgb(68, 86, 168).to_color(), 100.0));

        let chrome_bg = match theme.scheme {
            ResolvedScheme::Dark => Rgba::rgb(34, 37, 54).to_color(),
            ResolvedScheme::Light => Rgba::rgb(236, 238, 246).to_color(),
        };
        let page_bg = match theme.scheme {
            ResolvedScheme::Dark => Rgba::rgb(22, 24, 36).to_color(),
            ResolvedScheme::Light => Rgba::rgb(255, 255, 255).to_color(),
        };
        let pill_col = match theme.scheme {
            ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.16).to_color(),
            ResolvedScheme::Light => Rgba::from_rgb_alpha(20, 24, 42, 0.12).to_color(),
        };
        let active_pill = theme.rgba(ThemeRole::Accent).with_alpha(0.75).to_color();

        let has_top = !matches!(self.layout, ToolbarLayout::Single);
        let collapsed = matches!(self.layout, ToolbarLayout::Collapsed);
        let sb_width = if collapsed { 24.0 } else { 76.0 };

        let mini_top_bar = has_top.then(|| {
            rect()
                .width(Size::fill())
                .height(Size::px(18.0))
                .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(6.0)
                .child(
                    rect()
                        .width(Size::px(12.0))
                        .height(Size::px(6.0))
                        .corner_radius(CornerRadius::new_all(3.0))
                        .background(pill_col),
                )
                .child(
                    rect()
                        .width(Size::px(80.0))
                        .height(Size::px(9.0))
                        .corner_radius(CornerRadius::new_all(4.0))
                        .background(pill_col),
                )
        });

        let mini_sidebar = rect()
            .width(Size::px(sb_width))
            .height(Size::fill())
            .padding(Gaps::new(6.0, 5.0, 6.0, 5.0))
            .spacing(5.0)
            .maybe_child((!has_top).then(|| {
                rect()
                    .width(Size::fill())
                    .height(Size::px(11.0))
                    .corner_radius(CornerRadius::new_all(4.0))
                    .background(pill_col)
            }))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(10.0))
                    .corner_radius(CornerRadius::new_all(4.0))
                    .background(active_pill),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(9.0))
                    .corner_radius(CornerRadius::new_all(4.0))
                    .background(pill_col),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(9.0))
                    .corner_radius(CornerRadius::new_all(4.0))
                    .background(pill_col),
            );

        let mini_browser = rect()
            .position(Position::new_absolute().left(32.0).top(24.0))
            .width(Size::px(220.0))
            .height(Size::px(128.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .overflow(Overflow::Clip)
            .background(chrome_bg)
            .shadow(Shadow::new().y(4.0).blur(14.0).color(Color::from_argb(95, 0, 0, 0)))
            .maybe_child(mini_top_bar)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .padding(Gaps::new(if has_top { 0.0 } else { 4.0 }, 5.0, 5.0, 4.0))
                    .spacing(4.0)
                    .child(mini_sidebar)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .height(Size::fill())
                            .corner_radius(CornerRadius::new_all(5.0))
                            .background(page_bg),
                    ),
            );

        // Matches `#zenLayoutList .zenThemeMarketplaceItem` (`border: 4px solid transparent`, active `4px solid accent`).
        let tile_border_col = if self.selected {
            theme.color(ThemeRole::Accent)
        } else if feedback.is_hovered() {
            theme.rgba(ThemeRole::Accent).with_alpha(0.35).to_color()
        } else {
            Color::TRANSPARENT
        };
        let tile_border = focus_ring_border(
            focus() == Focus::Keyboard && !self.selected,
            &theme,
            Border::new()
                .width(4.0)
                .alignment(BorderAlignment::Inner)
                .fill(tile_border_col),
        );

        feedback_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(feedback_liquid.lift(Corners::Fixed(10.0)))
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(format!("Browser layout: {}", self.title))
                .width(Size::px(250.0))
                .spacing(3.0)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |_| on_press.call(()))
                .on_key_down(move |e: Event<KeyboardEventData>| {
                    if e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " ") {
                        e.stop_propagation();
                    }
                })
                .child(
                    rect()
                        .width(Size::px(250.0))
                        .height(Size::px(146.0))
                        .corner_radius(CornerRadius::new_all(10.0))
                        .overflow(Overflow::Clip)
                        .background(backdrop)
                        .border(tile_border)
                        .child(mini_browser),
                )
                .child(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(3.0, 2.0, 0.0, 2.0))
                        .cross_align(Alignment::center())
                        .child(
                            label()
                                .text(self.title)
                                .font_size(13.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(if self.selected {
                                    theme.color(ThemeRole::Accent)
                                } else {
                                    theme.color(ThemeRole::Text)
                                }),
                        ),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
