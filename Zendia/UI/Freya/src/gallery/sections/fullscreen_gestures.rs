/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Gallery section covering browser fullscreen (F11), page/DOM fullscreen notices (domain, local document, keyboard
//! lock), pointer lock notice, the fullscreen App Menu state, and touchpad swipe back/forward indicators.

use crate::gallery::registry::GalleryCore;
use crate::ui::chrome::WindowShell;
use crate::ui::chrome::menus::AppMenuInteractive;
use crate::ui::chrome::sidebar::{SidebarViewState, try_use_sidebar_state};
use crate::ui::core_view::use_core;
use crate::ui::kit::{KitChip, Pill};
use crate::ui::page::{PageArea, PaneMode, SwipeNavigationOverlay};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::gestures::{
    SWIPE_NAV_ICON_END_POS, SWIPE_NAV_ICON_START_POS, SwipeDirection, SwipeIndicatorState,
};
use zendia_browser_core::menus::build_app_menu;
use zendia_browser_core::model::{SpaceId, TabId};
use zendia_browser_core::tab_actions::TabAction;
use zendia_keymap::KeyTable;
use zendia_module_api::ui::UiTone;

const DOCS: TabId = TabId(12);

#[derive(Clone)]
pub struct FullscreenGesturesSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for FullscreenGesturesSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for FullscreenGesturesSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl FullscreenGesturesSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

fn configure_fixture(state_id: &str, gallery_core: &GalleryCore, sidebar_state: Option<SidebarViewState>) {
    if let Some(state) = sidebar_state {
        state.reset();
    }
    let stub = gallery_core.stub();
    let mut model = super::gallery_sample_model();
    model.theme = stub.model().theme.clone();
    model.active_tab = Some(DOCS);
    if let Some(window) = model.windows.first_mut() {
        window.active_tab = Some(DOCS);
    }
    if let Some(space) = model.spaces.iter_mut().find(|space| space.id == SpaceId(1)) {
        space.last_active_tab = Some(DOCS);
    }
    if let Some(tab) = model.tabs.iter_mut().find(|tab| tab.id == DOCS) {
        tab.url = "https://docs.zendia.dev/guides/fullscreen".to_string();
        tab.title = "Fullscreen & Gestures Guide".to_string();
        tab.can_navigate_back = true;
        tab.can_navigate_forward = true;
    }

    let mut reveal_sidebar = false;
    match state_id {
        "f11-hidden" => {
            model.fullscreen.browser_fullscreen = true;
            model.window_fullscreen = true;
        }
        "f11-revealed" => {
            model.fullscreen.browser_fullscreen = true;
            model.window_fullscreen = true;
            reveal_sidebar = true;
        }
        "app-menu-fullscreen" => {
            model.fullscreen.browser_fullscreen = true;
            model.window_fullscreen = true;
        }
        "dom-fullscreen-notice" => {
            model.fullscreen.enter_dom_fullscreen(
                DOCS,
                Some(DOCS.0),
                "https://docs.zendia.dev/guides/fullscreen",
                false,
            );
            model.window_fullscreen = true;
        }
        "dom-fullscreen-no-domain" => {
            model
                .fullscreen
                .enter_dom_fullscreen(DOCS, Some(DOCS.0), "file:///home/demo/presentation.html", false);
            model.window_fullscreen = true;
        }
        "dom-fullscreen-keyboard-lock" => {
            model
                .fullscreen
                .enter_dom_fullscreen(DOCS, Some(DOCS.0), "https://play.zendia.dev/arena", true);
            model.window_fullscreen = true;
        }
        "pointer-lock-notice" => {
            model
                .fullscreen
                .enter_pointer_lock(DOCS, "https://game.example.org/canvas");
        }
        _ => {}
    }

    stub.replace_model(model);
    if let Some(state) = sidebar_state {
        let mut pinned = state.compact_pinned;
        pinned.set(reveal_sidebar);
    }
}

fn swipe_indicator_for(state_id: &str) -> Option<SwipeIndicatorState> {
    let span = SWIPE_NAV_ICON_END_POS - SWIPE_NAV_ICON_START_POS;
    match state_id {
        "swipe-back-pulling" => {
            let p = 0.55f32;
            Some(SwipeIndicatorState {
                tab_id: DOCS,
                view_id: DOCS.0,
                direction: SwipeDirection::Back,
                progress: p,
                will_navigate: false,
                translate_px: SWIPE_NAV_ICON_START_POS + span * p,
                radius_px: 12.0 + 8.0 * p,
            })
        }
        "swipe-back-ready" => Some(SwipeIndicatorState {
            tab_id: DOCS,
            view_id: DOCS.0,
            direction: SwipeDirection::Back,
            progress: 1.0,
            will_navigate: true,
            translate_px: SWIPE_NAV_ICON_END_POS,
            radius_px: 20.0,
        }),
        "swipe-forward-ready" => Some(SwipeIndicatorState {
            tab_id: DOCS,
            view_id: DOCS.0,
            direction: SwipeDirection::Forward,
            progress: 1.0,
            will_navigate: true,
            translate_px: SWIPE_NAV_ICON_END_POS,
            radius_px: 20.0,
        }),
        _ => None,
    }
}

impl Component for FullscreenGesturesSection {
    fn render_key(&self) -> DiffKey {
        self.key.clone().or(DiffKey::from(&self.state_id))
    }

    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let sidebar_state = try_use_sidebar_state();
        let key_table = use_hook(KeyTable::standard);

        let mut applied_state = use_state(String::new);
        if *applied_state.peek() != self.state_id {
            applied_state.set(self.state_id.clone());
            configure_fixture(&self.state_id, &self.gallery_core, sidebar_state);
        }

        let (summary, active_url, app_menu_items, zoom_level) = {
            let model = core.model().read();
            let fs = &model.fullscreen;
            let summary = if fs.is_dom_fullscreen() && fs.keyboard_locked {
                "DOM Fullscreen · Keyboard Lock (4 s notice)"
            } else if fs.is_dom_fullscreen() {
                "DOM Fullscreen · Edge-to-Edge (500 ms delay · 3 s timeout)"
            } else if fs.is_pointer_locked() {
                "Pointer Lock · 0 ms delay · 3 s timeout"
            } else if fs.is_browser_fullscreen_only() {
                "Browser Fullscreen (F11) · Edge-Reveal Chrome"
            } else if self.state_id.starts_with("swipe-") {
                "Touchpad Swipe Navigation · Liquid Glass Edge Indicator"
            } else {
                "Fullscreen & Touchpad Gestures"
            };
            (
                summary.to_string(),
                model.active_tab().map(|tab| tab.url.clone()).unwrap_or_default(),
                build_app_menu(&model, Some(&key_table)),
                model.zoom_level,
            )
        };

        let mut location = use_state(|| active_url.clone());
        let location_a11y_id = use_hook(AccessibilityId::new_unique);
        let mut shown_url = use_state(|| active_url.clone());
        if *shown_url.peek() != active_url && !location_a11y_id.is_focused() {
            shown_url.set(active_url.clone());
            location.set(active_url.clone());
        }

        let reset_core = Arc::clone(&self.gallery_core);
        let reset_state_id = self.state_id.clone();
        let toggle_core = core.clone();
        let exit_core = core.clone();

        let info_strip = rect()
            .width(Size::fill())
            .padding(Gaps::new(6.0, 12.0, 6.0, 12.0))
            .direction(Direction::Horizontal)
            .content(Content::wrap())
            .cross_align(Alignment::center())
            .main_align(Alignment::SpaceBetween)
            .spacing(theme.spacing.sm)
            .background(theme.color(ThemeRole::SurfaceRaised))
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::BorderSubtle)),
            )
            .child(Pill::new(summary).tone(UiTone::Accent))
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(theme.spacing.xs)
                    .child(KitChip::new("Toggle F11").on_press(move |_| {
                        toggle_core.invoke_or_log(Command::Tabs(TabAction::WindowToggleFullscreen));
                    }))
                    .child(KitChip::new("Exit Full Screen").on_press(move |_| {
                        exit_core.invoke_or_log(Command::FullscreenExit);
                    }))
                    .child(KitChip::new("Reset State").on_press(move |_| {
                        configure_fixture(&reset_state_id, &reset_core, sidebar_state);
                    })),
            );

        let swipe_indicator = swipe_indicator_for(&self.state_id);

        let stage_body: Element = if self.state_id == "app-menu-fullscreen" {
            let menu_backdrop = LinearGradient::new()
                .angle(135.0)
                .stop((theme.palette.blue.with_alpha(0.35).to_color(), 0.0))
                .stop((theme.palette.purple.with_alpha(0.35).to_color(), 55.0))
                .stop((theme.palette.teal.with_alpha(0.35).to_color(), 100.0));
            rect()
                .width(Size::fill())
                .height(Size::fill())
                .background(menu_backdrop)
                .padding(Gaps::new_all(24.0))
                .main_align(Alignment::center())
                .cross_align(Alignment::center())
                .child(AppMenuInteractive::new(app_menu_items, zoom_level))
                .into_element()
        } else {
            let page_el: Element = if let Some(ind) = swipe_indicator {
                let hero_bg = LinearGradient::new()
                    .angle(145.0)
                    .stop((theme.palette.blue.with_alpha(0.30).to_color(), 0.0))
                    .stop((theme.palette.purple.with_alpha(0.28).to_color(), 50.0))
                    .stop((theme.palette.teal.with_alpha(0.28).to_color(), 100.0));
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .background(theme.color(ThemeRole::Surface))
                    .overflow(Overflow::Clip)
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::fill())
                            .background(hero_bg)
                            .padding(Gaps::new_all(42.0))
                            .spacing(14.0)
                            .main_align(Alignment::center())
                            .cross_align(Alignment::center())
                            .child(
                                label()
                                    .text("Touchpad Navigation Preview")
                                    .font_size(24.0)
                                    .font_weight(FontWeight::BOLD)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .child(
                                label()
                                    .text(if ind.will_navigate {
                                        "Threshold reached (≥ 25% of 200 px) — release to navigate"
                                    } else {
                                        "Pulling horizontally past the page scroll edge — keep swiping"
                                    })
                                    .font_size(14.0)
                                    .color(theme.color(ThemeRole::TextMuted)),
                            ),
                    )
                    .child(SwipeNavigationOverlay::pinned(DOCS, ind))
                    .into_element()
            } else {
                PageArea::new(PaneMode::Placeholder).into_element()
            };

            WindowShell::new(location, location_a11y_id, page_el)
                .interactive_window_controls(false)
                .pin_fullscreen_notice(true)
                .into_element()
        };

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .padding(Gaps::new_all(12.0))
            .spacing(10.0)
            .child(info_strip)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .corner_radius(CornerRadius::new_all(10.0))
                    .overflow(Overflow::Clip)
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(theme.color(ThemeRole::Border)),
                    )
                    .child(stage_body),
            )
    }
}
