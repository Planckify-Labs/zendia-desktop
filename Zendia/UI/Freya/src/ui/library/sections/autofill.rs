/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The Passwords section's Addresses and Payment methods tabs: the saved records form autofill fills from (the old
//! Zendia's "Saved addresses" and "Saved payment methods" dialogs), with adding, editing and removing.

use super::passwords::{SmallButton, field, secondary};
use crate::ui::core_view::use_core;
use crate::ui::kit::text_field::TextField;
use crate::ui::kit::{DEFAULT_OVERSCAN_PX, Icon, IconSize, compute_fixed_window, use_interactive_feedback};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::rc::Rc;
use zendia_browser_core::autofill::Address;
use zendia_browser_core::commands::Command;

const LIST_WIDTH: f32 = 270.0;
const RECORD_ROW_HEIGHT: f32 = 50.0;
const RECORD_ROW_GAP: f32 = 2.0;

/// One saved record in a list.
#[derive(Clone, PartialEq)]
struct RecordRow {
    icon: &'static str,
    title: String,
    subtitle: String,
    selected: bool,
    on_select: EventHandler<()>,
}

impl Component for RecordRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let on_select = self.on_select.clone();
        rect()
            .width(Size::fill())
            .height(Size::px(50.0))
            .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
            .corner_radius(CornerRadius::new_all(10.0))
            .background(if self.selected {
                theme.rgba(ThemeRole::Text).with_alpha(0.12).to_color()
            } else {
                fb.background(
                    Color::TRANSPARENT,
                    theme.rgba(ThemeRole::Text).with_alpha(0.06).to_color(),
                    theme.rgba(ThemeRole::Text).with_alpha(0.12).to_color(),
                )
            })
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(10.0)
            .cursor(CursorIcon::Pointer)
            .a11y_role(AccessibilityRole::ListItem)
            .a11y_alt(self.title.clone())
            .on_pointer_over(fb.on_pointer_over())
            .on_pointer_out(fb.on_pointer_out())
            .on_press(move |_| on_select.call(()))
            .child(Icon::new(self.icon).size(IconSize::Regular).color(secondary(&theme)))
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(2.0)
                    .child(
                        label()
                            .width(Size::fill())
                            .text(self.title.clone())
                            .font_size(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        label()
                            .width(Size::fill())
                            .text(self.subtitle.clone())
                            .font_size(12.0)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(secondary(&theme)),
                    ),
            )
    }
}

fn titled_field(theme: &crate::ui::theme::ResolvedTheme, title: &str, input: TextField) -> Element {
    rect()
        .width(Size::fill())
        .spacing(4.0)
        .child(
            label()
                .text(title.to_string())
                .font_size(11.5)
                .font_weight(FontWeight::MEDIUM)
                .color(secondary(theme)),
        )
        .child(input.width(Size::fill()))
        .into_element()
}

fn empty_note(theme: &crate::ui::theme::ResolvedTheme, text: &str) -> Element {
    label()
        .width(Size::fill())
        .text(text.to_string())
        .font_size(12.5)
        .text_align(TextAlign::Center)
        .color(secondary(theme))
        .into_element()
}

#[derive(Clone, PartialEq)]
struct RecordEntryData {
    guid: String,
    icon: &'static str,
    title: String,
    subtitle: String,
}

#[derive(Clone, PartialEq)]
struct AutofillVirtualList {
    items: Rc<Vec<RecordEntryData>>,
    selected_guid: Option<String>,
    selected_state: State<Option<String>>,
    scroll: ScrollController,
    viewport_height: f32,
}

impl Component for AutofillVirtualList {
    fn render(&self) -> impl IntoElement {
        let (_, scroll_y): (i32, i32) = self.scroll.into();
        let win = compute_fixed_window(
            self.items.len(),
            RECORD_ROW_HEIGHT,
            RECORD_ROW_GAP,
            scroll_y,
            self.viewport_height,
            DEFAULT_OVERSCAN_PX,
        );
        let mut slice = rect().width(Size::fill()).spacing(RECORD_ROW_GAP);
        for idx in win.range {
            let item = &self.items[idx];
            let guid = item.guid.clone();
            let mut selected_state = self.selected_state;
            slice = slice.child(
                rect().key(&item.guid).width(Size::fill()).child(RecordRow {
                    icon: item.icon,
                    title: item.title.clone(),
                    subtitle: item.subtitle.clone(),
                    selected: self.selected_guid.as_deref() == Some(guid.as_str()),
                    on_select: EventHandler::new(move |_| selected_state.set(Some(guid.clone()))),
                }),
            );
        }
        rect()
            .width(Size::fill())
            .maybe_child((win.top_spacer > 0.0).then(|| {
                rect()
                    .width(Size::fill())
                    .height(Size::px(win.top_spacer))
            }))
            .child(slice)
            .maybe_child((win.bottom_spacer > 0.0).then(|| {
                rect()
                    .width(Size::fill())
                    .height(Size::px(win.bottom_spacer))
            }))
    }
}

fn two_columns(
    header: Element,
    list: Element,
    scroll: ScrollController,
    mut viewport_height: State<f32>,
    editor: Element,
    theme: &crate::ui::theme::ResolvedTheme,
) -> Element {
    rect()
        .width(Size::fill())
        .height(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .child(
            rect()
                .width(Size::px(LIST_WIDTH))
                .height(Size::fill())
                .on_sized(move |e: Event<SizedEventData>| {
                    let h = e.area.height();
                    if (*viewport_height.peek() - h).abs() > 1.0 {
                        viewport_height.set(h);
                    }
                })
                .child(
                    ScrollView::new_controlled(scroll)
                        .width(Size::fill())
                        .height(Size::fill())
                        .child(
                            rect()
                                .width(Size::fill())
                                .padding(Gaps::new_all(8.0))
                                .spacing(2.0)
                                .child(header)
                                .child(list),
                        ),
                ),
        )
        .child(
            rect()
                .width(Size::px(1.0))
                .height(Size::fill())
                .background(theme.rgba(ThemeRole::Text).with_alpha(0.08).to_color()),
        )
        .child(
            ScrollView::new()
                .width(Size::flex(1.0))
                .height(Size::fill())
                .child(editor),
        )
        .into_element()
}

/// Saved addresses: the list, and the selected one (or a new one) in an editor.
#[derive(Clone, PartialEq)]
pub struct AddressesPane;

impl Component for AddressesPane {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut selected = use_state(|| None::<String>);
        let mut loaded = use_state(|| Some(String::from("\u{0}")));
        let scroll = use_scroll_controller(ScrollConfig::default);
        let viewport_height = use_state(|| 480.0f32);
        let fields: [State<String>; 9] = [
            use_state(String::new),
            use_state(String::new),
            use_state(String::new),
            use_state(String::new),
            use_state(String::new),
            use_state(String::new),
            use_state(String::new),
            use_state(String::new),
            use_state(String::new),
        ];
        let mut error = use_state(String::new);
        let addresses = core.model().read().autofill_addresses.clone();
        let current = selected.read().clone();
        if *loaded.peek() != current {
            loaded.set(current.clone());
            let address = current
                .as_deref()
                .and_then(|guid| addresses.iter().find(|a| a.guid == guid))
                .cloned()
                .unwrap_or_default();
            let values = [
                address.name,
                address.organization,
                address.street_address,
                address.address_level2,
                address.address_level1,
                address.postal_code,
                address.country,
                address.tel,
                address.email,
            ];
            for (state, value) in fields.iter().zip(values) {
                let mut state = *state;
                state.set(value);
            }
            error.set(String::new());
        }

        let add_btn = SmallButton {
            label: "Add address".to_string(),
            icon: Some("add".to_string()),
            primary: true,
            on_press: EventHandler::new(move |_| selected.set(None)),
            key: DiffKey::from(&"add"),
        }
        .into_element();
        let list: Element = if addresses.is_empty() {
            empty_note(&theme, "No saved addresses")
        } else {
            let items: Rc<Vec<RecordEntryData>> = Rc::new(
                addresses
                    .iter()
                    .map(|address| RecordEntryData {
                        guid: address.guid.clone(),
                        icon: "address-card",
                        title: if address.name.is_empty() {
                            address.street_address.lines().next().unwrap_or_default().to_string()
                        } else {
                            address.name.clone()
                        },
                        subtitle: address.summary(),
                    })
                    .collect(),
            );
            AutofillVirtualList {
                items,
                selected_guid: current.clone(),
                selected_state: selected,
                scroll,
                viewport_height: *viewport_height.read(),
            }
            .into_element()
        };

        let save_core = core.clone();
        let save_guid = current.clone();
        let save = move |_| {
            let value = |i: usize| fields[i].peek().trim().to_string();
            let address = Address {
                guid: save_guid.clone().unwrap_or_default(),
                name: value(0),
                organization: value(1),
                street_address: value(2),
                address_level2: value(3),
                address_level1: value(4),
                postal_code: value(5),
                country: value(6),
                tel: value(7),
                email: value(8),
                ..Address::default()
            };
            let mut error = error;
            match save_core.invoke(Command::AutofillAddressSave {
                address: Box::new(address),
            }) {
                Ok(()) => error.set(String::new()),
                Err(message) => error.set(message.to_string()),
            }
        };
        let remove_core = core.clone();
        let remove_guid = current.clone();
        let labels = [
            "Name",
            "Organization",
            "Street address",
            "City",
            "State or province",
            "Postal code",
            "Country or region",
            "Phone",
            "Email",
        ];
        let mut editor = rect()
            .width(Size::fill())
            .padding(Gaps::new(16.0, 18.0, 18.0, 18.0))
            .spacing(10.0)
            .child(
                label()
                    .text(if current.is_some() {
                        "Edit address"
                    } else {
                        "Add address"
                    })
                    .font_size(18.0)
                    .font_weight(FontWeight::BOLD)
                    .color(theme.color(ThemeRole::Text)),
            );
        for (state, title) in fields.iter().zip(labels) {
            editor = editor.child(titled_field(&theme, title, field(TextField::new(*state), &theme)));
        }
        editor = editor
            .maybe_child((!error.read().is_empty()).then(|| {
                label()
                    .text(error.read().clone())
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::Danger))
            }))
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .spacing(8.0)
                    .maybe_child(remove_guid.map(|guid| SmallButton {
                        label: "Remove".to_string(),
                        icon: Some("delete".to_string()),
                        primary: false,
                        on_press: EventHandler::new(move |_| {
                            remove_core.invoke_or_log(Command::AutofillRemove { guid: guid.clone() });
                            selected.set(None);
                        }),
                        key: DiffKey::from(&"remove"),
                    }))
                    .child(SmallButton {
                        label: "Save".to_string(),
                        icon: None,
                        primary: true,
                        on_press: EventHandler::new(save),
                        key: DiffKey::from(&"save"),
                    }),
            );
        two_columns(add_btn, list, scroll, viewport_height, editor.into_element(), &theme)
    }
}

/// Saved payment methods: the list, and the selected card (or a new one) in an editor.
#[derive(Clone, PartialEq)]
pub struct CardsPane;

impl Component for CardsPane {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut selected = use_state(|| None::<String>);
        let mut loaded = use_state(|| Some(String::from("\u{0}")));
        let scroll = use_scroll_controller(ScrollConfig::default);
        let viewport_height = use_state(|| 480.0f32);
        let name = use_state(String::new);
        let number = use_state(String::new);
        let month = use_state(String::new);
        let year = use_state(String::new);
        let mut error = use_state(String::new);
        let (cards, locked) = {
            let model = core.model().read();
            (model.autofill_cards.clone(), model.logins_locked)
        };
        let current = selected.read().clone();
        if *loaded.peek() != current {
            loaded.set(current.clone());
            let card = current
                .as_deref()
                .and_then(|guid| cards.iter().find(|c| c.guid == guid))
                .cloned()
                .unwrap_or_default();
            let (mut n, mut num, mut m, mut y) = (name, number, month, year);
            n.set(card.name.clone());
            num.set(card.number.clone());
            m.set(if card.exp_month > 0 {
                format!("{:02}", card.exp_month)
            } else {
                String::new()
            });
            y.set(if card.exp_year > 0 {
                card.exp_year.to_string()
            } else {
                String::new()
            });
            error.set(String::new());
        }
        if locked {
            return rect()
                .width(Size::fill())
                .padding(Gaps::new_all(24.0))
                .child(empty_note(
                    &theme,
                    "Your saved payment methods are locked. Unlock your passwords with your primary password first.",
                ))
                .into_element();
        }
        let add_btn = SmallButton {
            label: "Add card".to_string(),
            icon: Some("add".to_string()),
            primary: true,
            on_press: EventHandler::new(move |_| selected.set(None)),
            key: DiffKey::from(&"add"),
        }
        .into_element();
        let list: Element = if cards.is_empty() {
            empty_note(&theme, "No saved payment methods")
        } else {
            let items: Rc<Vec<RecordEntryData>> = Rc::new(
                cards
                    .iter()
                    .map(|card| RecordEntryData {
                        guid: card.guid.clone(),
                        icon: "payment-card",
                        title: format!("{} {}", card.network(), card.masked()),
                        subtitle: [
                            card.name.clone(),
                            card.value_for(zendia_browser_core::autofill::FieldKind::CcExp),
                        ]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · "),
                    })
                    .collect(),
            );
            AutofillVirtualList {
                items,
                selected_guid: current.clone(),
                selected_state: selected,
                scroll,
                viewport_height: *viewport_height.read(),
            }
            .into_element()
        };
        let save_core = core.clone();
        let save_guid = current.clone();
        let save = move |_| {
            let mut error = error;
            let result = save_core.invoke(Command::AutofillCardSave {
                guid: save_guid.clone(),
                name: name.peek().trim().to_string(),
                number: number.peek().clone(),
                exp_month: month.peek().trim().parse().unwrap_or(0),
                exp_year: year
                    .peek()
                    .trim()
                    .parse::<i32>()
                    .map(|y| if y < 100 { 2000 + y } else { y })
                    .unwrap_or(0),
            });
            match result {
                Ok(()) => error.set(String::new()),
                Err(message) => error.set(message.to_string()),
            }
        };
        let remove_core = core.clone();
        let editor = rect()
            .width(Size::fill())
            .padding(Gaps::new(16.0, 18.0, 18.0, 18.0))
            .spacing(10.0)
            .child(
                label()
                    .text(if current.is_some() { "Edit card" } else { "Add card" })
                    .font_size(18.0)
                    .font_weight(FontWeight::BOLD)
                    .color(theme.color(ThemeRole::Text)),
            )
            .child(titled_field(
                &theme,
                "Card number",
                field(TextField::new(number), &theme),
            ))
            .child(titled_field(
                &theme,
                "Name on card",
                field(TextField::new(name), &theme),
            ))
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .spacing(10.0)
                    .child(rect().width(Size::px(120.0)).child(titled_field(
                        &theme,
                        "Expiry month",
                        field(TextField::new(month), &theme).placeholder("MM").max_chars(2),
                    )))
                    .child(rect().width(Size::px(140.0)).child(titled_field(
                        &theme,
                        "Expiry year",
                        field(TextField::new(year), &theme).placeholder("YYYY").max_chars(4),
                    ))),
            )
            .child(
                label()
                    .width(Size::fill())
                    .text("The security code is never saved.")
                    .font_size(11.5)
                    .color(secondary(&theme)),
            )
            .maybe_child((!error.read().is_empty()).then(|| {
                label()
                    .text(error.read().clone())
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::Danger))
            }))
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .spacing(8.0)
                    .maybe_child(current.clone().map(|guid| SmallButton {
                        label: "Remove".to_string(),
                        icon: Some("delete".to_string()),
                        primary: false,
                        on_press: EventHandler::new(move |_| {
                            remove_core.invoke_or_log(Command::AutofillRemove { guid: guid.clone() });
                            selected.set(None);
                        }),
                        key: DiffKey::from(&"remove"),
                    }))
                    .child(SmallButton {
                        label: "Save".to_string(),
                        icon: None,
                        primary: true,
                        on_press: EventHandler::new(save),
                        key: DiffKey::from(&"save"),
                    }),
            );
        two_columns(add_btn, list, scroll, viewport_height, editor.into_element(), &theme)
    }
}
