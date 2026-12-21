/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The library's Bookmarks section: Zendia's bookmark manager, on liquid glass (Documentation/Bookmarks.md).
//!
//! The folder tree sits on the left: a lens of glass glides to the folder shown, and a second, tinted lens follows a
//! dragged bookmark from folder to folder. On the right are the folder's bookmarks (or a search through every folder),
//! rows that lift into glass when pressed and glide to their new places when the list changes. A bookmark dragged
//! out of the list becomes a piece of glass that follows the pointer on glass's tracking spring, leans with its speed
//! and shrinks as it's about to drop into a folder; between rows a drop line glides with the pointer. Editing opens a
//! glass popover that grows out of where it was asked for.
//!
//! What it shows is the core's (`zendia_browser_core::bookmarks`); what it changes goes through `bookmark.*`
//! commands.

use crate::ui::chrome::menus::{OpenContextMenu, try_use_menu_state};
use crate::ui::chrome::sidebar::state::favicon_badge_colors;
use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_glass_linger;
use crate::ui::kit::list_nav::scroll_item_into_view;
use crate::ui::kit::text_field::TextField;
use crate::ui::kit::{
    DEFAULT_OVERSCAN_PX, Icon, IconSize, KitChip, PopupContent, PopupPresence, PressWrap, SelectionPlate,
    compute_fixed_window, surface_glass,
};
use crate::ui::library::nav::{LibraryCursorRing, LibraryNavLayout, LibraryNavRow, use_library_nav};
use crate::ui::library::search::{LibraryFilterChip, LibraryFilterGroup, LibrarySearchBar};
use crate::ui::library::try_use_library_state;
use crate::ui::liquid_glass::Corners;
use crate::ui::liquid_glass::appearance::use_glass_appearance;
use crate::ui::liquid_glass::motion::tokens as glass_motion;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use std::collections::HashMap;
use std::rc::Rc;
use zendia_browser_core::bookmarks::{
    BookmarkFolderRow, BookmarkSort, bookmarks_in_view, build_bookmark_context_menu,
    build_bookmark_folder_context_menu, display_title, folder_icon, folder_rows,
};
use zendia_browser_core::commands::Command;
use zendia_browser_core::history::{favicon_for_url, format_display_url};
use zendia_browser_core::library::LibrarySection;
use zendia_browser_core::model::{BOOKMARKS_TOOLBAR, Bookmark, BookmarkId, OTHER_BOOKMARKS, SpaceId};

/// Width of this section's body next to the rail: the folder tree and the list.
pub const WIDTH: f32 = 600.0;
/// The folder tree's column.
const TREE_WIDTH: f32 = 212.0;
/// A folder row, and the step from one to the next.
const FOLDER_HEIGHT: f32 = 32.0;
const FOLDER_PITCH: f32 = FOLDER_HEIGHT + 2.0;
/// A bookmark row, and the step from one to the next (rows touch, so the pointer is always over one).
const ROW_HEIGHT: f32 = 52.0;
const ROW_PITCH: f32 = ROW_HEIGHT + 2.0;
/// Indent per folder level.
const INDENT: f32 = 14.0;
/// How far a pressed row moves before it's dragged.
const DRAG_SLOP: f32 = glass_motion::DRAG_SLOP;
/// The dragged bookmark's glass.
const GHOST_WIDTH: f32 = 248.0;
const GHOST_HEIGHT: f32 = 46.0;
/// The editor popover.
const EDITOR_WIDTH: f32 = 364.0;
const EDITOR_HEIGHT: f32 = 468.0;

/// Where a dragged bookmark would land.
#[derive(Clone, Copy, Debug, PartialEq)]
enum DropTarget {
    /// Into a folder of the tree, at its end.
    Folder(u64),
    /// Before the list's row `index` (`index == len` is after the last one).
    Before(usize),
}

/// A bookmark being pressed (`active: false`) or dragged.
#[derive(Clone, Debug, PartialEq)]
struct BookmarkDrag {
    id: BookmarkId,
    title: String,
    url: String,
    folder_id: u64,
    start: (f32, f32),
    /// Where the pointer took hold of the row, px from the ghost's top-left.
    grab: (f32, f32),
    active: bool,
}

/// What the editor is open on, and where it was asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
struct EditorRequest {
    id: BookmarkId,
    at: (f32, f32),
    seq: u64,
}

fn subtle_fill(scheme: ResolvedScheme, strength: f32) -> Color {
    match scheme {
        ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.09 * strength).to_color(),
        ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.07 * strength).to_color(),
    }
}

/// The theme's accent as glass's tint.
fn accent_tint(color: Color, alpha: f32) -> crate::ui::liquid_glass::Rgba {
    crate::ui::liquid_glass::tokens::rgba(color.r() as f32, color.g() as f32, color.b() as f32, alpha)
}

#[derive(Clone, PartialEq)]
pub struct BookmarksSection;

impl Component for BookmarksSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let library = try_use_library_state();
        let menu_state = try_use_menu_state();
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let page_ctx = try_consume_context::<crate::ui::page::surface_store::PageSurfaceContext>();
        use_drop({
            let drag_ctx = drag_ctx.clone();
            move || {
                if let Some(ref dnd) = drag_ctx {
                    dnd.register_bookmarks_panel(None);
                }
            }
        });

        let fallback_folder = use_state(|| BOOKMARKS_TOOLBAR);
        let mut folder_state = library.map(|lib| lib.bookmarks_folder).unwrap_or(fallback_folder);
        let query = use_state(String::new);
        let mut sort = use_state(BookmarkSort::default);
        let mut space_filter = use_state(|| None::<SpaceId>);
        let filters_open = use_state(|| false);
        let mut scroll_controller = use_scroll_controller(ScrollConfig::default);
        let folder_scroll_controller = use_scroll_controller(ScrollConfig::default);
        let mut viewport_height = use_state(|| 480.0f32);
        let mut folder_viewport_height = use_state(|| 480.0f32);
        let mut last_scrolled_cursor = use_state(|| None::<String>);
        let accel_held = use_state(|| false);

        let mut drag = use_state(|| None::<BookmarkDrag>);
        let mut drop_target = use_state(|| None::<DropTarget>);
        let mut pointer = use_state(|| (0.0f32, 0.0f32));
        let mut suppress_press = use_state(|| false);
        let mut tree_area = use_state(|| (0.0f32, 0.0f32, 0.0f32, 0.0f32));
        let mut list_area = use_state(|| (0.0f32, 0.0f32, 0.0f32, 0.0f32));
        // Where the first folder row and the first bookmark row are, in window px (they scroll with their lists).
        let folder_rows_top = use_state(|| 0.0f32);
        let list_rows_top = use_state(|| 0.0f32);
        let mut renaming = use_state(|| None::<u64>);
        let rename_text = use_state(String::new);
        let mut editor = use_state(|| None::<EditorRequest>);
        let editor_seq = use_state(|| 0u64);

        let (bookmarks, folders, spaces) = {
            let model = core.model().read();
            (
                model.bookmarks.clone(),
                model.bookmark_folders.clone(),
                model.spaces.clone(),
            )
        };
        let tree = folder_rows(&folders, &bookmarks);
        // The folder shown may have been removed (here, or by Undo of something else): fall back to the toolbar.
        let mut current_folder = *folder_state.read();
        if !tree.iter().any(|row| row.id == current_folder) {
            current_folder = BOOKMARKS_TOOLBAR;
            folder_state.set_if_modified(BOOKMARKS_TOOLBAR);
        }
        let current_query = query.read().clone();
        let searching = !current_query.trim().is_empty();
        let current_sort = *sort.read();
        let current_space = *space_filter.read();
        let listed = bookmarks_in_view(&bookmarks, current_folder, &current_query, current_sort, current_space);
        // Dragging changes the order only where the order is the user's own.
        let can_reorder = !searching && current_sort == BookmarkSort::Manual;

        let filter_groups = {
            let mut space_chips = vec![LibraryFilterChip::new("all", "All spaces", current_space.is_none())];
            space_chips.extend(spaces.iter().map(|space| {
                LibraryFilterChip::new(
                    space.id.0.to_string(),
                    space.name.clone(),
                    current_space == Some(space.id),
                )
            }));
            vec![
                LibraryFilterGroup::new(
                    "sort",
                    "Sort by",
                    BookmarkSort::ALL
                        .into_iter()
                        .map(|opt| LibraryFilterChip::new(opt.id(), opt.label(), current_sort == opt))
                        .collect(),
                ),
                LibraryFilterGroup::new("space", "Show bookmarks of", space_chips),
            ]
        };
        let active_filters = usize::from(current_sort != BookmarkSort::Manual) + usize::from(current_space.is_some());

        // The keyboard layer walks the listed bookmarks.
        let nav_rows: Vec<LibraryNavRow> = listed
            .iter()
            .map(|b| {
                LibraryNavRow::new(
                    format!("bookmark:{}", b.id.0),
                    Some(Command::BookmarkOpen {
                        bookmark_id: b.id,
                        new_tab: true,
                        in_background: false,
                    }),
                )
            })
            .collect();
        let active_nav_rows = if *filters_open.read() {
            LibrarySearchBar::filter_nav_rows(&filter_groups)
        } else {
            nav_rows
        };
        let cursor_key = use_library_nav(LibrarySection::Bookmarks, LibraryNavLayout::List, active_nav_rows);
        let content_height = listed.len() as f32 * ROW_PITCH + 12.0;
        if !*filters_open.read() && *last_scrolled_cursor.peek() != cursor_key {
            last_scrolled_cursor.set(cursor_key.clone());
            if let Some(index) = cursor_key
                .as_deref()
                .and_then(|key| listed.iter().position(|b| format!("bookmark:{}", b.id.0) == key))
            {
                let vh = *viewport_height.peek();
                scroll_item_into_view(
                    &mut scroll_controller,
                    index as f32 * ROW_PITCH,
                    ROW_PITCH,
                    vh,
                    content_height,
                );
            }
        }

        let force_search_ring = library.is_some_and(|lib| *lib.force_search_focus_ring.read());
        let search_bar = LibrarySearchBar::new("Search Bookmarks…", query)
            .filter_title("Sort and Filter…")
            .filter_groups(filter_groups)
            .filters_open(filters_open)
            .active_filter_count(active_filters)
            .auto_focus(!*filters_open.read())
            .force_focused_ring(force_search_ring)
            .on_toggle_filter(move |(group_id, option_id): (String, String)| match group_id.as_str() {
                "sort" => {
                    if let Some(chosen) = BookmarkSort::from_id(&option_id) {
                        sort.set_if_modified(chosen);
                    }
                }
                "space" => {
                    let chosen = option_id.parse::<u64>().ok().map(SpaceId);
                    space_filter.set_if_modified(chosen);
                }
                _ => {}
            });

        // ---- The folder tree. ----
        let selected_index = tree.iter().position(|row| row.id == current_folder);
        let drop_folder = match *drop_target.read() {
            Some(DropTarget::Folder(id)) => tree.iter().position(|row| row.id == id),
            _ => None,
        };
        let dragging = drag.read().as_ref().is_some_and(|d| d.active);
        let accent = theme.color(ThemeRole::Accent);
        let lens_tint = match theme.scheme {
            ResolvedScheme::Dark => crate::ui::liquid_glass::tokens::rgba(255.0, 255.0, 255.0, 0.13),
            ResolvedScheme::Light => crate::ui::liquid_glass::tokens::rgba(0.0, 0.0, 0.0, 0.1),
        };
        let folder_box = FolderVirtualList {
            tree: Rc::new(tree.clone()),
            scroll: folder_scroll_controller,
            viewport_height: *folder_viewport_height.read(),
            current_folder,
            selected_index,
            drop_folder,
            dragging,
            renaming,
            rename_text,
            folder_state,
            menu_state,
            lens_tint,
            accent_tint: accent_tint(accent, 0.34),
            folder_rows_top,
        };

        let new_folder_core = core.clone();
        let new_folder_button = PressWrap::new(Corners::Fixed(10.0)).width(Size::fill()).child(
            rect()
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt("New Folder")
                .width(Size::fill())
                .height(Size::px(34.0))
                .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                .corner_radius(CornerRadius::new_all(10.0))
                .background(subtle_fill(theme.scheme, 1.0))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| {
                    // Inside the folder shown. The core numbers a new folder one past the highest id, so the view can
                    // show it and start naming it before the folder list's event arrives.
                    let parent = *folder_state.peek();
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
                        let mut text = rename_text;
                        text.set("New Folder".to_string());
                        folder_state.set(created);
                        renaming.set(Some(created));
                    }
                })
                .child(Icon::new("new-folder").size(IconSize::Regular).role(ThemeRole::Text))
                .child(
                    label()
                        .text("New Folder")
                        .font_size(13.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(theme.color(ThemeRole::Text)),
                ),
        );

        let tree_column = rect()
            .width(Size::px(TREE_WIDTH))
            .height(Size::fill())
            .on_sized(move |e: Event<SizedEventData>| {
                let area = (e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height());
                if *tree_area.peek() != area {
                    tree_area.set(area);
                }
            })
            .content(Content::Flex)
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(4.0, 16.0, 8.0, 16.0))
                    .child(
                        label()
                            .text("Folders")
                            .font_size(12.0)
                            .font_weight(FontWeight::BOLD)
                            .color(theme.color(ThemeRole::Text))
                            .opacity(0.6),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .on_sized(move |e: Event<SizedEventData>| {
                        let h = e.area.height();
                        if (*folder_viewport_height.peek() - h).abs() > 1.0 {
                            folder_viewport_height.set(h);
                        }
                    })
                    .child(
                        ScrollView::new_controlled(folder_scroll_controller)
                            .width(Size::fill())
                            .height(Size::fill())
                            .child(folder_box),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(6.0, 8.0, 12.0, 8.0))
                    .child(new_folder_button),
            );

        // ---- The list. ----
        let folder_title = tree
            .iter()
            .find(|row| row.id == current_folder)
            .map(|row| row.title.clone())
            .unwrap_or_default();
        let heading = if searching {
            "Results in every folder".to_string()
        } else {
            folder_title.clone()
        };
        let count_text = match listed.len() {
            0 => String::new(),
            1 => "1 bookmark".to_string(),
            n => format!("{n} bookmarks"),
        };
        let import_core = core.clone();
        let list_header = rect()
            .width(Size::fill())
            .padding(Gaps::new(2.0, 16.0, 8.0, 16.0))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .content(Content::Flex)
            .spacing(10.0)
            .child(
                rect().width(Size::flex(1.0)).child(
                    label()
                        .text(heading)
                        .font_size(15.0)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .color(theme.color(ThemeRole::Text)),
                ),
            )
            .child(
                label()
                    .text(count_text)
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::Text))
                    .opacity(0.55),
            )
            .child(KitChip::new("Import…").icon("import").on_press(move |_| {
                import_core.invoke_or_log(Command::ImportOpen { source_key: None });
            }));

        let dragged_id = drag.read().as_ref().filter(|d| d.active).map(|d| d.id);
        let drop_line = match *drop_target.read() {
            Some(DropTarget::Before(index)) if can_reorder => Some((index as f32 * ROW_PITCH - 2.5, 3.0)),
            _ => None,
        };
        let list_body: Element = if listed.is_empty() {
            EmptyState {
                searching,
                has_any: !bookmarks.is_empty(),
            }
            .into_element()
        } else {
            let folder_names: Rc<HashMap<u64, String>> = Rc::new(if searching {
                tree.iter().map(|row| (row.id, row.title.clone())).collect()
            } else {
                HashMap::new()
            });
            BookmarkVirtualList {
                bookmarks: Rc::new(listed.clone()),
                scroll: scroll_controller,
                viewport_height: *viewport_height.read(),
                cursor_key,
                searching,
                folder_names,
                dragged_id,
                drop_line,
                accent,
                accel_held,
                drag,
                suppress_press,
                editor,
                editor_seq,
                pointer,
                list_rows_top,
            }
            .into_element()
        };

        let list_column = rect()
            .width(Size::flex(1.0))
            .height(Size::fill())
            .on_sized(move |e: Event<SizedEventData>| {
                let area = (e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height());
                if *list_area.peek() != area {
                    list_area.set(area);
                }
            })
            .content(Content::Flex)
            .child(list_header)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .on_sized(move |e: Event<SizedEventData>| {
                        let h = e.area.height();
                        if (*viewport_height.peek() - h).abs() > 1.0 {
                            viewport_height.set(h);
                        }
                        if let Some(lib) = library
                            && h > 1.0
                        {
                            lib.nav.set_visible_rows((h / ROW_PITCH).floor() as usize);
                        }
                    })
                    .child(
                        ScrollView::new_controlled(scroll_controller)
                            .width(Size::fill())
                            .height(Size::fill())
                            .child(list_body),
                    ),
            );

        let divider = rect()
            .width(Size::px(1.0))
            .height(Size::fill())
            .margin(Gaps::new(4.0, 0.0, 16.0, 0.0))
            .background(subtle_fill(theme.scheme, 1.0));

        // ---- Dragging. ----
        let ghost_target = match *drop_target.read() {
            Some(DropTarget::Folder(id)) => tree.iter().find(|row| row.id == id).map(|row| row.title.clone()),
            _ => None,
        };
        let ghost = BookmarkDragGhost {
            drag: drag.read().clone().filter(|d| d.active),
            pointer: *pointer.read(),
            into_folder: ghost_target,
        };

        let drop_core = core.clone();
        let promote_core = core.clone();
        let listed_ids: Vec<BookmarkId> = listed.iter().map(|b| b.id).collect();
        let move_listed_ids = listed_ids.clone();
        let folder_ids: Vec<u64> = tree.iter().map(|row| row.id).collect();
        let editor_open = *editor.read();

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .content(Content::Flex)
            .on_sized({
                let drag_ctx = drag_ctx.clone();
                move |e: Event<SizedEventData>| {
                    if let Some(ref dnd) = drag_ctx {
                        dnd.register_bookmarks_panel(Some(crate::ui::dnd::RectBounds::from_area(e.area)));
                    }
                }
            })
            .cursor(if dragging {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Default
            })
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if e.modifiers.intersects(Modifiers::CONTROL | Modifiers::META) {
                    let mut held = accel_held;
                    held.set_if_modified(true);
                }
                if e.key == Key::Named(NamedKey::Escape) && drag.peek().as_ref().is_some_and(|d| d.active) {
                    drag.set(None);
                    drop_target.set(None);
                }
            })
            .on_global_key_up(move |e: Event<KeyboardEventData>| {
                if !e.modifiers.intersects(Modifiers::CONTROL | Modifiers::META) {
                    let mut held = accel_held;
                    held.set_if_modified(false);
                }
            })
            .on_global_pointer_move({
                let drag_ctx = drag_ctx.clone();
                let drag_page = page_ctx.clone();
                move |e: Event<PointerEventData>| {
                    let listed_ids = &move_listed_ids;
                    let at = e.global_location();
                    let at = (at.x as f32, at.y as f32);
                    pointer.set(at);
                    let pending = drag.peek().clone();
                    if let Some(mut pending) = pending {
                        if !pending.active {
                            let (dx, dy) = (at.0 - pending.start.0, at.1 - pending.start.1);
                            if dx * dx + dy * dy > DRAG_SLOP * DRAG_SLOP {
                                pending.active = true;
                                suppress_press.set(true);
                                drag.set(Some(pending));
                            }
                        } else {
                            // Dragging outside the Bookmarks panel promotes the bookmark into Zendia's unified
                            // cross-boundary drag session (sidebar, address bar, split view, or external OS apps).
                            if let Some(ref dnd) = drag_ctx
                                && !dnd.is_inside_bookmarks_panel(at.0, at.1)
                                && !pending.url.trim().is_empty()
                            {
                                drag.set(None);
                                drop_target.set(None);
                                let wid = promote_core.window_id();
                                dnd.start_internal_drag(
                                    wid,
                                    zendia_browser_core::dnd::DragPayload::Bookmark {
                                        bookmark_id: pending.id,
                                        url: pending.url,
                                        title: pending.title,
                                    },
                                    at.0,
                                    at.1,
                                    &promote_core,
                                    drag_page.as_ref(),
                                );
                                return;
                            }
                            // Where it would land, from the pointer and the rows' fixed pitches: a folder of the tree, a
                            // gap between bookmarks of the list (only where the order is the user's), or nowhere.
                            let inside = |(x, y, w, h): (f32, f32, f32, f32)| {
                                at.0 >= x && at.0 <= x + w && at.1 >= y && at.1 <= y + h
                            };
                            let target = if inside(*tree_area.peek()) {
                                let offset = at.1 - *folder_rows_top.peek();
                                let index = (offset / FOLDER_PITCH).floor();
                                (offset >= 0.0
                                    && (index as usize) < folder_ids.len()
                                    && offset - index * FOLDER_PITCH <= FOLDER_HEIGHT)
                                    .then(|| DropTarget::Folder(folder_ids[index as usize]))
                            } else if can_reorder && inside(*list_area.peek()) && !listed_ids.is_empty() {
                                let offset = (at.1 - *list_rows_top.peek()).max(0.0);
                                let slot = (offset / ROW_PITCH + 0.5).floor() as usize;
                                Some(DropTarget::Before(slot.min(listed_ids.len())))
                            } else {
                                None
                            };
                            if *drop_target.peek() != target {
                                drop_target.set(target);
                            }
                        }
                    }
                }
            })
            .on_global_pointer_up(move |_| {
                let finished = drag.peek().clone();
                let target = *drop_target.peek();
                if finished.is_none() && *suppress_press.peek() {
                    spawn(async move {
                        timer(std::time::Duration::from_millis(60)).await;
                        suppress_press.set_if_modified(false);
                    });
                }
                if let Some(finished) = finished {
                    drag.set(None);
                    if finished.active {
                        // The release ends the drag rather than clicking the row under it; once that row has had its
                        // press, clicks count again.
                        spawn(async move {
                            timer(std::time::Duration::from_millis(60)).await;
                            suppress_press.set_if_modified(false);
                        });
                        match target {
                            Some(DropTarget::Folder(folder_id)) if folder_id != finished.folder_id => {
                                drop_core.invoke_or_log(Command::BookmarkMove {
                                    bookmark_id: finished.id,
                                    folder_id,
                                    before: None,
                                });
                            }
                            Some(DropTarget::Before(index)) => {
                                // Before the row at `index`, skipping the dragged one itself.
                                let before = listed_ids[index.min(listed_ids.len())..]
                                    .iter()
                                    .copied()
                                    .find(|id| *id != finished.id);
                                let from = listed_ids.iter().position(|id| *id == finished.id);
                                let unchanged = from.is_some_and(|from| index == from || index == from + 1);
                                if !unchanged {
                                    drop_core.invoke_or_log(Command::BookmarkMove {
                                        bookmark_id: finished.id,
                                        folder_id: finished.folder_id,
                                        before,
                                    });
                                }
                            }
                            _ => {}
                        }
                    }
                }
                if target.is_some() {
                    drop_target.set(None);
                }
            })
            .child(search_bar)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .direction(Direction::Horizontal)
                    .child(tree_column)
                    .child(divider)
                    .child(list_column),
            )
            .child(ghost)
            .child(BookmarkEditor {
                request: editor_open,
                on_close: EventHandler::new(move |_| editor.set(None)),
            })
    }
}

/// The section's empty states: an empty folder says how bookmarks get there; a search that found nothing says so.
#[derive(Clone, PartialEq)]
struct EmptyState {
    searching: bool,
    has_any: bool,
}

impl Component for EmptyState {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let (title, hint) = if self.searching {
            (
                "No bookmarks match",
                "Search looks through the names and addresses in every folder.",
            )
        } else if self.has_any {
            (
                "Nothing in this folder yet",
                "Drag bookmarks here from another folder, or press Ctrl+D on a page.",
            )
        } else {
            (
                "No bookmarks yet",
                "Press Ctrl+D on a page, or the bookmark button in its site panel, to keep it here.",
            )
        };
        rect()
            .width(Size::fill())
            .padding(Gaps::new(48.0, 28.0, 28.0, 28.0))
            .cross_align(Alignment::center())
            .spacing(10.0)
            // Empty states are duotone (IconGuide.md, section 3).
            .child(
                Icon::new(if self.searching { "search" } else { "bookmark" })
                    .size(IconSize::Display(48))
                    .duotone(true)
                    .role(ThemeRole::Text),
            )
            .child(
                label()
                    .text(title)
                    .font_size(14.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(theme.color(ThemeRole::Text)),
            )
            .child(
                label()
                    .width(Size::fill())
                    .text(hint)
                    .font_size(12.5)
                    .text_align(TextAlign::Center)
                    .color(theme.color(ThemeRole::Text))
                    .opacity(0.6),
            )
    }
}

#[derive(Clone, PartialEq)]
struct FolderVirtualList {
    tree: Rc<Vec<BookmarkFolderRow>>,
    scroll: ScrollController,
    viewport_height: f32,
    current_folder: u64,
    selected_index: Option<usize>,
    drop_folder: Option<usize>,
    dragging: bool,
    renaming: State<Option<u64>>,
    rename_text: State<String>,
    folder_state: State<u64>,
    menu_state: Option<crate::ui::chrome::menus::state::MenuViewState>,
    lens_tint: crate::ui::liquid_glass::Rgba,
    accent_tint: crate::ui::liquid_glass::Rgba,
    folder_rows_top: State<f32>,
}

impl Component for FolderVirtualList {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let (_, scroll_y): (i32, i32) = self.scroll.into();
        let gap = FOLDER_PITCH - FOLDER_HEIGHT;
        let win = compute_fixed_window(
            self.tree.len(),
            FOLDER_HEIGHT,
            gap,
            scroll_y,
            self.viewport_height,
            DEFAULT_OVERSCAN_PX,
        );
        let mut slice = rect().width(Size::fill()).spacing(gap);
        for index in win.range {
            let row = &self.tree[index];
            let id = row.id;
            let mut folder_state = self.folder_state;
            let mut renaming = self.renaming;
            let rename_text = self.rename_text;
            let menu_state = self.menu_state;
            let row_clone = row.clone();
            let title_clone = row.title.clone();
            let finish_core = core.clone();
            slice = slice.child(FolderRowView {
                row: row.clone(),
                index,
                selected: id == self.current_folder,
                drop_hover: self.drop_folder == Some(index),
                dragging: self.dragging,
                renaming: *renaming.read() == Some(id),
                rename_text,
                on_select: EventHandler::new(move |_| {
                    folder_state.set_if_modified(id);
                }),
                on_start_rename: EventHandler::new(move |_| {
                    let mut rename_text = rename_text;
                    rename_text.set(title_clone.clone());
                    renaming.set(Some(id));
                }),
                on_finish_rename: EventHandler::new(move |commit: bool| {
                    if commit {
                        let title = rename_text.peek().trim().to_string();
                        if !title.is_empty() {
                            finish_core.invoke_or_log(Command::BookmarkFolderRename { folder_id: id, title });
                        }
                    }
                    renaming.set(None);
                }),
                on_menu: EventHandler::new(move |at: (f32, f32)| {
                    if let Some(ms) = menu_state {
                        ms.open_context_menu(OpenContextMenu {
                            position: at,
                            items: build_bookmark_folder_context_menu(&row_clone),
                            tab_id: None,
                            open_submenu: None,
                        });
                    }
                }),
                key: DiffKey::from(&format!("bookmark-folder:{id}")),
            });
        }
        let mut folder_rows_top = self.folder_rows_top;
        rect()
            .width(Size::fill())
            .padding(Gaps::new(0.0, 8.0, 8.0, 8.0))
            .child(
                SelectionPlate::new(
                    self.selected_index.map(|i| (i as f32 * FOLDER_PITCH, FOLDER_HEIGHT)),
                    Color::TRANSPARENT,
                )
                .glass(self.lens_tint)
                .corner_radius(10.0)
                .key("folder-lens"),
            )
            .child(
                SelectionPlate::new(
                    self.drop_folder.map(|i| (i as f32 * FOLDER_PITCH, FOLDER_HEIGHT)),
                    Color::TRANSPARENT,
                )
                .glass(self.accent_tint)
                .corner_radius(10.0)
                .key("folder-drop-lens"),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .on_sized(move |e: Event<SizedEventData>| {
                        let top = e.area.min_y();
                        if (*folder_rows_top.peek() - top).abs() > 0.5 {
                            folder_rows_top.set(top);
                        }
                    })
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
                    })),
            )
    }
}

#[derive(Clone, PartialEq)]
struct BookmarkVirtualList {
    bookmarks: Rc<Vec<Bookmark>>,
    scroll: ScrollController,
    viewport_height: f32,
    cursor_key: Option<String>,
    searching: bool,
    folder_names: Rc<HashMap<u64, String>>,
    dragged_id: Option<BookmarkId>,
    drop_line: Option<(f32, f32)>,
    accent: Color,
    accel_held: State<bool>,
    drag: State<Option<BookmarkDrag>>,
    suppress_press: State<bool>,
    editor: State<Option<EditorRequest>>,
    editor_seq: State<u64>,
    pointer: State<(f32, f32)>,
    list_rows_top: State<f32>,
}

impl Component for BookmarkVirtualList {
    fn render(&self) -> impl IntoElement {
        let (_, scroll_y): (i32, i32) = self.scroll.into();
        let gap = ROW_PITCH - ROW_HEIGHT;
        let win = compute_fixed_window(
            self.bookmarks.len(),
            ROW_HEIGHT,
            gap,
            scroll_y,
            self.viewport_height,
            DEFAULT_OVERSCAN_PX,
        );
        let mut slice = rect().width(Size::fill()).spacing(gap);
        for index in win.range {
            let bookmark = &self.bookmarks[index];
            let row_key = format!("bookmark:{}", bookmark.id.0);
            let focused = self.cursor_key.as_deref() == Some(row_key.as_str());
            let folder_name = self
                .searching
                .then(|| self.folder_names.get(&bookmark.folder_id).cloned())
                .flatten();
            let mut suppress_press = self.suppress_press;
            let mut drag = self.drag;
            let mut editor = self.editor;
            let mut editor_seq = self.editor_seq;
            let pointer = self.pointer;
            let id = bookmark.id;
            let bm_for_drag = bookmark.clone();
            slice = slice.child(BookmarkRowView {
                bookmark: bookmark.clone(),
                index,
                focused,
                folder_name,
                lifted_away: self.dragged_id == Some(id),
                accel_held: self.accel_held,
                on_press_down: EventHandler::new(move |(global, local): ((f32, f32), (f32, f32))| {
                    suppress_press.set_if_modified(false);
                    drag.set(Some(BookmarkDrag {
                        id: bm_for_drag.id,
                        title: display_title(&bm_for_drag),
                        url: bm_for_drag.url.clone(),
                        folder_id: bm_for_drag.folder_id,
                        start: global,
                        grab: (local.0.clamp(12.0, 40.0), local.1.clamp(8.0, GHOST_HEIGHT - 8.0)),
                        active: false,
                    }));
                }),
                suppress_press,
                on_edit: EventHandler::new(move |_| {
                    let seq = editor_seq.peek().wrapping_add(1);
                    editor_seq.set(seq);
                    editor.set(Some(EditorRequest {
                        id,
                        at: *pointer.peek(),
                        seq,
                    }));
                }),
                key: DiffKey::from(&row_key),
            });
        }
        let mut list_rows_top = self.list_rows_top;
        rect()
            .width(Size::fill())
            .padding(Gaps::new(0.0, 10.0, 12.0, 10.0))
            .on_sized(move |e: Event<SizedEventData>| {
                let top = e.area.min_y();
                if (*list_rows_top.peek() - top).abs() > 0.5 {
                    list_rows_top.set(top);
                }
            })
            .child(
                SelectionPlate::new(self.drop_line, self.accent)
                    .corner_radius(2.0)
                    .inset(8.0)
                    .key("drop-line"),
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

/// One folder of the tree.
#[derive(Clone, PartialEq)]
struct FolderRowView {
    row: BookmarkFolderRow,
    index: usize,
    selected: bool,
    drop_hover: bool,
    dragging: bool,
    renaming: bool,
    rename_text: State<String>,
    on_select: EventHandler<()>,
    on_start_rename: EventHandler<()>,
    on_finish_rename: EventHandler<bool>,
    on_menu: EventHandler<(f32, f32)>,
    key: DiffKey,
}

impl Component for FolderRowView {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let core = use_core();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let mut hovered = use_state(|| false);
        let mut last_press = use_state(|| None::<std::time::Instant>);

        // Folders glide to their new places when the tree changes (glass's MOVE spring).
        let target = self.index as f32 * FOLDER_PITCH;
        let mut y = use_spring_spec(target, glass_motion::MOVE);
        y.spec(glass_motion::MOVE.motion(reduce_motion));
        if y.peek().target != target {
            y.set(target, reduce_motion, None);
        }
        let offset = y.value() - target;

        let row = &self.row;
        let id = row.id;
        let is_hovered = *hovered.read();
        let dragging = self.dragging;
        let fill = if is_hovered && !self.selected && !dragging {
            subtle_fill(theme.scheme, 0.8)
        } else {
            Color::TRANSPARENT
        };
        let text = theme.color(ThemeRole::Text);
        let padding = Gaps::new(0.0, 6.0, 0.0, 8.0 + row.depth as f32 * INDENT);

        let trailing: Element = if is_hovered && !row.is_root && !self.renaming && !dragging {
            let rename = self.on_start_rename.clone();
            let remove_core = core.clone();
            rect()
                .direction(Direction::Horizontal)
                .spacing(2.0)
                .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                .child(small_action(
                    "edit",
                    "Rename folder",
                    EventHandler::new(move |_| rename.call(())),
                ))
                .child(small_action(
                    "delete",
                    "Remove folder",
                    EventHandler::new(move |_| {
                        remove_core.invoke_or_log(Command::BookmarkFolderRemove { folder_id: id });
                    }),
                ))
                .into_element()
        } else if row.count > 0 {
            label()
                .text(row.count.to_string())
                .font_size(11.5)
                .color(text)
                .opacity(if self.selected { 0.75 } else { 0.5 })
                .into_element()
        } else {
            rect().into_element()
        };

        let title: Element = if self.renaming {
            let finish_enter = self.on_finish_rename.clone();
            let finish_escape = self.on_finish_rename.clone();
            let finish_submit = self.on_finish_rename.clone();
            rect()
                .width(Size::flex(1.0))
                .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                .on_press(|e: Event<PressEventData>| e.stop_propagation())
                .child(
                    TextField::new(self.rename_text)
                        .auto_focus(true)
                        .select_all_on_open(true)
                        .placeholder("Folder name")
                        .width(Size::fill())
                        .background(subtle_fill(theme.scheme, 1.0))
                        .focus_background(subtle_fill(theme.scheme, 1.0))
                        .border(Color::TRANSPARENT, 0.0)
                        .focus_border(theme.color(ThemeRole::Accent), 1.5)
                        .color(text)
                        .padding(Gaps::new(4.0, 6.0, 4.0, 6.0))
                        .corner_radius(CornerRadius::new_all(7.0))
                        .on_pre_key_down(move |e: Event<KeyboardEventData>| {
                            e.stop_propagation();
                            match &e.key {
                                Key::Named(NamedKey::Escape) => {
                                    e.prevent_default();
                                    finish_escape.call(false);
                                    false
                                }
                                Key::Named(NamedKey::Enter) => {
                                    e.prevent_default();
                                    finish_enter.call(true);
                                    false
                                }
                                _ => true,
                            }
                        })
                        .on_submit(move |_| finish_submit.call(true)),
                )
                .into_element()
        } else {
            rect()
                .width(Size::flex(1.0))
                .child(
                    label()
                        .text(row.title.clone())
                        .font_size(13.0)
                        .font_weight(if self.selected {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .color(text),
                )
                .into_element()
        };

        let on_select = self.on_select.clone();
        let on_start_rename = self.on_start_rename.clone();
        let on_menu = self.on_menu.clone();
        let is_root = row.is_root;
        let renaming = self.renaming;
        let selected = self.selected;
        PressWrap::new(Corners::Fixed(10.0))
            .width(Size::fill())
            .height(Size::px(FOLDER_HEIGHT))
            .child(
                rect()
                    .a11y_role(AccessibilityRole::TreeItem)
                    .a11y_alt(row.title.clone())
                    .width(Size::fill())
                    .height(Size::fill())
                    .offset_y(offset)
                    .padding(padding)
                    .corner_radius(CornerRadius::new_all(10.0))
                    .background(fill)
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(move |_| hovered.set_if_modified(true))
                    .on_pointer_out(move |_| hovered.set_if_modified(false))
                    .on_mouse_down(move |e: Event<MouseEventData>| {
                        if e.button == Some(MouseButton::Right) {
                            e.stop_propagation();
                            on_menu.call((e.global_location.x as f32, e.global_location.y as f32));
                        }
                    })
                    .on_press(move |_| {
                        if renaming {
                            return;
                        }
                        // A second press on the folder shown names it.
                        let now = std::time::Instant::now();
                        let again = last_press
                            .peek()
                            .is_some_and(|then| now.duration_since(then).as_millis() < 450);
                        last_press.set(Some(now));
                        if again && selected && !is_root {
                            on_start_rename.call(());
                        } else {
                            on_select.call(());
                        }
                    })
                    .child(Icon::new(folder_icon(id)).size(IconSize::Regular).role(ThemeRole::Text))
                    .child(title)
                    .child(trailing),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// A 24px icon button for a row's hover actions.
fn small_action(icon: &'static str, alt: &'static str, on_press: EventHandler<()>) -> Element {
    PressWrap::new(Corners::Fixed(7.0))
        .width(Size::px(24.0))
        .height(Size::px(24.0))
        .child(
            rect()
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(alt)
                .width(Size::fill())
                .height(Size::fill())
                .corner_radius(CornerRadius::new_all(7.0))
                .center()
                .cursor(CursorIcon::Pointer)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .child(Icon::new(icon).size(IconSize::Regular).role(ThemeRole::Text)),
        )
        .into_element()
}

/// One bookmark of the list.
#[derive(Clone, PartialEq)]
struct BookmarkRowView {
    bookmark: Bookmark,
    index: usize,
    focused: bool,
    /// The folder it's in, shown while searching.
    folder_name: Option<String>,
    /// It is being dragged: its glass is carried by the pointer, so the row stays as a faint place-holder.
    lifted_away: bool,
    accel_held: State<bool>,
    on_press_down: EventHandler<((f32, f32), (f32, f32))>,
    suppress_press: State<bool>,
    on_edit: EventHandler<()>,
    key: DiffKey,
}

impl Component for BookmarkRowView {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let menu_state = try_use_menu_state();
        let library = try_use_library_state();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let mut hovered = use_state(|| false);
        let dragging_any = self.suppress_press;

        // Rows glide to their new places when the list changes: a reorder, a drop, a removal, a search narrowing.
        let target = self.index as f32 * ROW_PITCH;
        let mut y = use_spring_spec(target, glass_motion::MOVE);
        y.spec(glass_motion::MOVE.motion(reduce_motion));
        if y.peek().target != target {
            y.set(target, reduce_motion, None);
        }
        let offset = y.value() - target;

        let bookmark = &self.bookmark;
        let id = bookmark.id;
        let is_hovered = *hovered.read() && !*dragging_any.read();
        let text = theme.color(ThemeRole::Text);
        let fill = if is_hovered && !self.focused {
            subtle_fill(theme.scheme, 1.0)
        } else {
            Color::TRANSPARENT
        };

        let icon_name = bookmark
            .favicon
            .as_deref()
            .filter(|name| crate::ui::kit::icon_set::icon_entry(name).is_some())
            .unwrap_or_else(|| favicon_for_url(&bookmark.url));
        let (badge_bg, badge_fg) = favicon_badge_colors(Some(icon_name), &theme);
        let favicon_tile = rect()
            .width(Size::px(28.0))
            .height(Size::px(28.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .background(badge_bg)
            .center()
            .child(crate::ui::kit::favicon_glyph(icon_name, IconSize::Regular, badge_fg));

        let title = display_title(bookmark);
        let address = format_display_url(&bookmark.url);
        let subtitle = match &self.folder_name {
            Some(folder) => format!("{address} · {folder}"),
            None => address,
        };

        let actions = is_hovered.then(|| {
            let on_edit = self.on_edit.clone();
            let remove_core = core.clone();
            rect()
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(4.0)
                // Pressing a button doesn't start dragging the row.
                .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .child(row_action(
                    "edit",
                    "Edit bookmark",
                    subtle_fill(theme.scheme, 1.1),
                    on_edit,
                ))
                .child(row_action(
                    "delete",
                    "Remove bookmark",
                    subtle_fill(theme.scheme, 1.1),
                    EventHandler::new(move |_| {
                        remove_core.invoke_or_log(Command::BookmarkRemove {
                            bookmark_id: id,
                            undoable: true,
                        });
                    }),
                ))
        });

        let on_press_down = self.on_press_down.clone();
        let mut suppress_press = self.suppress_press;
        let accel_held = self.accel_held;
        let row_key = format!("bookmark:{}", id.0);
        let menu_key = row_key.clone();
        let bookmark_for_menu = bookmark.clone();
        let open_core = core.clone();
        let middle_core = core.clone();
        let row = PressWrap::new(Corners::Fixed(14.0)).width(Size::fill()).child(
            rect()
                .a11y_role(AccessibilityRole::ListItem)
                .a11y_alt(title.clone())
                .width(Size::fill())
                .height(Size::px(ROW_HEIGHT))
                .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                .corner_radius(CornerRadius::new_all(14.0))
                .background(fill)
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(12.0)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(move |_| hovered.set_if_modified(true))
                .on_pointer_out(move |_| hovered.set_if_modified(false))
                .on_mouse_down(move |e: Event<MouseEventData>| match e.button {
                    Some(MouseButton::Left) => {
                        on_press_down.call((
                            (e.global_location.x as f32, e.global_location.y as f32),
                            (e.element_location.x as f32, e.element_location.y as f32),
                        ));
                    }
                    Some(MouseButton::Right) => {
                        e.stop_propagation();
                        if let Some(lib) = library {
                            let mut cursor = lib.nav.cursor;
                            cursor.set_if_modified(Some(menu_key.clone()));
                        }
                        if let Some(ms) = menu_state {
                            ms.open_context_menu(OpenContextMenu {
                                position: (e.global_location.x as f32, e.global_location.y as f32),
                                items: build_bookmark_context_menu(&bookmark_for_menu),
                                tab_id: None,
                                open_submenu: None,
                            });
                        }
                    }
                    Some(MouseButton::Middle) => {
                        e.stop_propagation();
                        middle_core.invoke_or_log(Command::BookmarkOpen {
                            bookmark_id: id,
                            new_tab: true,
                            in_background: true,
                        });
                    }
                    _ => {}
                })
                .on_press(move |_| {
                    // The release of a drag is not a click.
                    if *suppress_press.peek() {
                        suppress_press.set(false);
                        return;
                    }
                    open_core.invoke_or_log(Command::BookmarkOpen {
                        bookmark_id: id,
                        new_tab: true,
                        in_background: *accel_held.peek(),
                    });
                })
                .child(favicon_tile)
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .overflow(Overflow::Clip)
                        .spacing(2.0)
                        .child(
                            label()
                                .text(title)
                                .font_size(13.5)
                                .font_weight(FontWeight::MEDIUM)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(text),
                        )
                        .child(
                            label()
                                .text(subtitle)
                                .font_size(11.5)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(text)
                                .opacity(0.6),
                        ),
                )
                .maybe_child(actions),
        );

        rect()
            .width(Size::fill())
            .height(Size::px(ROW_PITCH))
            .padding(Gaps::new(1.0, 0.0, 1.0, 0.0))
            .offset_y(offset)
            .opacity(if self.lifted_away { 0.3 } else { 1.0 })
            .child(
                LibraryCursorRing::new(self.focused, row)
                    .corner_radius(14.0)
                    .row_key(row_key),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

fn row_action(icon: &'static str, alt: &'static str, fill: Color, on_press: EventHandler<()>) -> Element {
    PressWrap::new(Corners::Fixed(8.0))
        .width(Size::px(28.0))
        .height(Size::px(28.0))
        .child(
            rect()
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(alt)
                .width(Size::fill())
                .height(Size::fill())
                .corner_radius(CornerRadius::new_all(8.0))
                .background(fill)
                .center()
                .cursor(CursorIcon::Pointer)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .child(Icon::new(icon).size(IconSize::Regular).role(ThemeRole::Text)),
        )
        .into_element()
}

/// The dragged bookmark as a piece of glass under the pointer. It follows on glass's tracking spring, leans with its
/// sideways speed and stretches with its vertical speed, and shrinks while it's over a folder it would drop into;
/// let go, it dematerializes where it is.
#[derive(Clone, PartialEq)]
struct BookmarkDragGhost {
    drag: Option<BookmarkDrag>,
    pointer: (f32, f32),
    /// The folder it would drop into.
    into_folder: Option<String>,
}

impl Component for BookmarkDragGhost {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let open = self.drag.is_some();
        let mounted = use_glass_linger(open);
        let mut last = use_state(|| None::<BookmarkDrag>);
        if let Some(drag) = &self.drag
            && last.peek().as_ref() != Some(drag)
        {
            last.set(Some(drag.clone()));
        }

        let mut x = use_spring_spec(self.pointer.0, glass_motion::TRACK);
        let mut y = use_spring_spec(self.pointer.1, glass_motion::TRACK);
        let mut scale = use_spring_spec(1.0, glass_motion::PRESS);
        let mut was_open = use_state(|| false);
        x.spec(glass_motion::TRACK.motion(reduce_motion));
        y.spec(glass_motion::TRACK.motion(reduce_motion));
        if !reduce_motion {
            y.jelly(Some(glass_motion::JELLY), 1.0);
        }
        if open {
            // It appears where the row was taken hold of, then follows.
            let appearing = !*was_open.peek();
            if x.peek().target != self.pointer.0 || appearing {
                x.set(self.pointer.0, appearing || reduce_motion, None);
            }
            if y.peek().target != self.pointer.1 || appearing {
                y.set(self.pointer.1, appearing || reduce_motion, None);
            }
            let aim = if self.into_folder.is_some() { 0.86 } else { 1.04 };
            if scale.peek().target != aim {
                scale.set(aim, reduce_motion, None);
            }
        }
        if *was_open.peek() != open {
            was_open.set(open);
        }

        let Some(drag) = last.read().clone() else {
            return rect().into_element();
        };
        if !mounted {
            return rect().into_element();
        }

        let lean = if reduce_motion {
            0.0
        } else {
            (x.velocity() / 260.0).clamp(-7.0, 7.0)
        };
        let stretch = y.stretch().clamp(-0.15, 0.25);
        let s = scale.value();
        let text = theme.color(ThemeRole::Text);
        let icon_name = favicon_for_url(&drag.url);
        let (badge_bg, badge_fg) = favicon_badge_colors(Some(icon_name), &theme);
        let subtitle = match &self.into_folder {
            Some(folder) => format!("Move to {folder}"),
            None => format_display_url(&drag.url),
        };

        rect()
            .position(
                Position::new_global()
                    .left(x.value() - drag.grab.0)
                    .top(y.value() - drag.grab.1),
            )
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .interactive(Interactive::No)
            .rotate(lean)
            .scale((s * (1.0 - stretch * 0.5), s * (1.0 + stretch)))
            .child(
                surface_glass(GHOST_HEIGHT / 2.0).shown(open).child(
                    rect()
                        .width(Size::px(GHOST_WIDTH))
                        .height(Size::px(GHOST_HEIGHT))
                        .padding(Gaps::new(0.0, 16.0, 0.0, 9.0))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .child(
                            rect()
                                .width(Size::px(28.0))
                                .height(Size::px(28.0))
                                .corner_radius(CornerRadius::new_all(14.0))
                                .background(badge_bg)
                                .center()
                                .child(crate::ui::kit::favicon_glyph(icon_name, IconSize::Regular, badge_fg)),
                        )
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .spacing(1.0)
                                .child(
                                    label()
                                        .text(drag.title.clone())
                                        .font_size(13.0)
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis)
                                        .color(text),
                                )
                                .child(
                                    label()
                                        .text(subtitle)
                                        .font_size(11.0)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis)
                                        .color(text)
                                        .opacity(0.65),
                                ),
                        ),
                ),
            )
            .into_element()
    }
}

/// The editor: a glass popover that grows out of the Edit button, with the bookmark's name, address, folder and
/// spaces. Save (or Enter) keeps the changes; Cancel, Escape and a click outside drop them.
#[derive(Clone, PartialEq)]
struct BookmarkEditor {
    request: Option<EditorRequest>,
    on_close: EventHandler<()>,
}

impl Component for BookmarkEditor {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let name = use_state(String::new);
        let address = use_state(String::new);
        let folder = use_state(|| BOOKMARKS_TOOLBAR);
        let spaces = use_state(Vec::<SpaceId>::new);
        let mut loaded = use_state(|| None::<u64>);
        // The card's height as laid out, to keep it inside the window (it grows with the spaces row).
        let mut card_height = use_state(|| EDITOR_HEIGHT);

        let request = self.request;
        if let Some(request) = request
            && *loaded.peek() != Some(request.seq)
        {
            loaded.set(Some(request.seq));
            if let Some(bookmark) = core.model().peek().bookmarks.iter().find(|b| b.id == request.id) {
                let (mut name, mut address, mut folder, mut spaces) = (name, address, folder, spaces);
                name.set(bookmark.title.clone());
                address.set(bookmark.url.clone());
                folder.set(bookmark.folder_id);
                spaces.set(bookmark.spaces.clone());
            }
        }

        let root_size = *Platform::get().current_window().root_size.read();
        let window = (root_size.width.max(320.0), root_size.height.max(240.0));
        let at = request.map(|r| r.at).unwrap_or((0.0, 0.0));
        let origin = crate::ui::kit::popup_presence::clamp_popup_origin(
            (at.0 - EDITOR_WIDTH + 24.0, at.1 + 14.0),
            (EDITOR_WIDTH, *card_height.read()),
            window,
            12.0,
        );
        let seq = request.map(|r| r.seq).unwrap_or(0);

        let on_close = self.on_close.clone();
        let save_core = core.clone();
        let save = {
            let on_close = on_close.clone();
            move || {
                if let Some(request) = request {
                    let title = name.peek().trim().to_string();
                    let url = address.peek().trim().to_string();
                    save_core.invoke_or_log(Command::BookmarkUpdate {
                        bookmark_id: request.id,
                        title,
                        folder_id: *folder.peek(),
                        spaces: spaces.peek().clone(),
                        url: (!url.is_empty()).then_some(url),
                    });
                }
                on_close.call(());
            }
        };
        let close_escape = on_close.clone();
        let close_backdrop = on_close.clone();

        let card = request.map(|request| EditorCard {
            bookmark_id: request.id,
            name,
            address,
            folder,
            spaces,
            on_save: EventHandler::new({
                let save = save.clone();
                move |_| save()
            }),
            on_cancel: on_close.clone(),
            on_height: EventHandler::new(move |height: f32| {
                if (*card_height.peek() - height).abs() > 1.0 {
                    card_height.set(height);
                }
            }),
            on_remove: EventHandler::new({
                let core = core.clone();
                let on_close = on_close.clone();
                move |_| {
                    core.invoke_or_log(Command::BookmarkRemove {
                        bookmark_id: request.id,
                        undoable: true,
                    });
                    on_close.call(());
                }
            }),
        });

        PopupPresence::anchored(request.is_some(), origin)
            .open_seq(seq)
            .on_escape(move |_| close_escape.call(()))
            .on_backdrop_mouse_down(move |_| close_backdrop.call(()))
            .child(PopupContent::new(seq).maybe_child(card))
    }
}

#[derive(Clone, PartialEq)]
struct EditorCard {
    bookmark_id: BookmarkId,
    name: State<String>,
    address: State<String>,
    folder: State<u64>,
    spaces: State<Vec<SpaceId>>,
    on_save: EventHandler<()>,
    on_cancel: EventHandler<()>,
    on_height: EventHandler<f32>,
    on_remove: EventHandler<()>,
}

impl Component for EditorCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let text = theme.color(ThemeRole::Text);
        let (tree, all_spaces, url) = {
            let model = core.model().read();
            let url = model
                .bookmarks
                .iter()
                .find(|b| b.id == self.bookmark_id)
                .map(|b| b.url.clone())
                .unwrap_or_default();
            (
                folder_rows(&model.bookmark_folders, &model.bookmarks),
                model.spaces.clone(),
                url,
            )
        };
        let icon_name = favicon_for_url(&url);
        let (badge_bg, badge_fg) = favicon_badge_colors(Some(icon_name), &theme);

        let field = |value: State<String>, placeholder: &'static str, focus: bool, on_save: EventHandler<()>| {
            TextField::new(value)
                .auto_focus(focus)
                .select_all_on_open(focus)
                .placeholder(placeholder)
                .width(Size::fill())
                .background(subtle_fill(theme.scheme, 0.9))
                .focus_background(subtle_fill(theme.scheme, 0.6))
                .border(Color::TRANSPARENT, 0.0)
                .focus_border(theme.color(ThemeRole::Accent), 1.5)
                .color(text)
                .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                .corner_radius(CornerRadius::new_all(10.0))
                .on_submit(move |_| on_save.call(()))
        };
        let caption = |words: &'static str| {
            label()
                .text(words)
                .font_size(12.0)
                .font_weight(FontWeight::SEMI_BOLD)
                .color(text)
                .opacity(0.7)
        };

        let chosen = self.spaces.read().clone();
        let mut spaces_state = self.spaces;
        let mut space_row = rect().width(Size::fill()).direction(Direction::Horizontal).spacing(6.0);
        for space in all_spaces.iter().take(5) {
            let id = space.id;
            space_row = space_row.child(
                KitChip::new(space.name.clone())
                    .icon(space.icon.clone())
                    .selected(chosen.contains(&id))
                    .on_press(move |_| {
                        let mut next = spaces_state.peek().clone();
                        if let Some(pos) = next.iter().position(|s| *s == id) {
                            next.remove(pos);
                        } else {
                            next.push(id);
                        }
                        spaces_state.set(next);
                    })
                    .key(id.0),
            );
        }

        let on_save = self.on_save.clone();
        let on_cancel = self.on_cancel.clone();
        let on_remove = self.on_remove.clone();
        let accent = theme.color(ThemeRole::Accent);
        let on_accent = theme.color(ThemeRole::TextOnAccent);

        rect().layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL)).child(
            surface_glass(18.0).child(
                rect()
                    .a11y_role(AccessibilityRole::Dialog)
                    .a11y_alt("Edit bookmark")
                    .width(Size::px(EDITOR_WIDTH))
                    .on_sized({
                        let on_height = self.on_height.clone();
                        move |e: Event<SizedEventData>| on_height.call(e.area.height())
                    })
                    .padding(Gaps::new(16.0, 16.0, 14.0, 16.0))
                    .spacing(8.0)
                    .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(12.0)
                            .margin(Gaps::new(0.0, 0.0, 4.0, 0.0))
                            .child(
                                rect()
                                    .width(Size::px(40.0))
                                    .height(Size::px(40.0))
                                    .corner_radius(CornerRadius::new_all(11.0))
                                    .background(badge_bg)
                                    .center()
                                    .child(crate::ui::kit::favicon_glyph(icon_name, IconSize::Large, badge_fg)),
                            )
                            .child(
                                rect()
                                    .width(Size::px(EDITOR_WIDTH - 32.0 - 52.0))
                                    .spacing(2.0)
                                    .child(
                                        label()
                                            .text("Edit bookmark")
                                            .font_size(15.0)
                                            .font_weight(FontWeight::SEMI_BOLD)
                                            .color(text),
                                    )
                                    .child(
                                        label()
                                            .text(format_display_url(&url))
                                            .font_size(11.5)
                                            .max_lines(1)
                                            .text_overflow(TextOverflow::Ellipsis)
                                            .color(text)
                                            .opacity(0.6),
                                    ),
                            ),
                    )
                    .child(caption("Name"))
                    .child(field(self.name, "Name", true, on_save.clone()))
                    .child(caption("Address"))
                    .child(field(self.address, "https://…", false, on_save.clone()))
                    .child(caption("Folder"))
                    .child(FolderPicker {
                        rows: tree,
                        selected: self.folder,
                        height: 120.0,
                    })
                    .maybe_child((!all_spaces.is_empty()).then(|| caption("Spaces")))
                    .maybe_child((!all_spaces.is_empty()).then(|| {
                        rect()
                            .width(Size::fill())
                            .spacing(4.0)
                            .child(
                                ScrollView::new()
                                    .direction(Direction::Horizontal)
                                    .width(Size::fill())
                                    .height(Size::px(30.0))
                                    .child(space_row),
                            )
                            .child(
                                label()
                                    .text(if chosen.is_empty() {
                                        "Shown in every space"
                                    } else {
                                        "Shown only in the spaces chosen"
                                    })
                                    .font_size(11.0)
                                    .color(text)
                                    .opacity(0.55),
                            )
                    }))
                    .child(
                        rect()
                            .width(Size::fill())
                            .margin(Gaps::new(6.0, 0.0, 0.0, 0.0))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .content(Content::Flex)
                            .spacing(8.0)
                            .child(editor_button(
                                "Remove",
                                Color::TRANSPARENT,
                                theme.color(ThemeRole::Danger),
                                on_remove,
                            ))
                            .child(rect().width(Size::flex(1.0)))
                            .child(editor_button("Cancel", subtle_fill(theme.scheme, 1.1), text, on_cancel))
                            .child(editor_button("Save", accent, on_accent, on_save)),
                    ),
            ),
        )
    }
}

fn editor_button(words: &'static str, fill: Color, ink: Color, on_press: EventHandler<()>) -> Element {
    PressWrap::new(Corners::Capsule)
        .child(
            rect()
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(words)
                .height(Size::px(32.0))
                .padding(Gaps::new(0.0, 16.0, 0.0, 16.0))
                .corner_radius(CornerRadius::new_all(16.0))
                .background(fill)
                .center()
                .cursor(CursorIcon::Pointer)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .child(
                    label()
                        .text(words)
                        .font_size(13.0)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(ink),
                ),
        )
        .into_element()
}

/// A folder tree to choose one folder from: a lens of glass glides to the chosen one. The bookmark panel's location
/// tree uses it too.
#[derive(Clone, PartialEq)]
pub struct FolderPicker {
    pub rows: Vec<BookmarkFolderRow>,
    pub selected: State<u64>,
    pub height: f32,
}

impl Component for FolderPicker {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut selected = self.selected;
        let current = *selected.read();
        let index = self.rows.iter().position(|row| row.id == current);
        let pitch = 28.0;
        let accent = theme.color(ThemeRole::Accent);
        let text = theme.color(ThemeRole::Text);

        let mut list = rect().width(Size::fill()).padding(Gaps::new_all(4.0)).child(
            SelectionPlate::new(index.map(|i| (i as f32 * pitch, pitch)), Color::TRANSPARENT)
                .glass(accent_tint(accent, 0.3))
                .corner_radius(8.0)
                .key("picker-lens"),
        );
        let mut rows = rect().width(Size::fill());
        for row in &self.rows {
            let id = row.id;
            let chosen = id == current;
            rows = rows.child(
                PressWrap::new(Corners::Fixed(8.0))
                    .width(Size::fill())
                    .height(Size::px(pitch))
                    .key(id)
                    .child(
                        rect()
                            .a11y_role(AccessibilityRole::TreeItem)
                            .a11y_alt(row.title.clone())
                            .width(Size::fill())
                            .height(Size::fill())
                            .padding(Gaps::new(0.0, 8.0, 0.0, 8.0 + row.depth as f32 * INDENT))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .cursor(CursorIcon::Pointer)
                            .on_press(move |e: Event<PressEventData>| {
                                e.stop_propagation();
                                selected.set_if_modified(id);
                            })
                            .child(Icon::new(folder_icon(id)).size(IconSize::Regular).role(ThemeRole::Text))
                            .child(
                                label()
                                    .text(row.title.clone())
                                    .font_size(13.0)
                                    .font_weight(if chosen {
                                        FontWeight::SEMI_BOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .color(text),
                            ),
                    ),
            );
        }
        list = list.child(rows);

        rect()
            .width(Size::fill())
            .height(Size::px(self.height))
            .corner_radius(CornerRadius::new_all(12.0))
            .background(subtle_fill(theme.scheme, 0.7))
            .overflow(Overflow::Clip)
            .child(ScrollView::new().width(Size::fill()).height(Size::fill()).child(list))
    }
}
