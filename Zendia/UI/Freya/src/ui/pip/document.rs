/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! A document Picture-in-Picture window (`documentPictureInPicture.requestWindow()`, used by Meet and some players for
//! their own controls): the page itself, used as a page. The pointer, the wheel and the keys go to it, and a glass pill
//! at the top shows on hover with Back to Tab and Close, as Chrome's window has them.

use crate::hub;
use crate::input::{self, MouseState};
use crate::ui::core_view::use_core;
use crate::ui::kit::{Icon, IconSize, Pressable};
use crate::ui::liquid_glass::motion::tokens as glass_motion;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::elements::image::ImageHandle;
use freya::prelude::*;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::{Web_DevicePixelPoint, Web_MouseEvent};
use std::cell::RefCell;
use std::rc::Rc;
use zendia_browser_core::commands::Command;

fn device_point(location: CursorPoint, device_pixel_ratio: f64) -> Web_DevicePixelPoint {
    Web_DevicePixelPoint {
        x: (location.x * device_pixel_ratio).round() as i32,
        y: (location.y * device_pixel_ratio).round() as i32,
    }
}

fn post_mouse(view_id: u64, event: Web_MouseEvent) {
    hub::connection().post_or_log(server::ViewEnqueueMouseEvent {
        view_id,
        input_id: 0,
        event,
    });
}

/// The page of a document Picture-in-Picture window, with its hover pill.
#[derive(Clone, PartialEq)]
pub struct DocumentPipSurface {
    pub pip_view_id: u64,
    pub frame: State<(Option<ImageHandle>, u64)>,
}

impl Component for DocumentPipSurface {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let reduce_motion = crate::ui::liquid_glass::use_glass_appearance().reduce_motion;
        let mouse = use_hook(|| Rc::new(RefCell::new(MouseState::default())));
        let mut prev_focused = use_state(|| true);
        let app_focused = *Platform::get().current_window().is_app_focused.read();
        if *prev_focused.peek() && !app_focused {
            let mut state = mouse.borrow_mut();
            state.modifiers = hub_protocol::Web_UIEvents_KeyModifier::Mod_None;
            let pressed = state.pressed_buttons();
            let zero = Web_DevicePixelPoint { x: 0, y: 0 };
            for button in pressed {
                let event = state.up(zero.clone(), zero.clone(), button);
                post_mouse(self.pip_view_id, event);
            }
        }
        if *prev_focused.peek() != app_focused {
            hub::connection().post_or_log(server::ViewSetHasSystemFocus {
                view_id: self.pip_view_id,
                has_system_focus: app_focused,
            });
        }
        prev_focused.set_if_modified(app_focused);
        fn sync_mouse_modifiers(state: &mut MouseState) {
            let mods = crate::ui::page::surface_store::current_os_window_modifiers(Platform::window_id())
                .unwrap_or_default();
            state.modifiers = input::key_modifiers(mods);
        }
        let mut hovered = use_state(|| false);
        let mut reveal = use_spring_spec(0.0, glass_motion::MORPH_OPEN);
        let mut reveal_target = use_state(|| false);
        let show = *hovered.read();
        if *reveal_target.peek() != show {
            reveal_target.set(show);
            let spec = if show {
                glass_motion::MORPH_OPEN
            } else {
                glass_motion::MORPH_CLOSE
            };
            reveal.spec(spec.motion(reduce_motion));
            reveal.set(if show { 1.0 } else { 0.0 }, false, None);
        }
        let reveal_value = reveal.value().clamp(0.0, 1.0);
        let view_id = self.pip_view_id;

        let on_mouse_down = {
            let mouse = Rc::clone(&mouse);
            move |e: Event<MouseEventData>| {
                let Some(button) = e.button else { return };
                let dpr = *Platform::get().current_window().scale_factor.peek();
                // NB: The page takes the keys of a window the user pressed in.
                hub::connection().post_or_log(server::ViewSetHasSystemFocus {
                    view_id,
                    has_system_focus: true,
                });
                let mut state = mouse.borrow_mut();
                sync_mouse_modifiers(&mut state);
                let event = state.down(
                    device_point(e.element_location, dpr),
                    device_point(e.global_location, dpr),
                    input::mouse_button(button),
                );
                post_mouse(view_id, event);
            }
        };
        let on_mouse_up = {
            let mouse = Rc::clone(&mouse);
            move |e: Event<MouseEventData>| {
                let Some(button) = e.button else { return };
                let dpr = *Platform::get().current_window().scale_factor.peek();
                let mut state = mouse.borrow_mut();
                sync_mouse_modifiers(&mut state);
                let event = state.up(
                    device_point(e.element_location, dpr),
                    device_point(e.global_location, dpr),
                    input::mouse_button(button),
                );
                post_mouse(view_id, event);
            }
        };
        let on_mouse_move = {
            let mouse = Rc::clone(&mouse);
            move |e: Event<MouseEventData>| {
                if !*hovered.peek() {
                    hovered.set(true);
                }
                let dpr = *Platform::get().current_window().scale_factor.peek();
                let mut state = mouse.borrow_mut();
                sync_mouse_modifiers(&mut state);
                let event = state.moved(
                    device_point(e.element_location, dpr),
                    device_point(e.global_location, dpr),
                );
                post_mouse(view_id, event);
            }
        };
        let on_pointer_leave = {
            let mouse = Rc::clone(&mouse);
            move |_: Event<PointerEventData>| {
                hovered.set(false);
                let mut state = mouse.borrow_mut();
                sync_mouse_modifiers(&mut state);
                let event = state.left();
                post_mouse(view_id, event);
            }
        };
        let on_wheel = {
            let mouse = Rc::clone(&mouse);
            move |e: Event<WheelEventData>| {
                let dpr = *Platform::get().current_window().scale_factor.peek();
                let mut state = mouse.borrow_mut();
                sync_mouse_modifiers(&mut state);
                let event = state.wheel(
                    device_point(e.element_location, dpr),
                    device_point(e.global_location, dpr),
                    e.delta_x,
                    e.delta_y,
                    e.source,
                    input::scroll_gesture_phase(e.source, e.phase),
                    dpr,
                );
                post_mouse(view_id, event);
            }
        };
        let key = move |is_down: bool| {
            move |e: Event<KeyboardEventData>| {
                hub::connection().post_or_log(server::ViewEnqueueKeyEvent {
                    view_id,
                    input_id: 0,
                    event: input::key_event(is_down, &e.key, e.code, e.modifiers),
                });
            }
        };

        let (frame, _seq) = self.frame.read().clone();
        let page = rect()
            .width(Size::fill())
            .height(Size::fill())
            .background(Color::WHITE)
            .maybe_child(frame.map(|img| image(img).width(Size::fill()).height(Size::fill())));

        let back_core = core.clone();
        let close_core = core.clone();
        let pill_button = |icon: &'static str, text: &'static str, on_press: Box<dyn Fn()>| {
            let on_press = Rc::new(on_press);
            Pressable::new(999.0).child(
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::Center)
                    .spacing(6.0)
                    .padding(Gaps::new(5.0, 10.0, 5.0, 10.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .cursor(CursorIcon::Pointer)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(text)
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        on_press();
                    })
                    .child(
                        Icon::new(icon)
                            .size(IconSize::Small)
                            .role(ThemeRole::Text)
                            .on_glass(true),
                    )
                    .child(
                        label()
                            .text(text)
                            .font_size(12.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::Text)),
                    ),
            )
        };
        let pill = (reveal_value > 0.01).then(|| {
            rect()
                .position(Position::new_absolute().left(0.0).top(8.0))
                .width(Size::percent(100.0))
                .cross_align(Alignment::Center)
                // NB: Glass is never faded through its parent's opacity (LiquidGlassEverywhere.md): it materializes
                //     with its presence.
                .layer(Layer::Relative(4))
                // NB: The pill's own presses never reach the page under it.
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .on_mouse_up(|e: Event<MouseEventData>| e.stop_propagation())
                .child(
                    crate::ui::kit::surface_glass(999.0).presence(reveal_value).child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::Center)
                            .spacing(2.0)
                            .padding(Gaps::new_all(3.0))
                            .child(pill_button(
                                "back",
                                "Back to Tab",
                                Box::new(move || {
                                    back_core.invoke_or_log(Command::PipBackToTab);
                                }),
                            ))
                            .child(pill_button(
                                "close",
                                "Close",
                                Box::new(move || {
                                    close_core.invoke_or_log(Command::PipClose { keep_playing: false });
                                }),
                            )),
                    ),
                )
        });

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .a11y_role(AccessibilityRole::Window)
            .a11y_alt("Picture-in-Picture")
            .on_mouse_down(on_mouse_down)
            .on_mouse_up(on_mouse_up)
            .on_mouse_move(on_mouse_move)
            .on_pointer_leave(on_pointer_leave)
            .on_wheel(on_wheel)
            .on_global_key_down(key(true))
            .on_global_key_up(key(false))
            .child(page)
            .maybe_child(pill)
    }
}
