/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The identity popup the site panel's security pill opens: the old fork's (Firefox's) `#identity-popup`, with its
//! main view ("Site information for <host>", the connection row, the clear-data footer) and its security subview
//! ("Connection security for <host>", who verified the certificate, "More information")
//! (`02-security-click-dark.png`, `03-identity-subview-dark.png`; `browser-siteIdentity.js`).

use crate::ui::chrome::address_bar::site_panel::compute_site_panel_origin;
use crate::ui::chrome::address_bar::state::{IdentityView, use_address_bar_state};
use crate::ui::core_view::use_core;
use crate::ui::kit::surface_glass;
use crate::ui::kit::{Icon, IconSize, PopupContent, PopupPresence, use_surface_theme};
use crate::ui::theme::ThemeRole;
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::commands::Command;
use zendia_browser_core::site_info::{PageInfoSection, SiteDataUsage, SiteSecurityState};
use zendia_site_security::TlsDetails;

const POPUP_WIDTH: f32 = 412.0;

/// Firefox's connection modes the port can tell apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Connection {
    Secure,
    NotSecure,
    File,
    Extension,
    Internal,
    Associated,
}

impl Connection {
    fn of(url: &str, security: SiteSecurityState) -> Self {
        let scheme = url
            .split_once(':')
            .map(|(scheme, _)| scheme.to_ascii_lowercase())
            .unwrap_or_default();
        match scheme.as_str() {
            "https" | "wss" => Self::Secure,
            "http" | "ws" => Self::NotSecure,
            "file" => Self::File,
            "moz-extension" | "chrome-extension" => Self::Extension,
            "data" | "blob" | "javascript" => Self::Associated,
            "about" | "zendia" | "chrome" | "resource" if security == SiteSecurityState::Internal => Self::Internal,
            "about" => Self::Associated,
            _ if security == SiteSecurityState::Secure => Self::Secure,
            _ => Self::NotSecure,
        }
    }

    /// The main view's row text (`identity-connection-*`).
    fn main_label(self) -> &'static str {
        match self {
            Self::Secure => "Connection secure",
            Self::NotSecure => "Connection not secure",
            Self::File => "This page is stored on your computer.",
            Self::Extension => "This page is loaded from an extension.",
            Self::Internal => "This is a secure Zendia page.",
            Self::Associated => "This page is loaded from another page.",
        }
    }

    /// Whether the row opens the security subview (`disableSecurityButton`).
    fn has_subview(self) -> bool {
        matches!(self, Self::Secure | Self::NotSecure)
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Secure => "lock",
            Self::NotSecure => "not-secure",
            Self::File | Self::Associated => "document",
            Self::Extension => "extension",
            Self::Internal => "sparkles",
        }
    }
}

/// `getHostForDisplay`: the host without its port; the whole URL for pages without one.
fn host_for_display(url: &str) -> String {
    let host = crate::ui::page_info::facts::display_host(url);
    if host.is_empty() { url.to_string() } else { host }
}

#[derive(Clone, Copy, PartialEq)]
struct Colors {
    bg: Color,
    border: Color,
    text: Color,
    muted: Color,
    hover: Color,
    separator: Color,
}

fn colors(dark: bool) -> Colors {
    if dark {
        Colors {
            bg: Color::from_rgb(31, 31, 31),
            border: Color::from_rgb(85, 85, 85),
            text: Color::from_rgb(251, 251, 254),
            muted: Color::from_rgb(202, 202, 202),
            hover: Color::from_af32rgb(0.1, 251, 251, 254),
            separator: Color::from_rgb(60, 60, 60),
        }
    } else {
        Colors {
            bg: Color::from_rgb(255, 255, 255),
            border: Color::from_rgb(207, 207, 216),
            text: Color::from_rgb(21, 20, 26),
            muted: Color::from_rgb(91, 91, 102),
            hover: Color::from_af32rgb(0.08, 21, 20, 26),
            separator: Color::from_rgb(224, 224, 230),
        }
    }
}

/// The popup over the window, anchored where the site panel is.
#[derive(Clone, PartialEq)]
pub struct IdentityPopupOverlay;

impl Component for IdentityPopupOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let state = use_address_bar_state();
        let view = *state.identity_popup.read();
        let is_open = view.is_some();
        let mut open_seq = use_state(|| 0u64);
        let mut was_open = use_state(|| is_open);
        let mut ever_opened = use_state(|| is_open);
        let usage = use_state(|| None::<SiteDataUsage>);
        let tls = use_state(|| None::<Arc<Result<TlsDetails, String>>>);
        let cached_meta = use_hook(|| {
            std::rc::Rc::new(std::cell::RefCell::new((
                String::new(),
                zendia_browser_core::site_info::SiteInfo::for_url("").security,
            )))
        });

        if !is_open && !*ever_opened.peek() {
            return rect().into_element();
        }

        let anchor = *state.site_panel_anchor.read();
        let (url, security) = if is_open {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(SliceMask::TABS | SliceMask::PAGE);
            let url = model.active_tab().map(|tab| tab.url.clone()).unwrap_or_default();
            let sec = model.active_site_info().security;
            *cached_meta.borrow_mut() = (url.clone(), sec);
            (url, sec)
        } else {
            cached_meta.borrow().clone()
        };

        // On each opening, ask what the site stores and who verified its certificate, off the UI thread.
        if *was_open.peek() != is_open {
            was_open.set(is_open);
            if is_open {
                if !*ever_opened.peek() {
                    ever_opened.set(true);
                }
                let next = open_seq.peek().wrapping_add(1);
                open_seq.set(next);
                let mut usage_state = usage;
                usage_state.set(None);
                let backend = core.backend();
                let usage_url = url.clone();
                let (tx, rx) = async_channel::unbounded();
                std::thread::spawn(move || {
                    let _ = tx.try_send(backend.site_data_usage(&usage_url));
                });
                spawn(async move {
                    if let Ok(answer) = rx.recv().await {
                        usage_state.set(answer);
                    }
                });
                if let Some((host, port)) = zendia_site_security::https_host_port(&url) {
                    let mut tls_state = tls;
                    tls_state.set(zendia_site_security::cached(&host, port));
                    if tls_state.peek().is_none() {
                        let (tx, rx) = async_channel::unbounded();
                        std::thread::spawn(move || {
                            let _ = tx.try_send(zendia_site_security::details(&host, port));
                        });
                        spawn(async move {
                            if let Ok(answer) = rx.recv().await {
                                tls_state.set(Some(answer));
                            }
                        });
                    }
                }
            }
        }

        let root_size = *Platform::get().current_window().root_size.read();
        let window_size = (root_size.width.max(320.0), root_size.height.max(240.0));
        let origin = compute_site_panel_origin(anchor, (POPUP_WIDTH, 200.0), window_size);
        let seq = *open_seq.read();
        let connection = Connection::of(&url, security);
        let host = host_for_display(&url);
        let has_data =
            usage.read().as_ref().is_some_and(SiteDataUsage::has_data) && !matches!(connection, Connection::Extension);
        let verifier = tls
            .read()
            .as_ref()
            .and_then(|answer| answer.as_ref().as_ref().ok().and_then(TlsDetails::verifier));

        PopupPresence::anchored(is_open, origin)
            .animate_on_mount(true)
            .open_seq(seq)
            .on_escape(move |_| state.close_identity_popup())
            .button(Some(anchor))
            .on_backdrop_mouse_down(move |_| state.close_identity_popup())
            .child(PopupContent::new(seq).child(IdentityPopupCard {
                view: view.unwrap_or(IdentityView::Main),
                connection,
                host,
                has_data,
                verifier,
            }))
            .into_element()
    }
}

#[derive(Clone, PartialEq)]
struct IdentityPopupCard {
    view: IdentityView,
    connection: Connection,
    host: String,
    has_data: bool,
    verifier: Option<String>,
}

fn separator(c: Colors) -> Element {
    rect()
        .width(Size::fill())
        .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
        .child(rect().width(Size::fill()).height(Size::px(1.0)).background(c.separator))
        .into_element()
}

/// A `subviewbutton`: full width, hover fill, optional leading icon and trailing arrow.
fn subview_button(
    text: &str,
    icon: Option<&'static str>,
    arrow: bool,
    enabled: bool,
    c: Colors,
    hovered: State<bool>,
    on_press: impl FnMut() + 'static,
) -> Element {
    let mut hovered = hovered;
    let mut on_press = on_press;
    let mut row = rect()
        .width(Size::fill())
        .height(Size::px(40.0))
        .padding(Gaps::new(0.0, 12.0, 0.0, 16.0))
        .corner_radius(CornerRadius::new_all(4.0))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::Center)
        .spacing(10.0)
        .a11y_role(AccessibilityRole::Button)
        .a11y_alt(text.to_string())
        .background(if enabled && *hovered.read() {
            c.hover
        } else {
            Color::TRANSPARENT
        })
        .cursor(if enabled {
            CursorIcon::Pointer
        } else {
            CursorIcon::Default
        })
        .on_pointer_over(move |_| hovered.set_if_modified(true))
        .on_pointer_out(move |_| hovered.set_if_modified(false))
        .on_press(move |e: Event<PressEventData>| {
            e.stop_propagation();
            if enabled {
                on_press();
            }
        });
    if let Some(icon) = icon {
        row = row.child(Icon::new(icon).size(IconSize::Regular).role(ThemeRole::Text));
    }
    row = row.child(
        label()
            .width(Size::flex(1.0))
            .text(text.to_string())
            .font_size(13.0)
            .color(c.text)
            .max_lines(1)
            .text_overflow(TextOverflow::Ellipsis),
    );
    if arrow {
        row = row.child(Icon::new("chevron-right").size(IconSize::Regular).role(ThemeRole::Text));
    }
    rect()
        .width(Size::fill())
        .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
        .child(row)
        .into_element()
}

impl Component for IdentityPopupCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let core = use_core();
        let state = use_address_bar_state();
        let c = colors(theme.scheme.is_dark());
        let row_hovered = use_state(|| false);
        let footer_hovered = use_state(|| false);
        let back_hovered = use_state(|| false);
        let more_hovered = use_state(|| false);
        let connection = self.connection;

        let body: Element =
            match self.view {
                IdentityView::Main => {
                    let mut main = rect()
                        .width(Size::fill())
                        .child(
                            rect()
                                .width(Size::fill())
                                .padding(Gaps::new(13.0, 16.0, 9.0, 16.0))
                                .child(
                                    label()
                                        .text(format!("Site information for {}", self.host))
                                        .font_size(13.0)
                                        .font_weight(FontWeight::BOLD)
                                        .color(c.text)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                ),
                        )
                        .child(subview_button(
                            connection.main_label(),
                            Some(connection.icon()),
                            connection.has_subview(),
                            connection.has_subview(),
                            c,
                            row_hovered,
                            move || state.show_identity_view(IdentityView::Security),
                        ));
                    if self.has_data {
                        let clear_core = core.clone();
                        main = main.child(separator(c)).child(subview_button(
                            "Clear cookies and site data…",
                            None,
                            false,
                            true,
                            c,
                            footer_hovered,
                            move || {
                                // Hide the popup before the removal prompt, as the fork does.
                                state.close_identity_popup();
                                clear_core.invoke_or_log(Command::SiteClearData { origin: None });
                            },
                        ));
                    }
                    main.into_element()
                }
                IdentityView::Security => {
                    let secure = connection == Connection::Secure;
                    let mut back_hovered_state = back_hovered;
                    let header = rect()
                        .width(Size::fill())
                        .padding(Gaps::new(8.0, 16.0, 6.0, 8.0))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::Center)
                        .spacing(6.0)
                        .child(
                            rect()
                                .width(Size::px(28.0))
                                .height(Size::px(28.0))
                                .corner_radius(CornerRadius::new_all(4.0))
                                .center()
                                .background(if *back_hovered.read() {
                                    c.hover
                                } else {
                                    Color::TRANSPARENT
                                })
                                .cursor(CursorIcon::Pointer)
                                .a11y_role(AccessibilityRole::Button)
                                .a11y_alt("Back")
                                .on_pointer_over(move |_| back_hovered_state.set_if_modified(true))
                                .on_pointer_out(move |_| back_hovered_state.set_if_modified(false))
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    state.show_identity_view(IdentityView::Main);
                                })
                                .child(Icon::new("chevron-left").size(IconSize::Regular).role(ThemeRole::Text)),
                        )
                        .child(
                            label()
                                .text(format!("Connection security for {}", self.host))
                                .font_size(13.0)
                                .font_weight(FontWeight::BOLD)
                                .color(c.text)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        );
                    let status = rect()
                        .width(Size::fill())
                        .padding(Gaps::new(19.0, 16.0, 18.0, 16.0))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::Center)
                        .spacing(8.0)
                        .child(
                            Icon::new(connection.icon())
                                .size(IconSize::Regular)
                                .role(ThemeRole::Text),
                        )
                        .child(
                            label()
                                .text(if secure {
                                    "You are securely connected to this site."
                                } else {
                                    "You are not securely connected to this site."
                                })
                                .font_size(13.0)
                                .color(c.text),
                        );
                    let mut info = rect()
                        .width(Size::fill())
                        .padding(Gaps::new(4.0, 16.0, 3.0, 16.0))
                        .spacing(9.0);
                    if secure {
                        // The fork shows the label, then the verifier line from its tooltip ("Verified by: <org>").
                        info = info
                            .child(label().text("Verified by").font_size(13.0).color(c.muted))
                            .child(
                                label()
                                    .text(format!("Verified by: {}", self.verifier.clone().unwrap_or_default()))
                                    .font_size(13.0)
                                    .font_weight(FontWeight::BOLD)
                                    .color(c.text),
                            );
                    } else {
                        info = info.child(paragraph().width(Size::fill()).font_size(13.0).color(c.text).span(
                            Span::new(
                                "Your connection to this site is not private. Information you submit could be \
                                 viewed by others (like passwords, messages, credit cards, etc.).",
                            ),
                        ));
                    }
                    let more_core = core.clone();
                    rect()
                        .width(Size::fill())
                        .child(header)
                        .child(status)
                        .child(info)
                        .child(subview_button(
                            "More information",
                            None,
                            false,
                            true,
                            c,
                            more_hovered,
                            move || {
                                state.close_identity_popup();
                                more_core.invoke_or_log(Command::PageInfoOpen {
                                    tab_id: None,
                                    section: PageInfoSection::Security,
                                });
                            },
                        ))
                        .into_element()
                }
            };

        surface_glass(14.0)
            .child(
                rect()
                    .width(Size::px(POPUP_WIDTH))
                    .a11y_role(AccessibilityRole::AlertDialog)
                    .a11y_alt(format!("Site information for {}", self.host))
                    .padding(Gaps::new(0.0, 0.0, 4.0, 0.0))
                    .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                    .child(body),
            )
            .into_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_connection_modes_apart() {
        assert_eq!(
            Connection::of("https://a.com/", SiteSecurityState::Secure),
            Connection::Secure
        );
        assert_eq!(
            Connection::of("http://a.com/", SiteSecurityState::NotSecure),
            Connection::NotSecure
        );
        assert_eq!(
            Connection::of("file:///etc/hostname", SiteSecurityState::File),
            Connection::File
        );
        assert_eq!(
            Connection::of("moz-extension://x/p.html", SiteSecurityState::Extension),
            Connection::Extension
        );
        assert!(!Connection::File.has_subview());
        assert_eq!(host_for_display("http://127.0.0.1:8747/a"), "127.0.0.1");
    }
}
