/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The list under a focused login field (the old Zendia's login autocomplete popup): the saved logins for the site,
//! "Use a Securely Generated Password" in new-password fields, and Manage Passwords. The arrow keys move through it
//! while the field keeps the keys; Enter uses the chosen row, Escape closes it.

use crate::ui::core_view::use_core;
use crate::ui::kit::{
    Icon, IconSize, PopupPresence, SelectionPlate, compute_variable_window, scroll_item_into_view, surface_glass,
    use_interactive_feedback, use_surface_theme,
};
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;
use std::rc::Rc;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::TabId;
use zendia_browser_core::passwords::{DropdownFooter, LoginDropdown, LoginDropdownEntry};

const WIDTH: f32 = 300.0;
const ROW_HEIGHT: f32 = 44.0;
const FOOTER_HEIGHT: f32 = 34.0;
const MAX_POPUP_HEIGHT: f32 = 360.0;
const VIEWPORT_MARGIN: f32 = 6.0;
const LIST_GAP: f32 = 2.0;
const OUTER_PADDING: f32 = 6.0;
const FOOTER_DIVIDER_GAP: f32 = 5.0;
const OVERSCAN_PX: f32 = 160.0;

#[derive(Clone, Debug, PartialEq)]
struct DropdownLayout {
    offsets: Vec<(f32, f32)>,
    prefix_tops: Vec<f32>,
    entries_content_height: f32,
    footer_block_height: f32,
    top: f32,
    popup_height: f32,
    entries_viewport_height: f32,
    needs_scroll: bool,
}

fn compute_dropdown_layout(
    entry_heights: &[f32],
    has_footer: bool,
    anchor_top: f32,
    anchor_height: f32,
    viewport_height: f32,
) -> DropdownLayout {
    let mut offsets = Vec::with_capacity(entry_heights.len());
    let mut prefix_tops = Vec::with_capacity(entry_heights.len() + 1);
    prefix_tops.push(0.0);
    let mut at = 0.0f32;
    for (idx, &h) in entry_heights.iter().enumerate() {
        offsets.push((at, h));
        let step = if idx + 1 < entry_heights.len() { h + LIST_GAP } else { h };
        at += step;
        prefix_tops.push(at);
    }
    let entries_content_height = at;
    let footer_block_height = if has_footer { FOOTER_HEIGHT } else { 0.0 };
    let divider_chrome = |scrolls: bool| {
        if has_footer && scrolls {
            FOOTER_DIVIDER_GAP
        } else if has_footer && !entry_heights.is_empty() {
            LIST_GAP
        } else {
            0.0
        }
    };

    let natural_no_scroll = entries_content_height + divider_chrome(false) + footer_block_height + OUTER_PADDING * 2.0;

    let below = anchor_top + anchor_height + 2.0;
    let space_below = (viewport_height - VIEWPORT_MARGIN - below).max(0.0);
    let space_above = (anchor_top - 2.0 - VIEWPORT_MARGIN).max(0.0);
    let open_below = natural_no_scroll <= space_below || space_below >= space_above;
    let available = (if open_below { space_below } else { space_above }).min(MAX_POPUP_HEIGHT);
    let max_popup = (viewport_height - VIEWPORT_MARGIN * 2.0).max(0.0).min(available);

    let needs_scroll = natural_no_scroll > max_popup && !entry_heights.is_empty();
    let chrome_height = OUTER_PADDING * 2.0 + divider_chrome(needs_scroll) + footer_block_height;
    let entries_viewport_height = if needs_scroll {
        (max_popup - chrome_height).max(0.0).min(entries_content_height)
    } else {
        entries_content_height
    };
    let popup_height = (entries_viewport_height + chrome_height)
        .min(viewport_height - VIEWPORT_MARGIN * 2.0)
        .max(0.0);
    let raw_top = if open_below {
        below
    } else {
        anchor_top - popup_height - 2.0
    };
    let max_top = (viewport_height - VIEWPORT_MARGIN - popup_height).max(VIEWPORT_MARGIN);
    let top = raw_top.clamp(VIEWPORT_MARGIN, max_top);

    DropdownLayout {
        offsets,
        prefix_tops,
        entries_content_height,
        footer_block_height,
        top,
        popup_height,
        entries_viewport_height,
        needs_scroll,
    }
}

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
        let theme = use_surface_theme();
        let mut scroll = use_scroll_controller(ScrollConfig::default);
        let mut last_selected = use_state(|| None::<usize>);
        let mut last_open_key = use_state(|| None::<(TabId, u64)>);

        let (current, zoom) = {
            use crate::ui::core_view::SliceMask;
            let overlay_model = core.read_slices(SliceMask::OVERLAYS);
            let current = overlay_model.login_dropdown.clone().filter(|d| d.tab_id == self.tab_id);
            if current.is_none() {
                (None, 1.0)
            } else {
                drop(overlay_model);
                let zoom = core.read_slices(SliceMask::PAGE).zoom_for_tab(self.tab_id);
                (current, zoom)
            }
        };
        let shown = crate::ui::kit::use_last_some(&current);
        let Some(dropdown) = shown else {
            if last_open_key.peek().is_some() {
                last_open_key.set(None);
                last_selected.set(None);
                scroll.scroll_to_y(0);
            }
            return rect().into_element();
        };
        let open = current.is_some();
        let open_key = open.then_some((dropdown.tab_id, dropdown.seq));
        if *last_open_key.peek() != open_key {
            last_open_key.set(open_key);
            last_selected.set(None);
            scroll.scroll_to_y(0);
        }

        let (x, y, _, h) = dropdown.anchor;
        let z = |v: i32| v as f32 * zoom;
        let has_footer = dropdown.footer != DropdownFooter::None;
        let entry_heights: Vec<f32> = dropdown.entries.iter().map(row_height).collect();
        let (vw, vh) = self.viewport;
        let layout = compute_dropdown_layout(&entry_heights, has_footer, z(y), z(h), vh);
        let left = z(x).min(vw - WIDTH - VIEWPORT_MARGIN).max(VIEWPORT_MARGIN);

        if open && *last_selected.peek() != dropdown.selected {
            last_selected.set(dropdown.selected);
            if let Some(sel) = dropdown.selected
                && let Some(&(entry_top, entry_h)) = layout.offsets.get(sel)
                && layout.needs_scroll
            {
                scroll_item_into_view(
                    &mut scroll,
                    entry_top,
                    entry_h,
                    layout.entries_viewport_height,
                    layout.entries_content_height,
                );
            }
        }

        let lens_tint = match theme.scheme {
            ResolvedScheme::Dark => crate::ui::liquid_glass::tokens::rgba(255.0, 255.0, 255.0, 0.13),
            ResolvedScheme::Light => crate::ui::liquid_glass::tokens::rgba(0.0, 0.0, 0.0, 0.1),
        };
        let selected_entry = dropdown.selected.filter(|&i| i < dropdown.entries.len());
        let selected_footer = has_footer && dropdown.selected == Some(dropdown.entries.len());

        let entries_list = (!dropdown.entries.is_empty()).then(|| {
            let entries = Rc::new(dropdown.entries.clone());
            let prefix_tops = Rc::new(layout.prefix_tops.clone());
            let selected_rect = selected_entry.and_then(|idx| layout.offsets.get(idx).copied());
            ScrollView::new_controlled(scroll)
                .width(Size::fill())
                .height(Size::px(layout.entries_viewport_height))
                .show_scrollbar(layout.needs_scroll)
                .child(DropdownEntriesList {
                    entries,
                    prefix_tops,
                    scroll,
                    viewport_height: layout.entries_viewport_height,
                    selected_rect,
                    lens_tint,
                    footer: dropdown.footer,
                    key: DiffKey::from(&"login-dropdown-entries"),
                })
        });

        let footer_divider = (has_footer && !dropdown.entries.is_empty()).then(|| {
            if layout.needs_scroll {
                rect()
                    .width(Size::fill())
                    .height(Size::px(FOOTER_DIVIDER_GAP))
                    .main_align(Alignment::center())
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::px(1.0))
                            .background(theme.rgba(ThemeRole::Text).with_alpha(0.1).to_color()),
                    )
                    .into_element()
            } else {
                rect().width(Size::fill()).height(Size::px(LIST_GAP)).into_element()
            }
        });

        let footer_row = has_footer.then(|| {
            let manage_core = core.clone();
            let manage_index = dropdown.entries.len();
            let footer_bg = if selected_footer {
                theme.rgba(ThemeRole::Text).with_alpha(0.1).to_color()
            } else {
                Color::TRANSPARENT
            };
            rect()
                .width(Size::fill())
                .corner_radius(CornerRadius::new_all(8.0))
                .background(footer_bg)
                .child(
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
                )
        });

        rect()
            .position(Position::new_absolute().left(left).top(layout.top))
            .layer(Layer::Relative(9))
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_mouse_up(|e: Event<MouseEventData>| e.stop_propagation())
            .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
            .child(
                PopupPresence::inline(open).child(
                    surface_glass(12.0).child(
                        rect()
                            .width(Size::px(WIDTH))
                            .padding(Gaps::new_all(OUTER_PADDING))
                            .a11y_role(AccessibilityRole::ListBox)
                            .maybe_child(entries_list)
                            .maybe_child(footer_divider)
                            .maybe_child(footer_row),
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
            .on_pointer_down(fb.on_pointer_down())
            .on_global_pointer_up(fb.on_pointer_up())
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

#[derive(Clone, PartialEq)]
struct DropdownEntriesList {
    entries: Rc<Vec<LoginDropdownEntry>>,
    prefix_tops: Rc<Vec<f32>>,
    scroll: ScrollController,
    viewport_height: f32,
    selected_rect: Option<(f32, f32)>,
    lens_tint: crate::ui::liquid_glass::Rgba,
    footer: DropdownFooter,
    key: DiffKey,
}

impl KeyExt for DropdownEntriesList {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for DropdownEntriesList {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let (_, scroll_y): (i32, i32) = self.scroll.into();
        let win = compute_variable_window(&self.prefix_tops, scroll_y, self.viewport_height, OVERSCAN_PX);
        let len = self.entries.len();

        let mut rows = rect().width(Size::fill());
        for index in win.range {
            let entry = &self.entries[index];
            let slot_h = row_height(entry) + if index + 1 < len { LIST_GAP } else { 0.0 };
            let pick_core = core.clone();
            rows = rows.child(
                rect().key(index).width(Size::fill()).height(Size::px(slot_h)).child(
                    DropdownRow {
                        entry: Some(entry.clone()),
                        footer: self.footer,
                        on_pick: EventHandler::new(move |_| {
                            pick_core.invoke_or_log(Command::LoginDropdownPick { index: Some(index) });
                        }),
                        key: DiffKey::None,
                    }
                    .key(index),
                ),
            );
        }

        rect()
            .width(Size::fill())
            .height(Size::px(win.total_height))
            .child(
                SelectionPlate::new(self.selected_rect, Color::TRANSPARENT)
                    .glass(self.lens_tint)
                    .corner_radius(8.0)
                    .key("login-dropdown-lens"),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .maybe_child(
                        (win.top_spacer > 0.0).then(|| rect().width(Size::fill()).height(Size::px(win.top_spacer))),
                    )
                    .child(rows)
                    .maybe_child(
                        (win.bottom_spacer > 0.0)
                            .then(|| rect().width(Size::fill()).height(Size::px(win.bottom_spacer))),
                    ),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_list_does_not_scroll() {
        let heights = [ROW_HEIGHT; 3];
        let layout = compute_dropdown_layout(&heights, true, 120.0, 40.0, 800.0);
        assert!(!layout.needs_scroll);
        assert!((layout.entries_viewport_height - layout.entries_content_height).abs() < 1e-2);
        assert!(layout.popup_height < MAX_POPUP_HEIGHT);
        assert!((layout.top - 162.0).abs() < 1e-2);
    }

    #[test]
    fn large_list_enables_scroll_and_clamps_to_max_height() {
        let heights = [ROW_HEIGHT; 25];
        let layout = compute_dropdown_layout(&heights, true, 100.0, 40.0, 900.0);
        assert!(layout.needs_scroll);
        assert!(layout.popup_height <= MAX_POPUP_HEIGHT + 1e-2);
        assert!(layout.entries_viewport_height < layout.entries_content_height);
        assert!(layout.entries_viewport_height > 200.0);
        assert_eq!(layout.prefix_tops.len(), heights.len() + 1);
        assert!((*layout.prefix_tops.last().unwrap() - layout.entries_content_height).abs() < 1e-2);
    }

    #[test]
    fn near_bottom_anchor_flips_popup_above() {
        let heights = [ROW_HEIGHT; 12];
        let layout = compute_dropdown_layout(&heights, true, 700.0, 40.0, 800.0);
        assert!(layout.needs_scroll);
        assert!(layout.top < 700.0);
        assert!(layout.top >= VIEWPORT_MARGIN);
        assert!(layout.top + layout.popup_height <= 700.0 - 2.0 + 1e-2);
    }

    #[test]
    fn cramped_viewport_keeps_popup_inside_margins() {
        let heights = [ROW_HEIGHT; 20];
        let layout = compute_dropdown_layout(&heights, true, 100.0, 40.0, 220.0);
        assert!(layout.needs_scroll);
        assert!(layout.top >= VIEWPORT_MARGIN);
        assert!(layout.top + layout.popup_height <= 220.0 - VIEWPORT_MARGIN + 1e-2);
    }
}
