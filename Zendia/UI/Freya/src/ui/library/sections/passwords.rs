/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The library's Passwords section: the saved logins, as the old Zendia's `about:logins` kept them. Search, sort
//! (site, last used, last changed, alerts first), a login's details with its password hidden until shown, copying,
//! editing, adding, removing, import from a CSV file and export to one, and warnings for logins of breached sites
//! and for reused or weak passwords. When a primary password locks the logins, the section asks for it first.
//!
//! It shows what the core holds (`model.logins`); every change goes through `login.*` and `logins.*` commands.

use crate::ui::core_view::use_core;
use crate::ui::kit::Pressable;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::text_field::TextField;
use crate::ui::kit::{
    ConfirmationCard, DEFAULT_OVERSCAN_PX, Icon, IconSize, SelectionPlate, compute_fixed_window, mix_color,
    scroll_item_into_view, surface_glass, use_interactive_feedback,
};
use crate::ui::library::nav::{LibraryNavLayout, LibraryNavRow, use_library_nav};
use crate::ui::library::search::{LibraryFilterChip, LibraryFilterGroup, LibrarySearchBar};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;
use std::collections::BTreeSet;
use std::rc::Rc;
use zendia_browser_core::commands::Command;
use zendia_browser_core::library::LibrarySection;
use zendia_browser_core::passwords::{self, Login};

/// Width of this section's body next to the rail: the list and the details.
pub const WIDTH: f32 = 680.0;
const LIST_WIDTH: f32 = 270.0;
const ROW_HEIGHT: f32 = 50.0;
const ROW_PITCH: f32 = ROW_HEIGHT + 2.0;

/// How the list is ordered (about:logins' sort menu).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoginSort {
    Name,
    LastUsed,
    LastChanged,
    Alerts,
}

impl LoginSort {
    const ALL: [Self; 4] = [Self::Name, Self::LastUsed, Self::LastChanged, Self::Alerts];

    fn id(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::LastUsed => "last-used",
            Self::LastChanged => "last-changed",
            Self::Alerts => "alerts",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Name => "Name (A-Z)",
            Self::LastUsed => "Last used",
            Self::LastChanged => "Last changed",
            Self::Alerts => "Alerts",
        }
    }
}

/// What a login is warned about.
#[derive(Clone, Debug, PartialEq, Eq)]
enum LoginAlert {
    Breach(String),
    Reused,
    Weak,
}

/// What the details pane shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Pane {
    Nothing,
    Login(String),
    Editing(Option<String>),
}

fn alert_for(
    login: &Login,
    breached: &std::collections::BTreeMap<String, String>,
    reused: &BTreeSet<String>,
) -> Option<LoginAlert> {
    if let Some(name) = breached.get(&login.guid) {
        Some(LoginAlert::Breach(name.clone()))
    } else if reused.contains(&login.guid) {
        Some(LoginAlert::Reused)
    } else if passwords::is_weak(&login.password) {
        Some(LoginAlert::Weak)
    } else {
        None
    }
}

fn format_date(when: i64) -> String {
    passwords::display_date(when)
}

/// The section: saved logins, addresses and payment methods, one tab each.
#[derive(Clone, PartialEq)]
pub struct PasswordsSection;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ManagerTab {
    Logins,
    Addresses,
    Cards,
}

impl Component for PasswordsSection {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut tab = use_state(|| ManagerTab::Logins);
        let current = *tab.read();
        let mut tabs = rect()
            .direction(Direction::Horizontal)
            .spacing(6.0)
            .padding(Gaps::new(10.0, 12.0, 0.0, 12.0));
        for (which, title, icon) in [
            (ManagerTab::Logins, "Passwords", "passwords"),
            (ManagerTab::Addresses, "Addresses", "address-card"),
            (ManagerTab::Cards, "Payment methods", "payment-card"),
        ] {
            let selected = current == which;
            tabs = tabs.child(
                Pressable::new(999.0).child(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::Center)
                        .spacing(6.0)
                        .padding(Gaps::new(6.0, 12.0, 6.0, 12.0))
                        .corner_radius(CornerRadius::new_all(999.0))
                        .background(if selected {
                            theme.rgba(ThemeRole::Text).with_alpha(0.12).to_color()
                        } else {
                            Color::TRANSPARENT
                        })
                        .cursor(CursorIcon::Pointer)
                        .a11y_role(AccessibilityRole::Tab)
                        .a11y_alt(title)
                        .on_press(move |_| tab.set(which))
                        .child(Icon::new(icon).size(IconSize::Small).color(if selected {
                            theme.color(ThemeRole::Text)
                        } else {
                            secondary(&theme)
                        }))
                        .child(
                            label()
                                .text(title)
                                .font_size(12.5)
                                .font_weight(if selected {
                                    FontWeight::SEMI_BOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .color(if selected {
                                    theme.color(ThemeRole::Text)
                                } else {
                                    secondary(&theme)
                                }),
                        ),
                ),
            );
        }
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .content(Content::Flex)
            .child(tabs)
            .child(rect().width(Size::fill()).height(Size::flex(1.0)).child(match current {
                ManagerTab::Logins => LoginsPane.into_element(),
                ManagerTab::Addresses => super::autofill::AddressesPane.into_element(),
                ManagerTab::Cards => super::autofill::CardsPane.into_element(),
            }))
    }
}

/// The saved logins.
#[derive(Clone, PartialEq)]
struct LoginsPane;

impl Component for LoginsPane {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let query = use_state(String::new);
        let filters_open = use_state(|| false);
        let mut sort = use_state(|| LoginSort::Name);
        let mut pane = use_state(|| Pane::Nothing);
        let edit_origin = use_state(String::new);
        let edit_username = use_state(String::new);
        let edit_password = use_state(String::new);
        let unlock_text = use_state(String::new);
        let unlock_error = use_state(String::new);
        let mut confirm_remove_all = use_state(|| false);
        let mut scroll_controller = use_scroll_controller(ScrollConfig::default);
        let mut viewport_height = use_state(|| 480.0f32);

        let (logins, breached, locked, has_logins) = {
            let model = core.model().read();
            (
                model.logins.clone(),
                model.logins_breached.clone(),
                model.logins_locked,
                !model.logins.is_empty(),
            )
        };
        let reused = passwords::reused(&logins);
        let needle = query.read().trim().to_lowercase();
        let mut listed: Vec<Login> = logins
            .iter()
            .filter(|login| {
                needle.is_empty()
                    || login.origin.to_lowercase().contains(&needle)
                    || login.username.to_lowercase().contains(&needle)
            })
            .cloned()
            .collect();
        match *sort.read() {
            LoginSort::Name => listed.sort_by_key(|l| (l.display_host(), l.username.to_lowercase())),
            LoginSort::LastUsed => listed.sort_by_key(|l| std::cmp::Reverse(l.time_last_used)),
            LoginSort::LastChanged => listed.sort_by_key(|l| std::cmp::Reverse(l.time_password_changed)),
            LoginSort::Alerts => listed.sort_by_key(|l| {
                let rank = match alert_for(l, &breached, &reused) {
                    Some(LoginAlert::Breach(_)) => 0,
                    Some(LoginAlert::Reused) => 1,
                    Some(LoginAlert::Weak) => 2,
                    None => 3,
                };
                (rank, l.display_host())
            }),
        }

        // The pane follows the list: a removed login's details go, and the first login shows when none is chosen.
        let current_pane = pane.read().clone();
        let shown_pane = match &current_pane {
            Pane::Login(guid) if !logins.iter().any(|l| &l.guid == guid) => {
                listed.first().map_or(Pane::Nothing, |l| Pane::Login(l.guid.clone()))
            }
            Pane::Nothing => listed.first().map_or(Pane::Nothing, |l| Pane::Login(l.guid.clone())),
            other => other.clone(),
        };
        if shown_pane != current_pane {
            pane.set(shown_pane.clone());
        }

        let nav_rows: Vec<LibraryNavRow> = listed
            .iter()
            .map(|login| LibraryNavRow::new(format!("login:{}", login.guid), None))
            .collect();
        let cursor_key = use_library_nav(LibrarySection::Passwords, LibraryNavLayout::List, nav_rows);
        let mut seen_cursor = use_state(|| None::<String>);
        if *seen_cursor.peek() != cursor_key {
            seen_cursor.set(cursor_key.clone());
            if let Some(guid) = cursor_key.as_deref().and_then(|key| key.strip_prefix("login:")) {
                pane.set(Pane::Login(guid.to_string()));
                if let Some(idx) = listed.iter().position(|l| l.guid == guid) {
                    let content_height = listed.len() as f32 * ROW_PITCH + 12.0;
                    scroll_item_into_view(
                        &mut scroll_controller,
                        idx as f32 * ROW_PITCH,
                        ROW_HEIGHT,
                        *viewport_height.peek(),
                        content_height,
                    );
                }
            }
        }

        let start_edit = move |login: Option<Login>| {
            let (mut o, mut u, mut p) = (edit_origin, edit_username, edit_password);
            match &login {
                Some(login) => {
                    o.set(login.origin.clone());
                    u.set(login.username.clone());
                    p.set(login.password.clone());
                }
                None => {
                    o.set(String::new());
                    u.set(String::new());
                    p.set(String::new());
                }
            }
            let mut pane = pane;
            pane.set(Pane::Editing(login.map(|l| l.guid)));
        };

        let sort_group = LibraryFilterGroup::new(
            "sort",
            "Sort by",
            LoginSort::ALL
                .into_iter()
                .map(|s| LibraryFilterChip::new(s.id(), s.label(), *sort.read() == s))
                .collect(),
        );
        let search_bar = LibrarySearchBar::new("Search Passwords", query)
            .filter_title("Sort…")
            .filter_groups(vec![sort_group])
            .filters_open(filters_open)
            .auto_focus(!locked)
            .on_toggle_filter(move |(_, option): (String, String)| {
                if let Some(chosen) = LoginSort::ALL.into_iter().find(|s| s.id() == option) {
                    sort.set_if_modified(chosen);
                }
            })
            .trailing_action(SmallButton {
                label: "New".to_string(),
                icon: Some("add".to_string()),
                primary: true,
                on_press: EventHandler::new(move |_| start_edit(None)),
                key: DiffKey::None,
            });

        if locked {
            let unlock_core = core.clone();
            let submit = move |_| {
                let mut unlock_error = unlock_error;
                let password = unlock_text.peek().clone();
                match unlock_core.invoke(Command::PasswordsUnlock { password }) {
                    Ok(()) => unlock_error.set(String::new()),
                    Err(error) => unlock_error.set(error.to_string()),
                }
            };
            return rect()
                .width(Size::fill())
                .height(Size::fill())
                .padding(Gaps::new_all(24.0))
                .center()
                .child(
                    surface_glass(16.0).elevated(false).child(
                        rect()
                            .width(Size::px(360.0))
                            .padding(Gaps::new_all(18.0))
                            .spacing(12.0)
                            .child(
                                rect()
                                    .direction(Direction::Horizontal)
                                    .cross_align(Alignment::Center)
                                    .spacing(10.0)
                                    .child(Icon::new("lock").size(IconSize::Regular).role(ThemeRole::Accent))
                                    .child(
                                        label()
                                            .text("Your saved passwords are locked")
                                            .font_size(15.0)
                                            .font_weight(FontWeight::SEMI_BOLD)
                                            .color(theme.color(ThemeRole::Text)),
                                    ),
                            )
                            .child(
                                label()
                                    .width(Size::fill())
                                    .text("Please enter your Primary Password.")
                                    .font_size(13.0)
                                    .color(secondary(&theme)),
                            )
                            .child(
                                field(TextField::new(unlock_text), &theme)
                                    .masked(true)
                                    .auto_focus(true)
                                    .width(Size::fill())
                                    .on_submit(submit.clone()),
                            )
                            .maybe_child((!unlock_error.read().is_empty()).then(|| {
                                label()
                                    .text(unlock_error.read().clone())
                                    .font_size(12.0)
                                    .color(theme.color(ThemeRole::Danger))
                            }))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .main_align(Alignment::End)
                                    .direction(Direction::Horizontal)
                                    .child(SmallButton {
                                        label: "Unlock".to_string(),
                                        icon: None,
                                        primary: true,
                                        on_press: EventHandler::new(move |_| submit(String::new())),
                                        key: DiffKey::None,
                                    }),
                            ),
                    ),
                )
                .into_element();
        }

        let selected_index = match &shown_pane {
            Pane::Login(guid) | Pane::Editing(Some(guid)) => listed.iter().position(|l| &l.guid == guid),
            _ => None,
        };
        let lens_tint = match theme.scheme {
            ResolvedScheme::Dark => crate::ui::liquid_glass::tokens::rgba(255.0, 255.0, 255.0, 0.13),
            ResolvedScheme::Light => crate::ui::liquid_glass::tokens::rgba(0.0, 0.0, 0.0, 0.1),
        };
        let list_body = if listed.is_empty() {
            rect()
                .width(Size::fill())
                .padding(Gaps::new(28.0, 16.0, 16.0, 16.0))
                .spacing(6.0)
                .child(
                    label()
                        .width(Size::fill())
                        .text(if has_logins {
                            "No logins found"
                        } else {
                            "No saved passwords"
                        })
                        .font_size(14.0)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .text_align(TextAlign::Center)
                        .color(theme.color(ThemeRole::Text)),
                )
                .child(
                    label()
                        .width(Size::fill())
                        .text(if has_logins {
                            "No login matches your search."
                        } else {
                            "When you save a password, it shows up here. Or import them from a file."
                        })
                        .font_size(12.0)
                        .text_align(TextAlign::Center)
                        .color(secondary(&theme)),
                )
                .into_element()
        } else {
            let items: Rc<Vec<(Login, Option<LoginAlert>)>> = Rc::new(
                listed
                    .iter()
                    .map(|login| (login.clone(), alert_for(login, &breached, &reused)))
                    .collect(),
            );
            let selected_guid = match &shown_pane {
                Pane::Login(g) | Pane::Editing(Some(g)) => Some(g.clone()),
                _ => None,
            };
            LoginsVirtualList {
                items,
                scroll: scroll_controller,
                viewport_height: *viewport_height.read(),
                selected_index,
                selected_guid,
                cursor_key,
                lens_tint,
                pane,
            }
            .into_element()
        };

        let import_core = core.clone();
        let browser_import_core = core.clone();
        let export_core = core.clone();
        let footer = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .spacing(6.0)
            .padding(Gaps::new(6.0, 8.0, 8.0, 8.0))
            .child(SmallButton {
                label: "Import CSV…".to_string(),
                icon: Some("import".to_string()),
                primary: false,
                on_press: EventHandler::new(move |_| {
                    let core = import_core.clone();
                    pick_file(false, move |path| {
                        core.invoke_or_log(Command::LoginsImport { path });
                    });
                }),
                key: DiffKey::from(&"import"),
            })
            .child(SmallButton {
                label: "From Browser…".to_string(),
                icon: None,
                primary: false,
                on_press: EventHandler::new(move |_| {
                    browser_import_core.invoke_or_log(Command::ImportOpen { source_key: None });
                }),
                key: DiffKey::from(&"import-browser"),
            })
            .child(SmallButton {
                label: "Export…".to_string(),
                icon: None,
                primary: false,
                on_press: EventHandler::new(move |_| {
                    let core = export_core.clone();
                    pick_file(true, move |path| {
                        core.invoke_or_log(Command::LoginsExport { path });
                    });
                }),
                key: DiffKey::from(&"export"),
            })
            .maybe_child(has_logins.then(|| SmallButton {
                label: "Remove All".to_string(),
                icon: None,
                primary: false,
                on_press: EventHandler::new(move |_| confirm_remove_all.set(true)),
                key: DiffKey::from(&"remove-all"),
            }));

        let list_column = rect()
            .width(Size::px(LIST_WIDTH))
            .height(Size::fill())
            .content(Content::Flex)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .on_sized(move |e: Event<SizedEventData>| {
                        let h = e.area.height();
                        if (*viewport_height.peek() - h).abs() > 1.0 {
                            viewport_height.set(h);
                        }
                    })
                    .child(
                        ScrollView::new_controlled(scroll_controller)
                            .width(Size::fill())
                            .height(Size::fill())
                            .child(list_body),
                    ),
            )
            .child(footer);

        let details: Element = if *confirm_remove_all.read() {
            let core = core.clone();
            rect()
                .width(Size::fill())
                .padding(Gaps::new_all(16.0))
                .child(
                    ConfirmationCard::new(
                        "Remove all passwords?",
                        "This removes every saved login from this device. You can't undo this.",
                    )
                    .confirm_label("Remove All")
                    .danger(true)
                    .on_confirm(move |_| {
                        core.invoke_or_log(Command::LoginsRemoveAll);
                        confirm_remove_all.set(false);
                    })
                    .on_cancel(move |_| confirm_remove_all.set(false)),
                )
                .into_element()
        } else {
            match &shown_pane {
                Pane::Nothing => rect().into_element(),
                Pane::Login(guid) => match logins.iter().find(|l| &l.guid == guid) {
                    Some(login) => LoginDetails {
                        login: login.clone(),
                        alert: alert_for(login, &breached, &reused),
                        on_edit: EventHandler::new({
                            let login = login.clone();
                            move |_| start_edit(Some(login.clone()))
                        }),
                        key: DiffKey::None,
                    }
                    .key(guid)
                    .into_element(),
                    None => rect().into_element(),
                },
                Pane::Editing(guid) => LoginEditor {
                    guid: guid.clone(),
                    origin: edit_origin,
                    username: edit_username,
                    password: edit_password,
                    on_done: EventHandler::new(move |saved: Option<String>| {
                        let mut pane = pane;
                        pane.set(saved.map_or(Pane::Nothing, Pane::Login));
                    }),
                    key: DiffKey::None,
                }
                .key(format!("{guid:?}"))
                .into_element(),
            }
        };

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .content(Content::Flex)
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(10.0, 12.0, 6.0, 12.0))
                    .child(search_bar),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .child(list_column)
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
                            .child(details),
                    ),
            )
            .into_element()
    }
}

/// The desktop's file chooser for a CSV file: one to open, or a place to save (`passwords.csv`).
fn pick_file(save: bool, on_picked: impl FnOnce(String) + 'static) {
    let (tx, rx) = async_channel::bounded::<Option<std::path::PathBuf>>(1);
    let _ = std::thread::Builder::new()
        .name("zendia-passwords-file".into())
        .spawn(move || {
            let dialog = rfd::FileDialog::new().add_filter("CSV", &["csv"]);
            let picked = if save {
                dialog
                    .set_title("Export Passwords")
                    .set_file_name("passwords.csv")
                    .save_file()
            } else {
                dialog.set_title("Import Passwords").pick_file()
            };
            let _ = tx.send_blocking(picked);
        });
    spawn(async move {
        if let Ok(Some(path)) = rx.recv().await {
            on_picked(path.to_string_lossy().into_owned());
        }
    });
}

/// Secondary text on the library's glass: its text colour, dimmed, as the other sections draw it.
pub(super) fn secondary(theme: &crate::ui::theme::ResolvedTheme) -> Color {
    theme.faded(ThemeRole::Text, 0.6)
}

pub(super) fn field(text_field: TextField, theme: &crate::ui::theme::ResolvedTheme) -> TextField {
    let well = theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color();
    text_field
        .background(well)
        .focus_background(well)
        .border(theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(), 1.0)
        .focus_border(theme.color(ThemeRole::Accent), 1.5)
        .corner_radius(CornerRadius::new_all(8.0))
        .padding(Gaps::new(7.0, 10.0, 7.0, 10.0))
}

#[derive(Clone, PartialEq)]
struct LoginsVirtualList {
    items: Rc<Vec<(Login, Option<LoginAlert>)>>,
    scroll: ScrollController,
    viewport_height: f32,
    selected_index: Option<usize>,
    selected_guid: Option<String>,
    cursor_key: Option<String>,
    lens_tint: crate::ui::liquid_glass::Rgba,
    pane: State<Pane>,
}

impl Component for LoginsVirtualList {
    fn render(&self) -> impl IntoElement {
        let (_, scroll_y): (i32, i32) = self.scroll.into();
        let gap = ROW_PITCH - ROW_HEIGHT;
        let win = compute_fixed_window(
            self.items.len(),
            ROW_HEIGHT,
            gap,
            scroll_y,
            self.viewport_height,
            DEFAULT_OVERSCAN_PX,
        );
        let mut slice = rect().width(Size::fill()).spacing(gap);
        for index in win.range {
            let (login, alert) = &self.items[index];
            let guid = login.guid.clone();
            let selected = self.selected_guid.as_deref() == Some(guid.as_str());
            let cursor = self.cursor_key.as_deref().and_then(|k| k.strip_prefix("login:")) == Some(guid.as_str());
            let mut pane = self.pane;
            slice = slice.child(
                LoginRow {
                    login: login.clone(),
                    alert: alert.clone(),
                    selected,
                    cursor,
                    on_select: EventHandler::new(move |_| {
                        pane.set(Pane::Login(guid.clone()));
                    }),
                    key: DiffKey::None,
                }
                .key(&login.guid),
            );
        }
        rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 8.0, 8.0, 8.0))
            .child(
                SelectionPlate::new(
                    self.selected_index.map(|i| (i as f32 * ROW_PITCH, ROW_HEIGHT)),
                    Color::TRANSPARENT,
                )
                .glass(self.lens_tint)
                .corner_radius(10.0)
                .key("login-lens"),
            )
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

/// One login in the list.
#[derive(Clone, PartialEq)]
struct LoginRow {
    login: Login,
    alert: Option<LoginAlert>,
    selected: bool,
    cursor: bool,
    on_select: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for LoginRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for LoginRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let press = use_liquid_press(true);
        let host = self.login.display_host();
        let initial = host
            .trim_start_matches("www.")
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "?".to_string());
        let (badge_bg, badge_fg) = crate::ui::chrome::sidebar::state::favicon_badge_colors(Some(&host), &theme);
        let alert_color = match self.alert {
            Some(LoginAlert::Breach(_)) => Some(theme.color(ThemeRole::Danger)),
            Some(LoginAlert::Reused) | Some(LoginAlert::Weak) => Some(theme.color(ThemeRole::Warning)),
            None => None,
        };
        let on_select = self.on_select.clone();
        let bg = if self.selected {
            Color::TRANSPARENT
        } else {
            fb.background(
                Color::TRANSPARENT,
                theme.rgba(ThemeRole::Text).with_alpha(0.06).to_color(),
                theme.rgba(ThemeRole::Text).with_alpha(0.12).to_color(),
            )
        };
        let mut row = rect()
            .width(Size::fill())
            .height(Size::px(ROW_HEIGHT))
            .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
            .corner_radius(CornerRadius::new_all(10.0))
            .background(bg)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(10.0)
            .cursor(CursorIcon::Pointer)
            .a11y_role(AccessibilityRole::ListItem)
            .a11y_alt(format!("{host} {}", self.login.username))
            .on_pointer_over(fb.on_pointer_over())
            .on_pointer_out(fb.on_pointer_out())
            .on_press(move |_| on_select.call(()))
            .child(press.lift_in(Corners::Fixed(10.0), Gaps::new_all(0.0)))
            .child(
                rect()
                    .width(Size::px(26.0))
                    .height(Size::px(26.0))
                    .corner_radius(CornerRadius::new_all(7.0))
                    .background(badge_bg)
                    .center()
                    .child(
                        label()
                            .text(initial)
                            .font_size(13.0)
                            .font_weight(FontWeight::BOLD)
                            .color(badge_fg),
                    ),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(2.0)
                    .child(
                        label()
                            .width(Size::fill())
                            .text(host)
                            .font_size(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        label()
                            .width(Size::fill())
                            .text(if self.login.username.is_empty() {
                                "No username".to_string()
                            } else {
                                self.login.username.clone()
                            })
                            .font_size(12.0)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(secondary(&theme)),
                    ),
            )
            .maybe_child(alert_color.map(|color| {
                rect()
                    .width(Size::px(8.0))
                    .height(Size::px(8.0))
                    .corner_radius(CornerRadius::new_all(4.0))
                    .background(color)
            }));
        if self.cursor {
            row = row.border(
                Border::new()
                    .width(1.5)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::FocusRing)),
            );
        }
        press.attach(row, Some(fb))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// A login's details: where, who, the password (hidden until shown), when, and its warning.
#[derive(Clone, PartialEq)]
struct LoginDetails {
    login: Login,
    alert: Option<LoginAlert>,
    on_edit: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for LoginDetails {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for LoginDetails {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut revealed = use_state(|| false);
        let copied = use_state(|| None::<&'static str>);
        let mut confirm_remove = use_state(|| false);
        let login = &self.login;

        let copy = move |what: &'static str, text: String| {
            let mut copied = copied;
            let _ = freya::clipboard::Clipboard::set(text);
            copied.set(Some(what));
            spawn(async move {
                timer(std::time::Duration::from_secs(2)).await;
                copied.set(None);
            });
        };
        let copied_now = *copied.read();

        let row = |title: &str, value: Element| {
            rect()
                .width(Size::fill())
                .spacing(4.0)
                .child(
                    label()
                        .text(title.to_string())
                        .font_size(11.5)
                        .font_weight(FontWeight::MEDIUM)
                        .color(secondary(&theme)),
                )
                .child(value)
        };
        let value_text = |text: String| {
            label()
                .width(Size::flex(1.0))
                .text(text)
                .font_size(13.5)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .color(theme.color(ThemeRole::Text))
        };
        let line = |content: Element, button: Element| {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::Center)
                .spacing(8.0)
                .child(content)
                .child(button)
        };

        let username = login.username.clone();
        let password = login.password.clone();
        let username_copy = copy;
        let password_copy = copy;
        let username_button = SmallButton {
            label: if copied_now == Some("username") {
                "Copied!"
            } else {
                "Copy"
            }
            .to_string(),
            icon: Some("copy".to_string()),
            primary: false,
            on_press: EventHandler::new(move |_| username_copy("username", username.clone())),
            key: DiffKey::from(&"copy-username"),
        };
        let password_buttons = rect()
            .direction(Direction::Horizontal)
            .spacing(6.0)
            .child(SmallButton {
                label: if *revealed.read() { "Hide" } else { "Show" }.to_string(),
                icon: None,
                primary: false,
                on_press: EventHandler::new(move |_| {
                    let now = *revealed.peek();
                    revealed.set(!now);
                }),
                key: DiffKey::from(&"reveal"),
            })
            .child(SmallButton {
                label: if copied_now == Some("password") {
                    "Copied!"
                } else {
                    "Copy"
                }
                .to_string(),
                icon: Some("copy".to_string()),
                primary: false,
                on_press: EventHandler::new(move |_| password_copy("password", password.clone())),
                key: DiffKey::from(&"copy-password"),
            });
        let shown_password = if *revealed.read() {
            login.password.clone()
        } else {
            "•".repeat(login.password.chars().count().clamp(8, 16))
        };

        let alert_box = self.alert.clone().map(|alert| {
            let (title, body, role) = match alert {
                LoginAlert::Breach(name) => (
                    "Breached website".to_string(),
                    format!(
                        "Passwords were leaked or stolen from this website ({name}) since you last updated your login \
                         details. Change your password to protect your account."
                    ),
                    ThemeRole::Danger,
                ),
                LoginAlert::Reused => (
                    "Reused password".to_string(),
                    "This password is also used on another website. If one of them leaks it, both accounts are at \
                     risk. Use a different password here."
                        .to_string(),
                    ThemeRole::Warning,
                ),
                LoginAlert::Weak => (
                    "Weak password".to_string(),
                    "This password is short or easy to guess. Change it to a strong one; Zendia can generate one on \
                     the site's change-password page."
                        .to_string(),
                    ThemeRole::Warning,
                ),
            };
            let origin = login.origin.clone();
            let open_core = core.clone();
            rect()
                .width(Size::fill())
                .padding(Gaps::new_all(12.0))
                .spacing(6.0)
                .corner_radius(CornerRadius::new_all(10.0))
                .background(theme.rgba(role).with_alpha(0.12).to_color())
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(theme.rgba(role).with_alpha(0.45).to_color()),
                )
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::Center)
                        .spacing(8.0)
                        .child(Icon::new("warning").size(IconSize::Small).role(role))
                        .child(
                            label()
                                .text(title)
                                .font_size(13.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::Text)),
                        ),
                )
                .child(
                    label()
                        .width(Size::fill())
                        .text(body)
                        .font_size(12.0)
                        .color(secondary(&theme)),
                )
                .child(SmallButton {
                    label: format!("Go to {}", login.display_host()),
                    icon: None,
                    primary: true,
                    on_press: EventHandler::new(move |_| {
                        open_core.invoke_or_log(Command::TabNew {
                            url: Some(origin.clone()),
                            after: None,
                            activate: true,
                        });
                    }),
                    key: DiffKey::from(&"go"),
                })
        });

        let edit = self.on_edit.clone();
        let guid = login.guid.clone();
        let remove_core = core.clone();
        let actions: Element = if *confirm_remove.read() {
            ConfirmationCard::new(
                "Remove this login?",
                "Zendia will forget this login. You can't undo this.",
            )
            .confirm_label("Remove")
            .danger(true)
            .on_confirm(move |_| {
                remove_core.invoke_or_log(Command::LoginRemove { guid: guid.clone() });
                confirm_remove.set(false);
            })
            .on_cancel(move |_| confirm_remove.set(false))
            .into_element()
        } else {
            rect()
                .direction(Direction::Horizontal)
                .spacing(8.0)
                .child(SmallButton {
                    label: "Edit".to_string(),
                    icon: Some("edit".to_string()),
                    primary: false,
                    on_press: EventHandler::new(move |_| edit.call(())),
                    key: DiffKey::from(&"edit"),
                })
                .child(SmallButton {
                    label: "Remove".to_string(),
                    icon: Some("delete".to_string()),
                    primary: false,
                    on_press: EventHandler::new(move |_| confirm_remove.set(true)),
                    key: DiffKey::from(&"remove"),
                })
                .into_element()
        };

        rect()
            .width(Size::fill())
            .padding(Gaps::new(16.0, 18.0, 18.0, 18.0))
            .spacing(16.0)
            .child(
                label()
                    .width(Size::fill())
                    .text(login.display_host())
                    .font_size(18.0)
                    .font_weight(FontWeight::BOLD)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(theme.color(ThemeRole::Text)),
            )
            .maybe_child(alert_box)
            .child(row("Website address", value_text(login.origin.clone()).into_element()))
            .child(row(
                "Username",
                line(
                    value_text(if login.username.is_empty() {
                        "No username".to_string()
                    } else {
                        login.username.clone()
                    })
                    .into_element(),
                    username_button.into_element(),
                )
                .into_element(),
            ))
            .child(row(
                "Password",
                line(
                    value_text(shown_password).into_element(),
                    password_buttons.into_element(),
                )
                .into_element(),
            ))
            .child(
                label()
                    .width(Size::fill())
                    .text(format!(
                        "Created {}   ·   Last changed {}   ·   Last used {}",
                        format_date(login.time_created),
                        format_date(login.time_password_changed),
                        format_date(login.time_last_used)
                    ))
                    .font_size(11.5)
                    .color(secondary(&theme)),
            )
            .child(actions)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Adding a login, or changing one.
#[derive(Clone, PartialEq)]
struct LoginEditor {
    guid: Option<String>,
    origin: State<String>,
    username: State<String>,
    password: State<String>,
    /// With the saved login's GUID, or `None` when cancelled.
    on_done: EventHandler<Option<String>>,
    key: DiffKey,
}

impl KeyExt for LoginEditor {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for LoginEditor {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let error = use_state(String::new);
        let mut revealed = use_state(|| self.guid.is_none());
        let adding = self.guid.is_none();
        let (origin, username, password) = (self.origin, self.username, self.password);
        let guid = self.guid.clone();
        let done = self.on_done.clone();
        let save = move |_| {
            let mut error = error;
            let result = core.invoke(Command::LoginSave {
                guid: guid.clone(),
                origin: origin.peek().trim().to_string(),
                username: username.peek().trim().to_string(),
                password: password.peek().clone(),
            });
            match result {
                Ok(()) => {
                    let saved = guid.clone().or_else(|| {
                        let model = core.model().peek();
                        model
                            .logins
                            .iter()
                            .max_by_key(|l| l.time_created)
                            .map(|l| l.guid.clone())
                    });
                    done.call(saved);
                }
                Err(message) => error.set(message.to_string()),
            }
        };
        let cancel_guid = self.guid.clone();
        let cancel = self.on_done.clone();
        let titled = |title: &str, input: Element| {
            rect()
                .width(Size::fill())
                .spacing(4.0)
                .child(
                    label()
                        .text(title.to_string())
                        .font_size(11.5)
                        .font_weight(FontWeight::MEDIUM)
                        .color(secondary(&theme)),
                )
                .child(input)
        };
        rect()
            .width(Size::fill())
            .padding(Gaps::new(16.0, 18.0, 18.0, 18.0))
            .spacing(14.0)
            .child(
                label()
                    .text(if adding { "New login" } else { "Edit login" })
                    .font_size(18.0)
                    .font_weight(FontWeight::BOLD)
                    .color(theme.color(ThemeRole::Text)),
            )
            .child(titled(
                "Website address",
                field(TextField::new(origin), &theme)
                    .placeholder("https://www.example.com")
                    .auto_focus(adding)
                    .enabled(adding)
                    .width(Size::fill())
                    .into_element(),
            ))
            .child(titled(
                "Username",
                field(TextField::new(username), &theme)
                    .placeholder("(no username)")
                    .auto_focus(!adding)
                    .width(Size::fill())
                    .into_element(),
            ))
            .child(titled(
                "Password",
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .spacing(8.0)
                    .child(
                        field(TextField::new(password), &theme)
                            .masked(!*revealed.read())
                            .width(Size::flex(1.0))
                            .on_submit(save.clone()),
                    )
                    .child(SmallButton {
                        label: if *revealed.read() { "Hide" } else { "Show" }.to_string(),
                        icon: None,
                        primary: false,
                        on_press: EventHandler::new(move |_| {
                            let now = *revealed.peek();
                            revealed.set(!now);
                        }),
                        key: DiffKey::from(&"reveal"),
                    })
                    .into_element(),
            ))
            .maybe_child((!error.read().is_empty()).then(|| {
                label()
                    .width(Size::fill())
                    .text(error.read().clone())
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::Danger))
            }))
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .spacing(8.0)
                    .child(SmallButton {
                        label: "Cancel".to_string(),
                        icon: None,
                        primary: false,
                        on_press: EventHandler::new(move |_| cancel.call(cancel_guid.clone())),
                        key: DiffKey::from(&"cancel"),
                    })
                    .child(SmallButton {
                        label: "Save".to_string(),
                        icon: None,
                        primary: true,
                        on_press: EventHandler::new(move |_| save(String::new())),
                        key: DiffKey::from(&"save"),
                    }),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// A small button of the section: an optional icon and a label, the accent fill for the main action.
#[derive(Clone, PartialEq)]
pub(super) struct SmallButton {
    pub(super) label: String,
    pub(super) icon: Option<String>,
    pub(super) primary: bool,
    pub(super) on_press: EventHandler<()>,
    pub(super) key: DiffKey,
}

impl KeyExt for SmallButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SmallButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let press = use_liquid_press(true);
        let accent = theme.color(ThemeRole::Accent);
        let (bg, fg) = if self.primary {
            (
                fb.background(
                    accent,
                    mix_color(accent, theme.color(ThemeRole::Text), 0.14),
                    mix_color(accent, Color::BLACK, 0.12),
                ),
                theme.color(ThemeRole::TextOnAccent),
            )
        } else {
            (
                fb.background(
                    theme.rgba(ThemeRole::Text).with_alpha(0.08).to_color(),
                    theme.rgba(ThemeRole::Text).with_alpha(0.15).to_color(),
                    theme.rgba(ThemeRole::Text).with_alpha(0.22).to_color(),
                ),
                theme.color(ThemeRole::Text),
            )
        };
        let on_press = self.on_press.clone();
        press.attach(
            rect()
                .child(press.lift_in(Corners::Fixed(8.0), Gaps::new(5.0, 10.0, 5.0, 10.0)))
                .padding(Gaps::new(5.0, 10.0, 5.0, 10.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(bg)
                .direction(Direction::Horizontal)
                .cross_align(Alignment::Center)
                .spacing(5.0)
                .cursor(CursorIcon::Pointer)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.label.clone())
                .on_pointer_over(fb.on_pointer_over())
                .on_pointer_out(fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .maybe_child(
                    self.icon
                        .clone()
                        .map(|icon| Icon::new(icon).size(IconSize::Small).color(fg)),
                )
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(12.0)
                        .max_lines(1)
                        .font_weight(if self.primary {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .color(fg),
                ),
            Some(fb),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
