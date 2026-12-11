/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The chrome of a popup window (`WindowKind::Popup`): a page a site opened with `window.open` features, as Firefox
//! shows one (`browser.link.open_newwindow.restriction` 2). No sidebar or tabs: a slim bar with the page's address,
//! read only, as Firefox always shows a popup's location, and the window's controls; the page in its card below.

use crate::hub;
use crate::ui::chrome::layout::{
    BackdropEndpoints, ChromePalette, ELEMENT_SEPARATION, PAGE_CARD_RADIUS, private_window_backdrop_endpoints,
    window_backdrop_endpoints_for_appearance,
};
use crate::ui::chrome::toolbar::WindowControls;
use crate::ui::core_view::use_core;
use crate::ui::kit::{Icon, IconSize};
use crate::ui::liquid_glass::{GlassTokens, WindowGlass, use_glass_appearance, window_glass_alpha};
use crate::ui::page::FullscreenNoticeLayer;
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::{Gfx_IntPoint, Gfx_IntSize};
use std::time::Duration;

/// How often a popup tells its page where its window is and how large: the user may move it, and a page reads it
/// back (`screenX`, `outerWidth`) and moves by it (`moveBy`, `resizeBy`).
const WINDOW_RECT_POLL: Duration = Duration::from_millis(250);

/// A window's outer position and size, in logical pixels.
type WindowRect = ((i32, i32), (i32, i32));

/// Height of the popup's bar above the page.
pub const POPUP_BAR_HEIGHT: f32 = 34.0;

/// How much larger the window is than the page's viewport: the bar above, the card's margins at the sides and below.
pub const POPUP_CHROME_SIZE: (f32, f32) = (2.0 * ELEMENT_SEPARATION, POPUP_BAR_HEIGHT + ELEMENT_SEPARATION);

#[derive(Clone, PartialEq)]
pub struct PopupWindowShell {
    page: Element,
}

impl PopupWindowShell {
    pub fn new(page: impl IntoElement) -> Self {
        Self {
            page: page.into_element(),
        }
    }
}

/// The address as the popup's bar shows it: the host, which is what tells where the page is from, then the rest.
pub fn popup_address_parts(url: &str) -> (String, String) {
    let Ok(parsed) = url::Url::parse(url) else {
        return (url.to_string(), String::new());
    };
    match parsed.host_str() {
        Some(host) => {
            let host = match parsed.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            };
            let rest = &url[url.find(&host).map_or(url.len(), |at| at + host.len())..];
            let rest = if rest == "/" { "" } else { rest };
            (host, rest.to_string())
        }
        None => (url.to_string(), String::new()),
    }
}

impl Component for PopupWindowShell {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_scheme(theme.scheme);
        let glass_appearance = use_glass_appearance();

        // The window's outer position and size, in logical (CSS) pixels, for its page.
        use_hook({
            let core = core.clone();
            move || {
                spawn(async move {
                    let mut sent: Option<(u64, WindowRect)> = None;
                    loop {
                        let view_id = {
                            let model = core.model().read();
                            model
                                .active_tab
                                .and_then(|tab| model.tab(tab))
                                .and_then(|tab| tab.view_id)
                        };
                        let rect = std::rc::Rc::new(std::cell::Cell::new(None));
                        let out = std::rc::Rc::clone(&rect);
                        Platform::get().with_window(Platform::window_id(), move |window| {
                            let scale = window.scale_factor();
                            let position = window
                                .outer_position()
                                .map(|p| p.to_logical::<f64>(scale))
                                .unwrap_or_default();
                            let size = window.outer_size().to_logical::<f64>(scale);
                            out.set(Some((
                                (position.x.round() as i32, position.y.round() as i32),
                                (size.width.round() as i32, size.height.round() as i32),
                            )));
                        });
                        timer(Duration::from_millis(10)).await;
                        if let (Some(view_id), Some((position, size))) = (view_id, rect.get())
                            && sent != Some((view_id, (position, size)))
                        {
                            sent = Some((view_id, (position, size)));
                            let hub = hub::connection();
                            hub.post_or_log(server::ViewSetWindowPosition {
                                view_id,
                                position: Gfx_IntPoint {
                                    x: position.0,
                                    y: position.1,
                                },
                            });
                            hub.post_or_log(server::ViewSetWindowSize {
                                view_id,
                                size: Gfx_IntSize {
                                    width: size.0,
                                    height: size.1,
                                },
                            });
                        }
                        timer(WINDOW_RECT_POLL).await;
                    }
                });
            }
        });

        let (url, is_private, dom_fullscreen, space) = {
            let model = core.model().read();
            let url = model
                .active_tab
                .and_then(|tab| model.tab(tab))
                .map(|tab| tab.url.clone())
                .unwrap_or_default();
            (
                url,
                model.is_private_window(),
                model.fullscreen.is_dom_fullscreen(),
                model.active_space().cloned(),
            )
        };

        let window_glass = crate::ui::chrome::window_glass_enabled();
        let glass_tokens = match theme.scheme {
            ResolvedScheme::Dark => GlassTokens::DARK,
            ResolvedScheme::Light => GlassTokens::LIGHT,
        };
        let glass_alpha = window_glass_alpha(&glass_tokens, &glass_appearance);
        let endpoints = if is_private {
            private_window_backdrop_endpoints(theme.scheme)
        } else {
            window_backdrop_endpoints_for_appearance(space.as_ref(), None, theme.scheme)
        };
        let endpoints = if window_glass {
            BackdropEndpoints {
                start: endpoints.start.with_alpha(glass_alpha),
                end: endpoints.end.with_alpha(glass_alpha),
                ..endpoints
            }
        } else {
            endpoints
        };

        let secure = url.starts_with("https:") || url.starts_with("about:") || url.starts_with("file:");
        let (host, rest) = popup_address_parts(&url);
        let address = rect()
            .width(Size::flex(1.0))
            .height(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .window_drag()
            .child(
                Icon::new(if secure { "lock" } else { "lock-warning" })
                    .size(IconSize::Small)
                    .role(if secure {
                        ThemeRole::TextMuted
                    } else {
                        ThemeRole::Warning
                    }),
            )
            .child(
                paragraph()
                    .width(Size::flex(1.0))
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .font_size(theme.font_sizes.sm)
                    .span(Span::new(host).color(palette.text).font_weight(FontWeight::MEDIUM))
                    .span(Span::new(rest).color(theme.color(ThemeRole::TextMuted))),
            );

        let bar = rect()
            .width(Size::fill())
            .height(Size::px(POPUP_BAR_HEIGHT))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .padding(Gaps::new(0.0, ELEMENT_SEPARATION, 0.0, ELEMENT_SEPARATION + 4.0))
            .spacing(ELEMENT_SEPARATION)
            .child(address)
            .child(WindowControls {
                interactive: true,
                compact: true,
            });

        let card_shadow = Shadow::new()
            .x(0.0)
            .y(3.0)
            .blur(8.0)
            .color(Color::from_argb(61, 0, 0, 0));
        let (radius, margins) = if dom_fullscreen {
            (0.0, Gaps::new_all(0.0))
        } else {
            (
                PAGE_CARD_RADIUS,
                Gaps::new(0.0, ELEMENT_SEPARATION, ELEMENT_SEPARATION, ELEMENT_SEPARATION),
            )
        };
        let card = rect()
            .width(Size::fill())
            .height(Size::flex(1.0))
            .padding(margins)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .corner_radius(CornerRadius::new_all(radius))
                    .overflow(Overflow::Clip)
                    .shadow(if dom_fullscreen {
                        Shadow::new().color(Color::TRANSPARENT)
                    } else {
                        card_shadow
                    })
                    .border(
                        Border::new()
                            .width(if dom_fullscreen { 0.0 } else { 1.0 })
                            .alignment(BorderAlignment::Inner)
                            .fill(palette.page_card_border),
                    )
                    .child(self.page.clone()),
            );

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .content(Content::Flex)
            .background(endpoints.to_gradient())
            .color(palette.text)
            .maybe_child((!dom_fullscreen).then_some(bar))
            .child(card)
            .child(FullscreenNoticeLayer::new())
            .child(crate::ui::dnd::DragOverlayLayer)
            // Shallow, so it paints under the chrome; last, so mounting it never shifts its siblings.
            .maybe_child(window_glass.then(|| WindowGlass::new(glass_tokens)))
    }
}

#[cfg(test)]
mod tests {
    use super::popup_address_parts;

    #[test]
    fn the_bar_leads_with_the_host() {
        assert_eq!(
            popup_address_parts("https://accounts.example.com/o/oauth2?x=1"),
            ("accounts.example.com".to_string(), "/o/oauth2?x=1".to_string())
        );
        assert_eq!(
            popup_address_parts("http://127.0.0.1:8080/"),
            ("127.0.0.1:8080".to_string(), String::new())
        );
        assert_eq!(
            popup_address_parts("about:blank"),
            ("about:blank".to_string(), String::new())
        );
    }
}
