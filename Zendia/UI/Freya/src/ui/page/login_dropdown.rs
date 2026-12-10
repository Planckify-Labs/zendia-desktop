/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The list under a focused login field (the old Zendia's login autocomplete popup): the saved logins for the site,
//! "Use a Securely Generated Password" in new-password fields, and Manage Passwords. The arrow keys move through it
//! while the field keeps the keys; Enter uses the chosen row, Escape closes it.

use crate::ui::core_view::use_core;
use crate::ui::kit::{Icon, IconSize, PopupPresence, SelectionPlate, surface_glass, use_interactive_feedback};
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::TabId;
use zendia_browser_core::passwords::{DropdownFooter, LoginDropdown, LoginDropdownEntry};

const WIDTH: f32 = 300.0;
const ROW_HEIGHT: f32 = 44.0;
const FOOTER_HEIGHT: f32 = 34.0;

/// Whether a key goes to the open list rather than the page, and the command it runs.
pub fn dropdown_key_command(dropdown: &LoginDropdown, key: &Key, shift: bool) -> Option<Command> {
    match key {
        Key::Named(NamedKey::ArrowDown) => Some(Command::LoginDropdownMove { delta: 1 }),
        Key::Named(NamedKey::ArrowUp) => Some(Command::LoginDropdownMove { delta: -1 }),
        Key::Named(NamedKey::Enter) if dropdown.selected.is_some() => Some(Command::LoginDropdownPick { index: None }),
        Key::Named(NamedKey::Escape) => Some(Command::LoginDropdownClose),
        // Shift+Delete forgets the chosen form history row, as in the old Zendia.
        Key::Named(NamedKey::Delete) if shift => match dropdown.selected.and_then(|i| dropdown.entries.get(i)) {
            Some(LoginDropdownEntry::History { value }) => Some(Command::FormHistoryRemove {
                field: dropdown.field_name.clone(),
                value: value.clone(),
            }),
            _ => None,
        },
        _ => None,
    }
}

#[derive(Clone, PartialEq)]
pub struct LoginDropdownLayer {
    tab_id: TabId,
    viewport: (f32, f32),
    key: DiffKey,
}

impl LoginDropdownLayer {
    pub fn new(tab_id: TabId, viewport: (f32, f32)) -> Self {
        Self {
            tab_id,
            viewport,
            key: DiffKey::None,
        }
    }
}

impl KeyExt for LoginDropdownLayer {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

fn row_height(entry: &LoginDropdownEntry) -> f32 {
    match entry {
        LoginDropdownEntry::Generated { .. } => ROW_HEIGHT + 16.0,
        LoginDropdownEntry::History { .. } => 32.0,
        _ => ROW_HEIGHT,
    }
}

impl Component for LoginDropdownLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let (current, zoom) = {
            let model = core.model().read();
            (
                model.login_dropdown.clone().filter(|d| d.tab_id == self.tab_id),
                model.zoom_for_tab(self.tab_id),
            )
        };
        let shown = crate::ui::kit::use_last_some(&current);
        let Some(dropdown) = shown else {
            return rect().into_element();
        };
        let open = current.is_some();
        let (x, y, _, h) = dropdown.anchor;
        let z = |v: i32| v as f32 * zoom;
        let has_footer = dropdown.footer != DropdownFooter::None;
        let height: f32 =
            dropdown.entries.iter().map(row_height).sum::<f32>() + if has_footer { FOOTER_HEIGHT } else { 0.0 } + 12.0;
        let (vw, vh) = self.viewport;
        let below = z(y) + z(h) + 2.0;
        let top = if below + height > vh - 4.0 && z(y) - height - 2.0 > 4.0 {
            z(y) - height - 2.0
        } else {
            below
        };
        let left = z(x).min(vw - WIDTH - 6.0).max(6.0);

        let mut offsets = Vec::new();
        let mut at = 0.0;
        for entry in &dropdown.entries {
            offsets.push((at, row_height(entry)));
            at += row_height(entry) + 2.0;
        }
        let footer_top = at;
        let selected = dropdown
            .selected
            .map(|index| offsets.get(index).copied().unwrap_or((footer_top, FOOTER_HEIGHT)));
        let lens_tint = match theme.scheme {
            ResolvedScheme::Dark => crate::ui::liquid_glass::tokens::rgba(255.0, 255.0, 255.0, 0.13),
            ResolvedScheme::Light => crate::ui::liquid_glass::tokens::rgba(0.0, 0.0, 0.0, 0.1),
        };

        let mut rows = rect().width(Size::fill()).spacing(2.0);
        for (index, entry) in dropdown.entries.iter().enumerate() {
            let pick_core = core.clone();
            rows = rows.child(
                DropdownRow {
                    entry: Some(entry.clone()),
                    footer: dropdown.footer,
                    on_pick: EventHandler::new(move |_| {
                        pick_core.invoke_or_log(Command::LoginDropdownPick { index: Some(index) });
                    }),
                    key: DiffKey::None,
                }
                .key(index),
            );
        }
        if has_footer {
            let manage_core = core.clone();
            let manage_index = dropdown.entries.len();
            rows = rows.child(
                DropdownRow {
                    entry: None,
                    footer: dropdown.footer,
                    on_pick: EventHandler::new(move |_| {
                        manage_core.invoke_or_log(Command::LoginDropdownPick {
                            index: Some(manage_index),
                        });
                    }),
                    key: DiffKey::None,
                }
                .key("manage"),
            );
        }

        rect()
            .position(Position::new_absolute().left(left).top(top))
            .layer(Layer::Relative(9))
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .child(
                PopupPresence::inline(open).child(
                    surface_glass(12.0).child(
                        rect()
                            .width(Size::px(WIDTH))
                            .padding(Gaps::new_all(6.0))
                            .a11y_role(AccessibilityRole::ListBox)
                            .child(
                                SelectionPlate::new(selected, Color::TRANSPARENT)
                                    .glass(lens_tint)
                                    .corner_radius(8.0)
                                    .key("login-dropdown-lens"),
                            )
                            .child(rows),
                    ),
                ),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// A row of the list; `None` is the Manage Passwords footer.
#[derive(Clone, PartialEq)]
struct DropdownRow {
    entry: Option<LoginDropdownEntry>,
    footer: DropdownFooter,
    on_pick: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for DropdownRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for DropdownRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let on_pick = self.on_pick.clone();
        let (icon, title, detail, height): (&str, String, Option<String>, f32) = match &self.entry {
            None => match self.footer {
                DropdownFooter::ManageAddresses => {
                    ("address-card", "Manage addresses".to_string(), None, FOOTER_HEIGHT)
                }
                DropdownFooter::ManageCards => (
                    "payment-card",
                    "Manage payment methods".to_string(),
                    None,
                    FOOTER_HEIGHT,
                ),
                _ => ("passwords", "Manage Passwords".to_string(), None, FOOTER_HEIGHT),
            },
            Some(LoginDropdownEntry::Login { username, from, .. }) => (
                "key",
                if username.is_empty() {
                    "No username".to_string()
                } else {
                    username.clone()
                },
                Some(match from {
                    Some(host) => host.clone(),
                    None => "From this website".to_string(),
                }),
                ROW_HEIGHT,
            ),
            Some(LoginDropdownEntry::Generated { password }) => (
                "key",
                "Use a Securely Generated Password".to_string(),
                Some(format!("{password}\nZendia will save this password for this website.")),
                ROW_HEIGHT + 16.0,
            ),
            Some(LoginDropdownEntry::Address { primary, secondary, .. }) => {
                ("address-card", primary.clone(), Some(secondary.clone()), ROW_HEIGHT)
            }
            Some(LoginDropdownEntry::Card { primary, secondary, .. }) => {
                ("payment-card", primary.clone(), Some(secondary.clone()), ROW_HEIGHT)
            }
            Some(LoginDropdownEntry::History { value }) => ("history", value.clone(), None, 32.0),
            Some(LoginDropdownEntry::Unlock) => (
                "lock",
                "Saved passwords are locked".to_string(),
                Some("Enter your primary password to use them.".to_string()),
                ROW_HEIGHT,
            ),
        };
        rect()
            .width(Size::fill())
            .height(Size::px(height))
            .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .background(fb.background(
                Color::TRANSPARENT,
                theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color(),
                theme.rgba(ThemeRole::Text).with_alpha(0.13).to_color(),
            ))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(10.0)
            .cursor(CursorIcon::Pointer)
            .a11y_role(AccessibilityRole::ListBoxOption)
            .a11y_alt(title.clone())
            .on_pointer_over(fb.on_pointer_over())
            .on_pointer_out(fb.on_pointer_out())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_pick.call(());
            })
            .child(Icon::new(icon).size(IconSize::Small).color(muted))
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(1.0)
                    .child(
                        label()
                            .width(Size::fill())
                            .text(title)
                            .font_size(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(text),
                    )
                    .maybe_child(detail.map(|detail| {
                        label()
                            .width(Size::fill())
                            .text(detail)
                            .font_size(11.5)
                            .max_lines(2)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(muted)
                    })),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
