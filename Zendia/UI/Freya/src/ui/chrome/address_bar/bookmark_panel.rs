/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The bookmark panel the site panel's Bookmark button and Ctrl+D open under the site button: the old fork's
//! `#editBookmarkPanel` ("Add bookmark" / "Edit bookmark"), with a name, a location (dropdown and folder tree with
//! "New Folder") and the spaces the bookmark belongs to. Measured from `12-bookmark-click-dark.png` and the fork's
//! DOM: 469 px wide, a 100 px preview, a 301 px column of fields.

use crate::ui::chrome::address_bar::site_panel::compute_site_panel_origin;
use crate::ui::chrome::address_bar::state::use_address_bar_state;
use crate::ui::chrome::sidebar::state::favicon_badge_colors;
use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_glass_linger;
use crate::ui::kit::reveal::Reveal;
use crate::ui::kit::surface_glass;
use crate::ui::kit::{Icon, IconSize, KitCheckbox, PressWrap, SelectionPlate, use_surface_theme};
use crate::ui::liquid_glass::Corners;
use crate::ui::liquid_glass::appearance::use_glass_appearance;
use crate::ui::liquid_glass::motion::tokens as glass_motion;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, Rgba, ThemeRole};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{
    BOOKMARKS_MENU, BOOKMARKS_TOOLBAR, BookmarkFolder, BookmarkId, OTHER_BOOKMARKS, SpaceId,
};

const PANEL_WIDTH: f32 = 469.0;
const COLUMN_LEFT: f32 = 151.0;
const COLUMN_WIDTH: f32 = 301.0;
const FIELD_HEIGHT: f32 = 33.0;
const TREE_HEIGHT: f32 = 167.0;
const TREE_ROW_HEIGHT: f32 = 24.0;

/// The icon Firefox shows for a folder in the location menu and the tree.
fn folder_icon(id: u64) -> &'static str {
    match id {
        BOOKMARKS_TOOLBAR => "bookmarks-toolbar",
        BOOKMARKS_MENU => "bookmarks-menu",
        _ => "folder",
    }
}

/// Window-root overlay for the bookmark panel.
#[derive(Clone, PartialEq)]
pub struct BookmarkPanelOverlay;

impl Component for BookmarkPanelOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let state = use_address_bar_state();
        let current = *state.bookmark_panel.read();
        let mut open_seq = use_state(|| 0u64);
        let mut last = use_state(|| None::<(BookmarkId, bool)>);
        let mut ever_opened = use_state(|| current.is_some());
        let reduce_motion = crate::ui::liquid_glass::use_glass_appearance().reduce_motion;

        // The fields, loaded from the bookmark each time the panel opens on one.
        let mut name = use_state(String::new);
        let mut folder_id = use_state(|| BOOKMARKS_TOOLBAR);
        let mut spaces = use_state(Vec::<SpaceId>::new);
        let mut tree_open = use_state(|| false);
        let mut spaces_open = use_state(|| false);
        let mut location_menu_open = use_state(|| false);
        if *last.peek() != current {
            last.set(current);
            if let Some((id, _)) = current {
                if !*ever_opened.peek() {
                    ever_opened.set(true);
                }
                let model = core.model().peek();
                if let Some(bookmark) = model.bookmarks.iter().find(|b| b.id == id) {
                    name.set(bookmark.title.clone());
                    folder_id.set(bookmark.folder_id);
                    spaces.set(bookmark.spaces.clone());
                }
                tree_open.set(false);
                spaces_open.set(false);
                location_menu_open.set(false);
                let next = open_seq.peek().wrapping_add(1);
                open_seq.set(next);
            }
        }
        if current.is_none() && !*ever_opened.peek() {
            return rect().into_element();
        }

        let anchor = *state.site_panel_anchor.read();
        let height = 279.0
            + if *tree_open.read() {
                TREE_HEIGHT + 4.0 + 35.0 + 12.0
            } else {
                0.0
            }
            + if *spaces_open.read() { 14.0 } else { 0.0 };
        let root_size = *Platform::get().current_window().root_size.read();
        let window_size = (root_size.width.max(320.0), root_size.height.max(240.0));
        let origin = compute_site_panel_origin(anchor, (PANEL_WIDTH, height), window_size);
        let seq = *open_seq.read();

        // Closing without Cancel keeps the edits, as Firefox's `StarUI` does.
        let commit_core = core.clone();
        let commit = move |save: bool| {
            // Copy the value out: the `peek` borrow must end before the close below writes the same state.
            let open = *state.bookmark_panel.peek();
            if let Some((id, is_new)) = open {
                if save {
                    commit_core.invoke_or_log(Command::BookmarkUpdate {
                        bookmark_id: id,
                        title: name.peek().clone(),
                        folder_id: *folder_id.peek(),
                        spaces: spaces.peek().clone(),
                        url: None,
                    });
                    if is_new {
                        commit_core.invoke_or_log(Command::ToastShow {
                            message: "Saved to bookmarks".to_string(),
                            timeout_ms: None,
                            action_label: None,
                            action_command: None,
                        });
                    }
                }
                state.close_bookmark_panel();
            }
        };
        let commit_escape = commit.clone();
        let commit_backdrop = commit.clone();

        let card = current.map(|(id, is_new)| BookmarkPanelCard {
            bookmark_id: id,
            is_new,
            pops_in: reduce_motion,
            name,
            folder_id,
            spaces,
            tree_open,
            spaces_open,
            location_menu_open,
            on_save: EventHandler::new({
                let commit = commit.clone();
                move |_| commit(true)
            }),
            on_remove: EventHandler::new({
                let core = core.clone();
                move |_| {
                    core.invoke_or_log(Command::BookmarkRemove {
                        bookmark_id: id,
                        undoable: false,
                    });
                    state.close_bookmark_panel();
                }
            }),
        });

        // It morphs out of the site button and back (LiquidGlassMotion.md §6.5).
        crate::ui::kit::MorphPopup::new(
            current.is_some(),
            (anchor.x, anchor.y, anchor.width, anchor.height),
            origin,
            (PANEL_WIDTH, height),
        )
        .animate_on_mount(true)
        .on_escape(move |_| {
            if *location_menu_open.peek() {
                location_menu_open.set(false);
            } else {
                commit_escape(true);
            }
        })
        .on_dismiss(move |_| commit_backdrop(true))
        .maybe_content(card)
        .content_seq(seq)
        .into_element()
    }
}

#[derive(Clone, PartialEq)]
struct BookmarkPanelCard {
    bookmark_id: BookmarkId,
    is_new: bool,
    /// Whether its glass pops in when mounted; not when it lands from a morph out of its button.
    pops_in: bool,
    name: State<String>,
    folder_id: State<u64>,
    spaces: State<Vec<SpaceId>>,
    tree_open: State<bool>,
    spaces_open: State<bool>,
    location_menu_open: State<bool>,
    on_save: EventHandler<()>,
    on_remove: EventHandler<()>,
}

impl Component for BookmarkPanelCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let dark = theme.scheme == ResolvedScheme::Dark;
        let name = self.name;
        let mut folder_id = self.folder_id;
        let mut spaces = self.spaces;
        let mut tree_open = self.tree_open;
        let spaces_open = self.spaces_open;
        let mut location_menu_open = self.location_menu_open;
        let mut expanded_folders = use_state(|| vec![BOOKMARKS_TOOLBAR, BOOKMARKS_MENU, OTHER_BOOKMARKS]);

        // On glass: translucent fills that take the glass's colour, Zendia's accent for the primary button and the
        // chosen folder, rather than Firefox's solid greys and blue.
        let text = theme.color(ThemeRole::Text);
        let (field_bg, button_bg, border, tree_bg) = if dark {
            (
                Rgba::from_rgb_alpha(0, 0, 0, 0.2).to_color(),
                Rgba::from_rgb_alpha(255, 255, 255, 0.1).to_color(),
                Rgba::from_rgb_alpha(255, 255, 255, 0.11).to_color(),
                Rgba::from_rgb_alpha(0, 0, 0, 0.16).to_color(),
            )
        } else {
            (
                Rgba::from_rgb_alpha(255, 255, 255, 0.62).to_color(),
                Rgba::from_rgb_alpha(0, 0, 0, 0.07).to_color(),
                Rgba::from_rgb_alpha(0, 0, 0, 0.1).to_color(),
                Rgba::from_rgb_alpha(255, 255, 255, 0.5).to_color(),
            )
        };
        let accent = theme.color(ThemeRole::Accent);
        let (primary_bg, primary_text) = (accent, theme.color(ThemeRole::TextOnAccent));
        let lens_tint =
            crate::ui::liquid_glass::tokens::rgba(accent.r() as f32, accent.g() as f32, accent.b() as f32, 0.3);

        let (folders, all_spaces, favicon) = {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(SliceMask::LIBRARY | SliceMask::SPACES);
            // The bookmark's own icon when the set has it, otherwise one for its address (as the library does).
            let favicon = model
                .bookmarks
                .iter()
                .find(|b| b.id == self.bookmark_id)
                .map(|b| {
                    b.favicon
                        .clone()
                        .filter(|name| crate::ui::kit::icon_set::icon_entry(name).is_some())
                        .unwrap_or_else(|| zendia_browser_core::history::favicon_for_url(&b.url).to_string())
                })
                .unwrap_or_else(|| "globe".to_string());
            (model.bookmark_folders.clone(), model.spaces.clone(), favicon)
        };
        let folder_title = |id: u64| {
            folders
                .iter()
                .find(|f| f.id == id)
                .map(|f| f.title.clone())
                .unwrap_or_else(|| "Bookmarks Toolbar".to_string())
        };
        let current_folder = *folder_id.read();

        let field_label = |text_label: &str, color: Color| {
            label()
                .text(text_label.to_string())
                .font_size(13.333)
                .color(color)
                .max_lines(1)
        };
        // The expanders lift into glass when pressed and their chevrons spring round.
        let chevron_button = |open: bool, height: f32, mut toggle: State<bool>| {
            PressWrap::new(Corners::Fixed(8.0))
                .width(Size::px(32.0))
                .height(Size::px(height))
                .child(
                    rect()
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt(if open { "Collapse" } else { "Expand" })
                        .width(Size::fill())
                        .height(Size::fill())
                        .corner_radius(CornerRadius::new_all(8.0))
                        .background(button_bg)
                        .center()
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            let next = !*toggle.peek();
                            toggle.set(next);
                        })
                        .child(SpringChevron {
                            icon: "arrow-down",
                            angle: if open { 180.0 } else { 0.0 },
                        }),
                )
        };

        // Name.
        let name_field = Input::new(name)
            .auto_focus(true)
            .flat()
            .compact()
            .width(Size::px(COLUMN_WIDTH))
            .background(field_bg)
            .focus_background(field_bg)
            .border_fill(border)
            .focus_border_fill(theme.color(ThemeRole::Accent))
            .color(text)
            .padding(Gaps::new(8.0, 8.0, 8.0, 8.0))
            .corner_radius(CornerRadius::new_all(10.4))
            .on_submit({
                let save = self.on_save.clone();
                move |_| save.call(())
            });

        // Location: the dropdown and the tree's expander.
        let location_row = rect()
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .child(rect().width(Size::px(60.0)).child(field_label("Location", text)))
            .child(
                rect()
                    .width(Size::px(205.0))
                    .height(Size::px(FIELD_HEIGHT))
                    .padding(Gaps::new(0.0, 10.0, 0.0, 12.0))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(button_bg)
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        let next = !*location_menu_open.peek();
                        location_menu_open.set(next);
                    })
                    .child(
                        Icon::new(folder_icon(current_folder))
                            .size(IconSize::Regular)
                            .role(ThemeRole::Text),
                    )
                    .child(
                        rect().width(Size::flex(1.0)).child(
                            label()
                                .text(folder_title(current_folder))
                                .font_size(13.333)
                                .font_weight(FontWeight::BOLD)
                                .color(text)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        ),
                    )
                    .child(Icon::new("arrow-down").size(IconSize::Regular).role(ThemeRole::Text)),
            )
            .child(rect().width(Size::px(4.0)))
            .child(chevron_button(*tree_open.read(), FIELD_HEIGHT, tree_open));

        // Spaces: a summary of the chosen spaces, and the list's expander.
        let chosen = spaces.read().clone();
        let summary = if chosen.is_empty() {
            "-".to_string()
        } else {
            all_spaces
                .iter()
                .filter(|space| chosen.contains(&space.id))
                .map(|space| space.name.clone())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let spaces_row = rect()
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .child(rect().width(Size::px(67.0)).child(field_label("Spaces (W)", text)))
            .child(
                rect()
                    .width(Size::px(198.0))
                    .height(Size::px(36.0))
                    .padding(Gaps::new(0.0, 12.0, 0.0, 12.0))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(field_bg)
                    .main_align(Alignment::center())
                    .child(
                        label()
                            .text(summary)
                            .font_size(13.333)
                            .color(text)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    ),
            )
            .child(rect().width(Size::px(4.0)))
            .child(chevron_button(*spaces_open.read(), 36.0, spaces_open));

        let spaces_list = Reveal::new(*spaces_open.read()).child(
            rect()
                .width(Size::px(COLUMN_WIDTH))
                .padding(Gaps::new(4.0, 0.0, 0.0, 0.0))
                .child(
                    rect()
                        .width(Size::fill())
                        .min_height(Size::px(10.0))
                        .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
                        .corner_radius(CornerRadius::new_all(10.0))
                        .background(field_bg)
                        .spacing(2.0)
                        .children(all_spaces.iter().map(|space| {
                            let id = space.id;
                            KitCheckbox::new(chosen.contains(&id))
                                .label(space.name.clone())
                                .on_toggle(move |_| {
                                    let mut next = spaces.peek().clone();
                                    if let Some(pos) = next.iter().position(|s| *s == id) {
                                        next.remove(pos);
                                    } else {
                                        next.push(id);
                                    }
                                    spaces.set(next);
                                })
                                .key(id.0)
                                .into_element()
                        })),
                ),
        );

        // The folder tree and "New Folder".
        let tree = {
            let expanded = expanded_folders.read().clone();
            let mut rows: Vec<Element> = Vec::new();
            fn walk(
                folders: &[BookmarkFolder],
                parent: Option<u64>,
                depth: usize,
                expanded: &[u64],
                out: &mut Vec<(BookmarkFolder, usize, bool)>,
            ) {
                for folder in folders.iter().filter(|f| f.parent == parent) {
                    let has_children = folders.iter().any(|f| f.parent == Some(folder.id));
                    out.push((folder.clone(), depth, has_children));
                    if expanded.contains(&folder.id) {
                        walk(folders, Some(folder.id), depth + 1, expanded, out);
                    }
                }
            }
            let mut listed = Vec::new();
            walk(&folders, None, 0, &expanded, &mut listed);
            let selected_row = listed.iter().position(|(folder, _, _)| folder.id == current_folder);
            rows.push(
                SelectionPlate::new(
                    selected_row.map(|i| (i as f32 * TREE_ROW_HEIGHT, TREE_ROW_HEIGHT)),
                    Color::TRANSPARENT,
                )
                .glass(lens_tint)
                .corner_radius(6.0)
                .inset(3.0)
                .key("tree-lens")
                .into_element(),
            );
            for (folder, depth, has_children) in listed {
                let id = folder.id;
                let selected = id == current_folder;
                let is_open = expanded.contains(&id);
                rows.push(
                    rect()
                        .key(id)
                        .width(Size::fill())
                        .height(Size::px(TREE_ROW_HEIGHT))
                        .padding(Gaps::new(0.0, 4.0, 0.0, 4.0 + depth as f32 * 16.0))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(4.0)
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            folder_id.set(id);
                        })
                        .child(
                            rect()
                                .width(Size::px(16.0))
                                .height(Size::px(16.0))
                                .center()
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    let mut next = expanded_folders.peek().clone();
                                    if let Some(pos) = next.iter().position(|f| *f == id) {
                                        next.remove(pos);
                                    } else {
                                        next.push(id);
                                    }
                                    expanded_folders.set(next);
                                })
                                .maybe_child(has_children.then_some(SpringChevron {
                                    icon: "chevron-right",
                                    angle: if is_open { 90.0 } else { 0.0 },
                                })),
                        )
                        .child(Icon::new(folder_icon(id)).size(IconSize::Regular).role(ThemeRole::Text))
                        .child(
                            label()
                                .text(folder.title.clone())
                                .font_size(13.333)
                                .font_weight(if selected {
                                    FontWeight::SEMI_BOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .color(text)
                                .max_lines(1),
                        )
                        .into_element(),
                );
            }
            let new_folder_core = core.clone();
            rect()
                .spacing(4.0)
                .child(
                    rect()
                        .width(Size::px(COLUMN_WIDTH))
                        .height(Size::px(TREE_HEIGHT))
                        .corner_radius(CornerRadius::new_all(10.0))
                        .background(tree_bg)
                        .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border))
                        .overflow(Overflow::Clip)
                        .child(
                            ScrollView::new().width(Size::fill()).height(Size::fill()).child(
                                rect()
                                    .width(Size::fill())
                                    .padding(Gaps::new(3.0, 0.0, 3.0, 0.0))
                                    .children(rows),
                            ),
                        ),
                )
                .child(
                    PressWrap::new(Corners::Fixed(8.0))
                        .width(Size::px(102.0))
                        .height(Size::px(35.0))
                        .child(
                            rect()
                                .a11y_role(AccessibilityRole::Button)
                                .a11y_alt("New Folder")
                                .width(Size::fill())
                                .height(Size::fill())
                                .corner_radius(CornerRadius::new_all(8.0))
                                .background(button_bg)
                                .center()
                                .cursor(CursorIcon::Pointer)
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    let parent = *folder_id.peek();
                                    // The core numbers a new folder one past the highest id, so the view can select it before
                                    // the folder list's event arrives.
                                    let created = new_folder_core
                                        .model()
                                        .peek()
                                        .bookmark_folders
                                        .iter()
                                        .map(|f| f.id)
                                        .max()
                                        .unwrap_or(OTHER_BOOKMARKS)
                                        .max(OTHER_BOOKMARKS)
                                        + 1;
                                    if new_folder_core.invoke_or_log(Command::BookmarkFolderCreate {
                                        parent,
                                        title: "New Folder".to_string(),
                                    }) {
                                        let mut open = expanded_folders.peek().clone();
                                        if !open.contains(&parent) {
                                            open.push(parent);
                                            expanded_folders.set(open);
                                        }
                                        folder_id.set(created);
                                    }
                                })
                                .child(
                                    label()
                                        .text("New Folder")
                                        .font_size(13.333)
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(text),
                                ),
                        ),
                )
        };
        let tree = Reveal::new(*tree_open.read()).child(rect().padding(Gaps::new(4.0, 0.0, 0.0, 0.0)).child(tree));

        // Location dropdown: the three roots, then "Choose…", which opens the tree.
        let menu_open = *location_menu_open.read();
        let menu_mounted = use_glass_linger(menu_open);
        let mut menu_hover = use_state(|| None::<usize>);
        let hover_fill = button_bg;
        let location_menu = menu_mounted.then(|| {
            let item = |index: usize, id: Option<u64>, title: String| {
                rect()
                    .width(Size::fill())
                    .height(Size::px(25.0))
                    .on_pointer_over(move |_| menu_hover.set_if_modified(Some(index)))
                    .padding(Gaps::new(0.0, 12.0, 0.0, 8.0))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        if !*location_menu_open.peek() {
                            return;
                        }
                        location_menu_open.set(false);
                        match id {
                            Some(id) => folder_id.set(id),
                            None => tree_open.set(true),
                        }
                    })
                    .child(match id {
                        Some(id) => Icon::new(folder_icon(id))
                            .size(IconSize::Regular)
                            .role(ThemeRole::Text)
                            .into_element(),
                        None => rect().width(Size::px(16.0)).into_element(),
                    })
                    .child(label().text(title).font_size(13.333).color(text).max_lines(1))
            };
            // Under the location field. Absolute children start from the card's content box (after its 151 px left and
            // 17 px top padding), so the field's place in the panel is measured from there.
            rect()
                .position(Position::new_absolute().left(60.0).top(122.0 + FIELD_HEIGHT - 17.0))
                .layer(Layer::Relative(8))
                .child(
                    surface_glass(10.0).shown(menu_open).child(
                        rect()
                            .width(Size::px(205.0))
                            .padding(Gaps::new_all(5.0))
                            .on_pointer_out(move |_| menu_hover.set_if_modified(None))
                            .child(
                                SelectionPlate::new(
                                    (*menu_hover.read()).map(|i: usize| {
                                        // Rows of 25 px, the separator (8 px) before "Choose…".
                                        let top = i as f32 * 25.0 + if i == 3 { 8.0 } else { 0.0 };
                                        (top, 25.0)
                                    }),
                                    hover_fill,
                                )
                                .corner_radius(6.0)
                                .key("location-hover"),
                            )
                            .child(item(0, Some(BOOKMARKS_TOOLBAR), "Bookmarks Toolbar".to_string()))
                            .child(item(1, Some(BOOKMARKS_MENU), "Bookmarks Menu".to_string()))
                            .child(item(2, Some(OTHER_BOOKMARKS), "Other Bookmarks".to_string()))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .height(Size::px(8.0))
                                    .main_align(Alignment::center())
                                    .child(rect().width(Size::fill()).height(Size::px(1.0)).background(border)),
                            )
                            .child(item(3, None, "Choose\u{2026}".to_string())),
                    ),
                )
        });

        let on_save = self.on_save.clone();
        let on_remove = self.on_remove.clone();
        let footer_button = |text_label: &'static str, fill: Color, ink: Color, handler: EventHandler<()>| {
            PressWrap::new(Corners::Fixed(8.0)).child(
                rect()
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(text_label)
                    .height(Size::px(FIELD_HEIGHT))
                    .padding(Gaps::new(0.0, 14.0, 0.0, 14.0))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(fill)
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        handler.call(());
                    })
                    .child(
                        label()
                            .text(text_label)
                            .font_size(13.333)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(ink),
                    ),
            )
        };

        // The preview: the page's favicon on a tile, as the fork shows without a thumbnail.
        let preview = rect()
            // Absolute children start from the content box (after the 151 px left and 17 px top padding); the tile sits
            // 22 px from the panel's edges.
            .position(Position::new_absolute().left(22.0 - COLUMN_LEFT).top(22.0 - 17.0))
            .width(Size::px(100.0))
            .height(Size::px(100.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .background(button_bg)
            .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border))
            .center()
            .child({
                let (badge_bg, badge_fg) = favicon_badge_colors(Some(favicon.as_str()), &theme);
                rect()
                    .width(Size::px(48.0))
                    .height(Size::px(48.0))
                    .corner_radius(CornerRadius::new_all(13.0))
                    .background(badge_bg)
                    .center()
                    .child(crate::ui::kit::favicon_glyph(&favicon, IconSize::Display(28), badge_fg))
            });

        rect().layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL)).child(
            surface_glass(16.0).pops_in(self.pops_in).child(
                rect()
                    .a11y_role(AccessibilityRole::Dialog)
                    .a11y_alt(if self.is_new { "Add bookmark" } else { "Edit bookmark" })
                    .width(Size::px(PANEL_WIDTH))
                    .padding(Gaps::new(17.0, 17.0, 23.0, COLUMN_LEFT))
                    .spacing(0.0)
                    .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                    .child(preview)
                    .child(
                        label()
                            .text(if self.is_new { "Add bookmark" } else { "Edit bookmark" })
                            .font_size(13.333)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(text),
                    )
                    .child(rect().height(Size::px(11.0)))
                    .child(field_label("Name", text))
                    .child(rect().height(Size::px(4.0)))
                    .child(name_field)
                    .child(rect().height(Size::px(20.0)))
                    .child(location_row)
                    .child(rect().height(Size::px(10.0)))
                    .child(spaces_row)
                    .child(spaces_list)
                    .child(tree)
                    .child(rect().height(Size::px(23.0)))
                    .child(
                        rect()
                            .width(Size::px(COLUMN_WIDTH))
                            .direction(Direction::Horizontal)
                            .main_align(Alignment::End)
                            .spacing(7.0)
                            .child(if self.is_new {
                                footer_button("Cancel", button_bg, text, on_remove)
                            } else {
                                footer_button("Remove bookmark", button_bg, text, on_remove)
                            })
                            .child(footer_button("Save", primary_bg, primary_text, on_save)),
                    )
                    .maybe_child(location_menu),
            ),
        )
    }
}

/// A chevron that springs round to `angle` (degrees) instead of flipping at once.
#[derive(Clone, PartialEq)]
struct SpringChevron {
    icon: &'static str,
    angle: f32,
}

impl Component for SpringChevron {
    fn render(&self) -> impl IntoElement {
        let reduce_motion = use_glass_appearance().reduce_motion;
        let mut angle = use_spring_spec(self.angle, glass_motion::MORPH_OPEN);
        angle.spec(glass_motion::MORPH_OPEN.motion(reduce_motion));
        if angle.peek().target != self.angle {
            angle.set(self.angle, reduce_motion, None);
        }
        rect()
            .rotate(angle.value())
            .child(Icon::new(self.icon).size(IconSize::Regular).role(ThemeRole::Text))
    }
}
