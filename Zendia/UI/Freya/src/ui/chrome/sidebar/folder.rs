/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tab folders, nested up to [`MAX_FOLDER_DEPTH`] levels. A top-level folder is a frosted rounded card holding its
//! header, tabs and subfolders. Subfolders sit flat inside it, indented, so deep nesting stays
//! light instead of stacking tinted boxes. The header carries the folder
//! icon (Zen's 300 ms flap motion, custom icons and active dots, `FLD-02`/`FLD-03`), the name with a turning chevron,
//! and, while collapsed, a stack of the first favicons with the tab count. Cards open and close in 180 ms with their
//! measured height. Hovering a collapsed header opens the 250 px searchable tab popup (`FLD-01`); hovering an open
//! one offers to unload its tabs (`FLD-04`). Dragging a header moves the folder before, after or into another
//! folder (`FLD-05`); dragging a tab onto a header puts the tab in that folder.

use crate::ui::chrome::layout::{ChromePalette, TAB_ROW_GAP, TAB_ROW_HEIGHT, TAB_ROW_RADIUS};
use crate::ui::chrome::menus::{AnchorRect, open_folder_context_menu, try_use_menu_state};
use crate::ui::chrome::sidebar::favicon::TabFavicon;
use crate::ui::chrome::sidebar::rename::{RenameTarget, commit_rename};
use crate::ui::chrome::sidebar::row_places::try_use_row_places;
use crate::ui::chrome::sidebar::state::{FolderDrag, FolderDrop, SidebarFlyout, try_use_sidebar_state};
use crate::ui::chrome::sidebar::tab_row::{DropIndicatorBar, InlineRenameField, VerticalTabRow};
use crate::ui::core_view::use_core;
use crate::ui::kit::icon_set::{
    IconLayer, IconStyle, LayerFx, LayerRole, drawing as icon_drawing, icon_entry, paint_icon,
};
use crate::ui::kit::icons::use_increase_contrast;
use crate::ui::kit::surface_glass;
use crate::ui::kit::{Icon, IconSize, KeyLabel, KitTooltip, TextField, scroll_item_into_view};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, Rgba, ThemeRole, motion, use_theme};
use crate::ui::vim::explorer::{
    apply_explorer_background, apply_explorer_border, is_explorer_active, is_explorer_cursor,
};
use crate::ui::vim::hints::hint_badge_for_row;
use freya::animation::*;
use freya::engine::prelude as sk;
use freya::prelude::*;
use skia_safe::Color4f;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::focus::FocusTarget;
use zendia_browser_core::model::{
    BrowserModel, Folder, FolderId, MAX_FOLDER_DEPTH, SpaceId, Tab, TabId, TabMoveTarget,
};

/// Folder expand/collapse duration matching Zen's `ZenFolders.mjs` (`0.18s`).
pub const FOLDER_TOGGLE_DURATION: Duration = Duration::from_millis(180);
/// How far a folder's tabs and subfolders sit in from the folder's own header.
pub const FOLDER_INDENT_PX: f32 = 12.0;
/// Space between a top-level folder card's edge and its contents.
pub const FOLDER_CARD_PADDING: f32 = 4.0;
const FOLDER_CARD_RADIUS: f32 = TAB_ROW_RADIUS + FOLDER_CARD_PADDING;
const FOLDER_EMPTY_ROW_HEIGHT: f32 = 28.0;
const FOLDER_STACK_MAX: usize = 3;
const FOLDER_POPUP_WIDTH: f32 = 250.0;
const FOLDER_POPUP_HOVER_DELAY: Duration = Duration::from_millis(240);
const FOLDER_POPUP_LEAVE_GRACE: Duration = Duration::from_millis(140);
const FOLDER_DRAG_AUTO_EXPAND_DELAY: Duration = Duration::from_millis(400);
const DRAG_THRESHOLD_PX: f32 = 6.0;

fn is_custom_folder_icon(icon: &str) -> bool {
    let trimmed = icon.trim();
    !trimmed.is_empty() && trimmed != "folder" && trimmed != "folder-open"
}

fn is_emoji_icon(icon: &str) -> bool {
    !icon.is_ascii()
}

/// One folder as the sidebar draws it: its own tabs, then its subfolders.
#[derive(Clone, Debug, PartialEq)]
pub struct FolderNode {
    pub folder: Folder,
    pub tabs: Vec<Tab>,
    pub children: Vec<FolderNode>,
}

impl FolderNode {
    /// Every tab in this folder and its subfolders, in drawn order.
    pub fn deep_tabs(&self) -> Vec<&Tab> {
        let mut out: Vec<&Tab> = self.tabs.iter().collect();
        for child in &self.children {
            out.extend(child.deep_tabs());
        }
        out
    }

    /// The folder directly holding `tab_id`, searching this subtree.
    pub fn owner_of(&self, tab_id: TabId) -> Option<(FolderId, usize)> {
        if let Some(idx) = self.tabs.iter().position(|tab| tab.id == tab_id) {
            return Some((self.folder.id, idx));
        }
        self.children.iter().find_map(|child| child.owner_of(tab_id))
    }

    /// Collects this folder's ID and all descendant folder IDs.
    pub fn subtree_folder_ids(&self, out: &mut Vec<FolderId>) {
        out.push(self.folder.id);
        for child in &self.children {
            child.subtree_folder_ids(out);
        }
    }
}

/// The space's folders as a tree, top-level folders first in sidebar order.
pub fn build_folder_tree(model: &BrowserModel, space_id: SpaceId) -> Vec<FolderNode> {
    fn node(model: &BrowserModel, folder: &Folder, depth: usize) -> FolderNode {
        let children = if depth + 1 < MAX_FOLDER_DEPTH {
            model
                .child_folders(folder.space_id, Some(folder.id))
                .into_iter()
                .map(|child| node(model, child, depth + 1))
                .collect()
        } else {
            Vec::new()
        };
        FolderNode {
            folder: folder.clone(),
            tabs: model.folder_tabs(folder.id).into_iter().cloned().collect(),
            children,
        }
    }
    model
        .child_folders(space_id, None)
        .into_iter()
        .map(|folder| node(model, folder, 0))
        .collect()
}

/// Where each visible folder header and tab row starts, from `*y` down, for scrolling rows into view. Mirrors
/// [`FolderGroup`]'s layout: card padding, header, tabs, subfolder cards, or the empty hint.
pub fn folder_tree_row_offsets(
    nodes: &[FolderNode],
    active_tab: Option<TabId>,
    y: &mut f32,
    out: &mut Vec<(FocusTarget, f32)>,
) {
    walk_row_offsets(nodes, active_tab, y, out, 0);
}

fn walk_row_offsets(
    nodes: &[FolderNode],
    active_tab: Option<TabId>,
    y: &mut f32,
    out: &mut Vec<(FocusTarget, f32)>,
    depth: usize,
) {
    let row_step = TAB_ROW_HEIGHT + TAB_ROW_GAP;
    let padding = if depth == 0 { FOLDER_CARD_PADDING } else { 0.0 };
    for node in nodes {
        *y += padding;
        out.push((FocusTarget::Folder(node.folder.id), *y));
        *y += TAB_ROW_HEIGHT;
        if !node.folder.collapsed {
            *y += 2.0;
            for tab in &node.tabs {
                out.push((FocusTarget::Tab(tab.id), *y));
                *y += row_step;
            }
            walk_row_offsets(&node.children, active_tab, y, out, depth + 1);
            if node.tabs.is_empty() && node.children.is_empty() {
                *y += FOLDER_EMPTY_ROW_HEIGHT;
            }
        } else if let Some(tab) = node.deep_tabs().into_iter().find(|tab| active_tab == Some(tab.id)) {
            *y += 2.0;
            out.push((FocusTarget::Tab(tab.id), *y));
            *y += row_step;
        }
        *y += padding + TAB_ROW_GAP;
    }
}

/// Whether `dragged` may land at `drop`, and the `folder.reorder` that puts it there.
pub fn folder_drop_command(model: &BrowserModel, dragged: FolderId, drop: FolderDrop) -> Option<Command> {
    let target = drop.folder();
    if model.folder_is_within(target, dragged) {
        return None;
    }
    let (parent, index) = match drop {
        FolderDrop::Into(id) => (Some(id), usize::MAX),
        FolderDrop::Before(id) | FolderDrop::After(id) => {
            let space_id = model.folder(id)?.space_id;
            let parent = model.folder_parent(id);
            let siblings: Vec<FolderId> = model
                .child_folders(space_id, parent)
                .into_iter()
                .map(|folder| folder.id)
                .filter(|folder_id| *folder_id != dragged)
                .collect();
            let pos = siblings.iter().position(|folder_id| *folder_id == id)?;
            let index = if matches!(drop, FolderDrop::After(_)) {
                pos + 1
            } else {
                pos
            };
            (parent, index)
        }
    };
    if model.folder(dragged)?.space_id != model.folder(target)?.space_id || !model.can_nest_folder(dragged, parent) {
        return None;
    }
    Some(Command::FolderReorder {
        folder_id: dragged,
        target_index: index,
        parent_folder_id: parent,
    })
}

/// The top-level card: frosted white over the space's colour in light mode, a faint lift in dark mode.
fn card_fill(scheme: ResolvedScheme) -> (Color, Color) {
    match scheme {
        ResolvedScheme::Dark => (
            Rgba::from_rgb_alpha(255, 255, 255, 0.045).to_color(),
            Rgba::from_rgb_alpha(255, 255, 255, 0.05).to_color(),
        ),
        ResolvedScheme::Light => (
            Rgba::from_rgb_alpha(255, 255, 255, 0.28).to_color(),
            Rgba::from_rgb_alpha(255, 255, 255, 0.42).to_color(),
        ),
    }
}

/// One folder card: its header, then (animated open) its tabs and subfolder cards.
#[derive(Clone, PartialEq)]
pub struct FolderGroup {
    pub node: FolderNode,
    pub active_tab: Option<TabId>,
    pub collapsed_sidebar: bool,
    pub floating: bool,
    pub depth: usize,
    key: DiffKey,
}

impl KeyExt for FolderGroup {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl FolderGroup {
    pub fn new(node: FolderNode, active_tab: Option<TabId>, collapsed_sidebar: bool) -> Self {
        // Folder cards share a list with tab rows, which are keyed by bare tab id, so tag the folder's key.
        let key = DiffKey::from(&("folder", node.folder.id.0));
        Self {
            node,
            active_tab,
            collapsed_sidebar,
            floating: false,
            depth: 0,
            key,
        }
    }

    pub fn floating(mut self, floating: bool) -> Self {
        self.floating = floating;
        self
    }

    fn nested(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }
}

impl Component for FolderGroup {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let sidebar_state = try_use_sidebar_state();
        let mut content_height = use_state(|| 0.0_f32);

        let folder_id = self.node.folder.id;
        let is_expanded = !self.node.folder.collapsed;
        let expand_anim = use_animation_with_dependencies(&is_expanded, move |conf, expanded| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *expanded { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(FOLDER_TOGGLE_DURATION)
                .ease(Ease::InOut)
                .function(motion::ease_out_fn())
        });
        let factor = expand_anim.get().value().clamp(0.0, 1.0);

        let active_tab = self.active_tab;
        let compact = self.collapsed_sidebar;
        // Only top-level folders get a card; subfolders are only indented.
        let draws_card = self.depth == 0;
        let child_inset = if compact { 0.0 } else { FOLDER_INDENT_PX };
        let deep_tabs = self.node.deep_tabs();
        let active_inside = deep_tabs.iter().any(|tab| active_tab == Some(tab.id));

        // Drop feedback: a tab arriving from outside, or a folder dropped into, before or after this one.
        let (is_tab_dragging, suppress_insert_bars, tab_arriving, active_drag_target, folder_drop) = match sidebar_state
        {
            Some(state) => {
                let group_merge_active = state.group_merge_target.read().is_some();
                let drag = state.drag_state.read().clone();
                let is_tab_dragging = drag.as_ref().is_some_and(|d| !d.is_preview);
                let page_drop_active = drag
                    .as_ref()
                    .is_some_and(|d| d.page_drop.is_some() || d.panel_drop.is_some());
                let suppress_insert_bars = group_merge_active || page_drop_active;
                let active_drag_target = drag.as_ref().and_then(|d| d.target);
                let tab_arriving = !suppress_insert_bars && drag.as_ref().is_some_and(|drag| {
                    !drag.is_preview
                        && matches!(drag.target, Some(TabMoveTarget::Folder { folder_id: id, .. }) if id == folder_id)
                        && !self.node.tabs.iter().any(|tab| tab.id == drag.tab_id)
                });
                let folder_drop = state
                    .dragging_folder
                    .read()
                    .as_ref()
                    .and_then(|drag| drag.drop)
                    .filter(|drop| drop.folder() == folder_id);
                (
                    is_tab_dragging,
                    suppress_insert_bars,
                    tab_arriving,
                    active_drag_target,
                    folder_drop,
                )
            }
            None => (false, false, false, None, None),
        };
        let accent = theme.rgba(ThemeRole::Accent);
        let highlighted = tab_arriving || matches!(folder_drop, Some(FolderDrop::Into(_)));

        let header = FolderHeaderRow {
            folder: self.node.folder.clone(),
            deep_tabs: deep_tabs.iter().map(|tab| (*tab).clone()).collect(),
            active_tab,
            has_active_child: active_inside,
            collapsed_sidebar: compact,
            floating: self.floating,
            key: DiffKey::from(&("folder-header", folder_id.0)),
        };

        let own_tab_count = self.node.tabs.len();
        let floating = self.floating;
        let mut items: Vec<Element> = self
            .node
            .tabs
            .iter()
            .enumerate()
            .map(|(idx, tab)| {
                VerticalTabRow::new(
                    tab.clone(),
                    active_tab == Some(tab.id),
                    compact,
                    0.0,
                    TabMoveTarget::Folder { folder_id, index: idx },
                )
                .floating(floating)
                .into_element()
            })
            .collect();
        if is_tab_dragging && !compact && own_tab_count > 0 {
            let tail_target = TabMoveTarget::Folder {
                folder_id,
                index: own_tab_count,
            };
            let tail_targeted = !suppress_insert_bars && active_drag_target == Some(tail_target);
            items.push(
                rect()
                    .key(("folder-tail", folder_id.0))
                    .width(Size::fill())
                    .height(Size::px(8.0))
                    .on_pointer_over(move |_| {
                        if let Some(state) = sidebar_state {
                            state.set_drag_target(tail_target);
                        }
                    })
                    .maybe_child(tail_targeted.then_some(DropIndicatorBar { indent: 0.0 }))
                    .into_element(),
            );
        }
        items.extend(self.node.children.iter().map(|child| {
            FolderGroup::new(child.clone(), active_tab, compact)
                .floating(floating)
                .nested(self.depth + 1)
                .into_element()
        }));
        if items.is_empty() && !compact {
            items.push(EmptyFolderHint { folder_id }.into_element());
        }

        let body: Option<Element> = if factor > 0.001 {
            let settled = factor >= 0.999;
            let measured = *content_height.read();
            Some(
                rect()
                    .width(Size::fill())
                    .height(if settled {
                        Size::auto()
                    } else {
                        Size::px((measured * factor).max(0.0))
                    })
                    .overflow(Overflow::Clip)
                    .opacity(factor)
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(2.0, 0.0, 0.0, child_inset))
                            .spacing(TAB_ROW_GAP)
                            .on_sized(move |e: Event<SizedEventData>| {
                                content_height.set_if_modified(e.area.height());
                            })
                            .children(items),
                    )
                    .into_element(),
            )
        } else if let Some(active) = deep_tabs.iter().find(|tab| active_tab == Some(tab.id)) {
            // Zen: a collapsed folder keeps its active tab, from any depth, visible under its header.
            let target = match self.node.owner_of(active.id) {
                Some((owner, index)) => TabMoveTarget::Folder {
                    folder_id: owner,
                    index,
                },
                None => TabMoveTarget::Folder { folder_id, index: 0 },
            };
            Some(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(2.0, 0.0, 0.0, child_inset))
                    .child(VerticalTabRow::new((*active).clone(), true, compact, 0.0, target).floating(floating))
                    .into_element(),
            )
        } else {
            None
        };

        let drop_line = |top: bool| {
            let line = rect()
                .width(Size::percent(100.0))
                .height(Size::px(2.0))
                .corner_radius(CornerRadius::new_all(1.0))
                .background(accent.to_color());
            let position = if top {
                Position::new_absolute().top(-3.0).left(0.0)
            } else {
                Position::new_absolute().bottom(-3.0).left(0.0)
            };
            line.position(position).layer(Layer::Relative(8)).into_element()
        };

        let (fill, edge) = card_fill(theme.scheme);
        let card_bg = if highlighted {
            accent.with_alpha(0.16).to_color()
        } else if draws_card {
            fill
        } else {
            Color::TRANSPARENT
        };
        let card_border = if highlighted {
            Border::new()
                .width(1.5)
                .alignment(BorderAlignment::Inner)
                .fill(accent.with_alpha(0.90).to_color())
        } else if draws_card {
            Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(edge)
        } else {
            Border::new().width(0.0).fill(Color::TRANSPARENT)
        };

        let mut subtree_ids = Vec::new();
        self.node.subtree_folder_ids(&mut subtree_ids);
        let card_drop_target = TabMoveTarget::Folder {
            folder_id,
            index: own_tab_count,
        };
        let subtree_for_over = subtree_ids.clone();
        let on_card_pointer_over = move |_: Event<PointerEventData>| {
            if let Some(state) = sidebar_state {
                let already_in_subtree = state.drag_state.peek().as_ref().is_some_and(|d| {
                    !d.is_preview
                        && matches!(d.target, Some(TabMoveTarget::Folder { folder_id: id, .. }) if subtree_for_over.contains(&id))
                });
                if !already_in_subtree {
                    state.set_drag_target(card_drop_target);
                }
            }
        };
        let on_card_pointer_move = move |_: Event<PointerEventData>| {
            if let Some(state) = sidebar_state {
                let already_in_subtree = state.drag_state.peek().as_ref().is_some_and(|d| {
                    !d.is_preview
                        && matches!(d.target, Some(TabMoveTarget::Folder { folder_id: id, .. }) if subtree_ids.contains(&id))
                });
                if !already_in_subtree {
                    state.set_drag_target(card_drop_target);
                }
            }
        };

        let compact_floating = compact && floating;
        let card_pad = if draws_card {
            if compact_floating { 3.0 } else { FOLDER_CARD_PADDING }
        } else {
            0.0
        };
        let card_radius = if compact_floating && draws_card {
            // Concentric inside the 52px floating capsule rail (`26px - 4px = 22px`).
            22.0
        } else if draws_card {
            FOLDER_CARD_RADIUS
        } else if compact_floating {
            18.0
        } else {
            TAB_ROW_RADIUS
        };

        rect()
            .width(if compact && draws_card {
                Size::px(38.0 + 2.0 * card_pad)
            } else {
                Size::fill()
            })
            .padding(Gaps::new_all(card_pad))
            .corner_radius(CornerRadius::new_all(card_radius))
            .background(card_bg)
            .border(card_border)
            .on_pointer_over(on_card_pointer_over)
            .on_pointer_move(on_card_pointer_move)
            .child(header)
            .maybe_child(body)
            // The lines are absolute, so they go last: inserting one ahead of the header would shift the header and
            // body to new indices and remount them, dropping the dragged folder's press mid-drag.
            .maybe_child(matches!(folder_drop, Some(FolderDrop::Before(_))).then(|| drop_line(true)))
            .maybe_child(matches!(folder_drop, Some(FolderDrop::After(_))).then(|| drop_line(false)))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The hint inside an open, empty folder; dropping a tab on it files the tab there.
#[derive(Clone, PartialEq)]
struct EmptyFolderHint {
    folder_id: FolderId,
}

impl Component for EmptyFolderHint {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let sidebar_state = try_use_sidebar_state();
        let folder_id = self.folder_id;
        rect()
            .width(Size::fill())
            .height(Size::px(FOLDER_EMPTY_ROW_HEIGHT))
            .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
            .cross_align(Alignment::center())
            .main_align(Alignment::center())
            .on_pointer_over(move |_| {
                if let Some(state) = sidebar_state {
                    state.set_drag_target(TabMoveTarget::Folder { folder_id, index: 0 });
                }
            })
            .child(
                label()
                    .text("Empty folder · drag tabs here")
                    .font_size(11.5)
                    .color(palette.text_muted)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis),
            )
    }
}

/// The chevron after a folder's name: down while collapsed, turning up as the folder opens.
#[derive(Clone, PartialEq)]
struct FolderChevron {
    open: bool,
    color: Color,
}

impl Component for FolderChevron {
    fn render(&self) -> impl IntoElement {
        let turn = use_animation_with_dependencies(&self.open, move |conf, open| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *open { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(FOLDER_TOGGLE_DURATION)
                .ease(Ease::InOut)
                .function(motion::ease_out_fn())
        });
        let t = turn.get().value().clamp(0.0, 1.0);
        let color = self.color;
        let sk_color = sk::Color::from_argb(color.a(), color.r(), color.g(), color.b());
        rect()
            .width(Size::px(12.0))
            .height(Size::px(12.0))
            .interactive(Interactive::No)
            .background(Fill::Callback(RenderCallback::new(move |ctx| {
                let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
                    return;
                };
                let w = ctx.size.width;
                let h = ctx.size.height;
                let mut paint = sk::Paint::default();
                paint.set_anti_alias(true);
                paint.set_style(sk::PaintStyle::Stroke);
                paint.set_stroke_width(1.4);
                paint.set_stroke_cap(sk::PaintCap::Round);
                paint.set_stroke_join(sk::PaintJoin::Round);
                paint.set_color(sk_color);
                canvas.save();
                canvas.translate((w / 2.0, h / 2.0));
                canvas.rotate(180.0 * t, None);
                let mut pb = sk::PathBuilder::new();
                pb.move_to(sk::Point::new(-3.2, -1.4));
                pb.line_to(sk::Point::new(0.0, 1.8));
                pb.line_to(sk::Point::new(3.2, -1.4));
                canvas.draw_path(&pb.detach(), &paint);
                canvas.restore();
            })))
    }
}

/// A collapsed folder's preview: its first favicons, overlapping, and how many tabs it holds.
#[derive(Clone, PartialEq)]
struct FolderFaviconStack {
    tabs: Vec<Tab>,
    count: usize,
}

impl Component for FolderFaviconStack {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let tiles = self.tabs.iter().take(FOLDER_STACK_MAX).map(|tab| {
            TabFavicon::new(tab.favicon_image.clone(), tab.favicon.clone())
                .tile(16.0, 10.0, 4.0)
                .into_element()
        });
        rect()
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .interactive(Interactive::No)
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(3.0)
                    .children(tiles),
            )
            .child(
                label()
                    .text(self.count.to_string())
                    .font_size(11.5)
                    .font_weight(FontWeight::MEDIUM)
                    .color(palette.text_muted),
            )
    }
}

/// The ghost following the pointer while a folder is dragged.
#[derive(Clone, PartialEq)]
struct FolderDragGhost {
    name: String,
    x: f32,
    y: f32,
    can_drop: bool,
}

impl Component for FolderDragGhost {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        rect()
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .position(Position::new_global().left(self.x + 10.0).top(self.y - 14.0))
            .child(
                surface_glass(10.0)
                    .presence(if self.can_drop { 1.0 } else { 0.7 })
                    .child(
                        rect()
                            .height(Size::px(28.0))
                            .padding(Gaps::new(0.0, 10.0, 0.0, 8.0))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .corner_radius(CornerRadius::new_all(8.0))
                            .interactive(Interactive::No)
                            .child(Icon::new("folder").size(IconSize::Regular).role(ThemeRole::Text))
                            .child(
                                label()
                                    .text(self.name.clone())
                                    .font_size(12.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(palette.text)
                                    .max_lines(1),
                            ),
                    ),
            )
    }
}

#[derive(Clone, PartialEq)]
struct FolderHeaderRow {
    folder: Folder,
    /// Every tab inside the folder, subfolders included, for the popup, the favicon stack and the count.
    deep_tabs: Vec<Tab>,
    active_tab: Option<TabId>,
    has_active_child: bool,
    collapsed_sidebar: bool,
    floating: bool,
    key: DiffKey,
}

impl KeyExt for FolderHeaderRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for FolderHeaderRow {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let menu_state = try_use_menu_state();
        let sidebar_state = try_use_sidebar_state();
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let mut hovered = use_state(|| false);
        let mut unload_hovered = use_state(|| false);
        let mut press_origin = use_state(|| None::<(f32, f32)>);
        let folder_id_for_drop = self.folder.id;
        use_drop({
            let drag_ctx = drag_ctx.clone();
            move || {
                if let Some(ref dnd) = drag_ctx {
                    dnd.unregister_folder(folder_id_for_drop);
                }
                if let Some(state) = sidebar_state {
                    state.release_flyout(SidebarFlyout::Folder(folder_id_for_drop));
                }
            }
        });
        let is_dnd_folder_target = drag_ctx
            .as_ref()
            .is_some_and(|d| d.hovered_folder() == Some(folder_id_for_drop));
        let mut header_anchor = use_state(|| AnchorRect {
            x: 0.0,
            y: 0.0,
            width: 180.0,
            height: TAB_ROW_HEIGHT,
        });
        let mut popup_open = use_state(|| false);
        let popup_hovered = use_state(|| false);
        let mut popup_seq = use_state(|| 0u64);
        let mut expand_dwell_seq = use_state(|| 0u64);
        let mut search_query = use_state(String::new);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let folder_id = self.folder.id;
        let folder_collapsed = self.folder.collapsed;
        let tab_count = self.deep_tabs.len();
        let is_renaming = sidebar_state.is_some_and(|s| *s.renaming_folder.read() == Some(folder_id));

        if ((!folder_collapsed && !self.collapsed_sidebar) || is_renaming || tab_count == 0) && *popup_open.peek() {
            popup_open.set(false);
        }
        // Another flyout took the place.
        if popup_open()
            && sidebar_state.is_some_and(|s| s.flyout.read().is_some_and(|f| f != SidebarFlyout::Folder(folder_id)))
        {
            popup_open.set(false);
        }

        let dragging = sidebar_state.and_then(|s| s.dragging_folder.read().clone());
        let is_being_dragged = dragging.as_ref().is_some_and(|drag| drag.folder_id == folder_id);
        let other_folder_dragging = dragging.as_ref().is_some_and(|drag| drag.folder_id != folder_id);

        let toggle_core = core.clone();
        let on_press = move |_: Event<PressEventData>| {
            if is_renaming {
                return;
            }
            popup_open.set_if_modified(false);
            toggle_core.invoke_or_log(Command::FolderToggleCollapsed { folder_id });
        };

        let menu_core = core.clone();
        let on_mouse_down = move |e: Event<MouseEventData>| {
            if e.button == Some(MouseButton::Right) {
                e.stop_propagation();
                popup_open.set_if_modified(false);
                if sidebar_state.is_some_and(|s| s.abort_active_drag() || s.suppress_context_menu_after_drag_abort()) {
                    if let Some(menu_state) = &menu_state {
                        menu_state.suppress_context_menu_briefly();
                    }
                    return;
                }
                if let Some(menu_state) = &menu_state {
                    let model = menu_core.model().peek().clone();
                    let position = (e.global_location.x as f32, e.global_location.y as f32);
                    open_folder_context_menu(menu_state, &model, folder_id, position);
                }
            }
        };

        // FLD-05 / DND-01: dragging the header moves the folder.
        let drag_name = self.folder.name.clone();
        let on_pointer_down = move |e: Event<PointerEventData>| {
            if !is_renaming && e.button() == Some(MouseButton::Left) {
                if let Some(state) = sidebar_state {
                    state.clear_drag_abort_latch();
                }
                press_origin.set(Some((e.global_location().x as f32, e.global_location().y as f32)));
            }
        };
        // The drag lives in the shared sidebar state, so a header remounted mid-drag (moved in the tree) carries on.
        let on_global_pointer_move = move |e: Event<PointerEventData>| {
            let Some(state) = sidebar_state else {
                return;
            };
            let mut df = state.dragging_folder;
            let dragging_this = df.peek().as_ref().is_some_and(|drag| drag.folder_id == folder_id);
            let press = *press_origin.peek();
            if press.is_none() && !dragging_this {
                return;
            }
            let px = e.global_location().x as f32;
            let py = e.global_location().y as f32;
            if dragging_this {
                if let Some(drag) = df.write().as_mut() {
                    drag.pointer_x = px;
                    drag.pointer_y = py;
                }
            } else if let Some((ox, oy)) = press
                && !state.is_drag_aborted_until_release()
                && ((px - ox).powi(2) + (py - oy).powi(2)).sqrt() >= DRAG_THRESHOLD_PX
            {
                popup_open.set_if_modified(false);
                df.set(Some(FolderDrag {
                    folder_id,
                    name: drag_name.clone(),
                    pointer_x: px,
                    pointer_y: py,
                    drop: None,
                }));
            }
        };
        let drop_core = core.clone();
        let on_global_pointer_up = move |e: Event<PointerEventData>| {
            let Some(state) = sidebar_state else {
                return;
            };
            if e.button() == Some(MouseButton::Right) {
                return;
            }
            let dragging_this = state
                .dragging_folder
                .peek()
                .as_ref()
                .is_some_and(|drag| drag.folder_id == folder_id);
            if press_origin.peek().is_none() && !dragging_this {
                return;
            }
            press_origin.set_if_modified(None);
            state.clear_drag_abort_latch();
            let finished = {
                let mut df = state.dragging_folder;
                if df.peek().as_ref().is_some_and(|drag| drag.folder_id == folder_id) {
                    df.write().take()
                } else {
                    None
                }
            };
            if let Some(FolderDrag { drop: Some(drop), .. }) = finished {
                let command = folder_drop_command(&drop_core.model().peek(), folder_id, drop);
                if let Some(command) = command {
                    drop_core.invoke_or_log(command);
                }
            }
        };

        // While a tab or another folder is dragged over this header:
        // - For a tab drag, keep targeting this folder so releasing drops into it cleanly.
        // - For a folder drag, top quarter drops before it, bottom quarter of a collapsed folder drops after it,
        //   the rest drops inside.
        let hover_core = core.clone();
        let on_pointer_move = move |e: Event<PointerEventData>| {
            let Some(state) = sidebar_state else {
                return;
            };
            if state.drag_state.peek().as_ref().is_some_and(|d| !d.is_preview) {
                state.set_drag_target(TabMoveTarget::Folder { folder_id, index: 0 });
                return;
            }
            let mut df = state.dragging_folder;
            let Some(dragged) = df.peek().as_ref().map(|drag| drag.folder_id) else {
                return;
            };
            if dragged == folder_id {
                return;
            }
            let anchor = *header_anchor.peek();
            let rel = ((e.global_location().y as f32 - anchor.y) / anchor.height.max(1.0)).clamp(0.0, 1.0);
            let wanted = if rel < 0.25 {
                FolderDrop::Before(folder_id)
            } else if rel > 0.75 && folder_collapsed {
                FolderDrop::After(folder_id)
            } else {
                FolderDrop::Into(folder_id)
            };
            // Inside is refused when too deep; fall back to beside the folder.
            let landing = {
                let model = hover_core.model().peek();
                [wanted, FolderDrop::Before(folder_id)]
                    .into_iter()
                    .find(|candidate| folder_drop_command(&model, dragged, *candidate).is_some())
            };
            if df.peek().as_ref().is_some_and(|drag| drag.drop != landing)
                && let Some(drag) = df.write().as_mut()
            {
                drag.drop = landing;
            }
        };

        // The icon stays quiet beside the name; it brightens on hover or when the active tab is inside.
        let icon_color = if hovered() || (self.has_active_child && folder_collapsed) {
            palette.text
        } else {
            palette.text_muted
        };

        let (bg, border, hint_badge, has_loaded_child) = {
            let model = core.model().read();
            let base_bg = if is_renaming {
                palette.tab_selected_bg
            } else if (hovered() && !other_folder_dragging) || popup_open() {
                palette.tab_hover_bg
            } else {
                Color::TRANSPARENT
            };
            let base_border = if is_dnd_folder_target {
                Border::new()
                    .width(1.25)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::Accent))
            } else if focus() == Focus::Keyboard {
                Border::new()
                    .width(1.5)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::FocusRing))
            } else {
                Border::new().width(0.0).fill(Color::TRANSPARENT)
            };
            let focus_target = FocusTarget::Folder(folder_id);
            let any_loaded = self.deep_tabs.iter().any(|t| !model.is_tab_unloaded(t.id));
            (
                apply_explorer_background(base_bg, &model, &focus_target, &theme),
                apply_explorer_border(base_border, &model, &focus_target, &theme),
                hint_badge_for_row(&model, &focus_target, TAB_ROW_HEIGHT, &theme),
                any_loaded,
            )
        };

        // The explorer cursor resting on the folder opens its tabs, as resting the pointer does.
        let key_pointed = {
            let model = core.model().read();
            is_explorer_cursor(&model, &FocusTarget::Folder(folder_id))
        } && (folder_collapsed || self.collapsed_sidebar)
            && tab_count > 0
            && !sidebar_state.is_some_and(|s| s.is_renaming())
            && !menu_state.is_some_and(|m| m.context_menu.read().is_some());
        use_side_effect_with_deps(&key_pointed, move |&pointed| {
            let seq = popup_seq.peek().wrapping_add(1);
            popup_seq.set(seq);
            if pointed {
                spawn(async move {
                    timer(FOLDER_POPUP_HOVER_DELAY).await;
                    if *popup_seq.peek() == seq {
                        if let Some(state) = sidebar_state {
                            state.claim_flyout(SidebarFlyout::Folder(folder_id));
                        }
                        search_query.set(String::new());
                        popup_open.set_if_modified(true);
                    }
                });
            } else if !*hovered.peek() && !*popup_hovered.peek() {
                popup_open.set_if_modified(false);
            }
        });

        // `i` on the folder, or a click in the list's search, opens the list at once and keeps it up while typing.
        let searching = sidebar_state.is_some_and(|s| *s.folder_search.read() == Some(folder_id));
        use_side_effect_with_deps(&(searching, key_pointed), move |&(searching, key_pointed)| {
            if searching {
                let seq = popup_seq.peek().wrapping_add(1);
                popup_seq.set(seq);
                if let Some(state) = sidebar_state {
                    state.claim_flyout(SidebarFlyout::Folder(folder_id));
                }
                if !*popup_open.peek() {
                    search_query.set(String::new());
                    popup_open.set(true);
                }
            } else if !key_pointed && !*hovered.peek() && !*popup_hovered.peek() {
                popup_open.set_if_modified(false);
            }
        });

        // FLD-02 & FLD-03: Custom emoji/SVG icon when set, else animated 300ms skewX(±16deg) folder icon with active dots.
        let folder_icon = AnimatedFolderIcon {
            custom_icon: self.folder.icon.clone(),
            is_open: !self.folder.collapsed,
            show_active_dots: self.folder.collapsed && (self.has_active_child || has_loaded_child && tab_count > 0),
            color: icon_color,
            key: DiffKey::from(&("folder-icon", folder_id.0)),
        };

        let state_label = if self.folder.collapsed {
            format!("Folder {} (collapsed, {} tabs)", self.folder.name, tab_count)
        } else {
            format!("Folder {} (expanded, {} tabs)", self.folder.name, tab_count)
        };

        let expand_core = core.clone();
        let collapsed_sidebar = self.collapsed_sidebar;
        let on_enter_row = move |_| {
            hovered.set_if_modified(true);
            if let Some(state) = sidebar_state {
                state.set_drag_target(TabMoveTarget::Folder { folder_id, index: 0 });
                let tab_dragging = state.drag_state.peek().as_ref().is_some_and(|d| !d.is_preview);
                if tab_dragging && folder_collapsed {
                    let seq = expand_dwell_seq.peek().wrapping_add(1);
                    expand_dwell_seq.set(seq);
                    let core = expand_core.clone();
                    spawn(async move {
                        timer(FOLDER_DRAG_AUTO_EXPAND_DELAY).await;
                        if *expand_dwell_seq.peek() == seq
                            && *hovered.peek()
                            && state.drag_state.peek().as_ref().is_some_and(|d| !d.is_preview)
                        {
                            core.invoke_or_log(Command::FolderToggleCollapsed { folder_id });
                        }
                    });
                }
            }
            let dragging_anything = sidebar_state.is_some_and(|s| {
                s.dragging_folder.peek().is_some() || s.drag_state.peek().as_ref().is_some_and(|d| !d.is_preview)
            });
            // In collapsed icon-only sidebar mode, hovering any folder header with tabs reveals the full searchable
            // tabs popup (even when the folder is expanded in the rail, since the rail only shows favicons).
            let allow_popup =
                (folder_collapsed || collapsed_sidebar) && tab_count > 0 && !is_renaming && !dragging_anything;
            if allow_popup {
                let seq = popup_seq.peek().wrapping_add(1);
                popup_seq.set(seq);
                spawn(async move {
                    timer(FOLDER_POPUP_HOVER_DELAY).await;
                    let menu_open = menu_state.is_some_and(|m| m.context_menu.peek().is_some());
                    let typing = sidebar_state.is_some_and(|s| s.takes_typing());
                    if *popup_seq.peek() == seq && *hovered.peek() && !menu_open && !typing {
                        if let Some(state) = sidebar_state {
                            state.claim_flyout(SidebarFlyout::Folder(folder_id));
                        }
                        search_query.set(String::new());
                        popup_open.set_if_modified(true);
                    }
                });
            }
        };

        let on_leave_row = move |_| {
            hovered.set_if_modified(false);
            unload_hovered.set_if_modified(false);
            let next_expand = expand_dwell_seq.peek().wrapping_add(1);
            expand_dwell_seq.set(next_expand);
            if let Some(state) = sidebar_state {
                let mut df = state.dragging_folder;
                if df
                    .peek()
                    .as_ref()
                    .and_then(|drag| drag.drop)
                    .is_some_and(|drop| drop.folder() == folder_id)
                    && let Some(drag) = df.write().as_mut()
                {
                    drag.drop = None;
                }
            }
            let seq = popup_seq.peek().wrapping_add(1);
            popup_seq.set(seq);
            spawn(async move {
                timer(FOLDER_POPUP_LEAVE_GRACE).await;
                let searching = sidebar_state.is_some_and(|s| *s.folder_search.peek() == Some(folder_id));
                if *popup_seq.peek() == seq && !*hovered.peek() && !*popup_hovered.peek() && !searching {
                    popup_open.set_if_modified(false);
                }
            });
        };

        // FLD-01: 250px searchable hover tabs popup (`#zen-folder-tabs-popup`): shown on collapsed folders in expanded
        // sidebar mode, and on every folder with tabs in collapsed icon-only sidebar mode.
        // Kept mounted while it closes, so its glass dematerializes (it pops in when it opens).
        let tabs_popup_shown = popup_open() && (folder_collapsed || self.collapsed_sidebar) && tab_count > 0;
        if !tabs_popup_shown && let Some(state) = sidebar_state {
            state.release_flyout(SidebarFlyout::Folder(folder_id));
        }
        let tabs_popup_mounted = crate::ui::kit::liquid::use_glass_linger(tabs_popup_shown);
        let tabs_popup = tabs_popup_mounted.then(|| FolderTabsPopup {
            folder_id,
            shown: tabs_popup_shown,
            tabs: self.deep_tabs.clone(),
            active_tab: self.active_tab,
            anchor: *header_anchor.read(),
            query: search_query,
            popup_open,
            popup_hovered,
            popup_seq,
            header_hovered: hovered,
        });

        let ghost = dragging
            .as_ref()
            .filter(|_| is_being_dragged)
            .map(|drag| FolderDragGhost {
                name: drag.name.clone(),
                x: drag.pointer_x,
                y: drag.pointer_y,
                can_drop: drag.drop.is_some(),
            });

        let on_sized = {
            let drag_ctx = drag_ctx.clone();
            let row_places = try_use_row_places();
            move |e: Event<SizedEventData>| {
                if let Some(ref places) = row_places {
                    places.set_row(FocusTarget::Folder(folder_id), e.area);
                }
                let rect = AnchorRect::from_area(e.area);
                header_anchor.set_if_modified(rect);
                if let Some(state) = sidebar_state {
                    state.set_folder_anchor(folder_id, rect);
                }
                if let Some(ref dnd) = drag_ctx {
                    dnd.register_folder(folder_id, crate::ui::dnd::RectBounds::from_area(e.area));
                }
            }
        };

        if self.collapsed_sidebar {
            return rect()
                .width(Size::fill())
                .center()
                .child(
                    rect()
                        .a11y_id(a11y_id)
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt(state_label)
                        .width(Size::px(38.0))
                        .height(Size::px(TAB_ROW_HEIGHT))
                        .corner_radius(CornerRadius::new_all(if self.floating {
                            999.0
                        } else {
                            TAB_ROW_RADIUS
                        }))
                        .background(bg)
                        .border(border)
                        .opacity(if is_being_dragged { 0.42 } else { 1.0 })
                        .center()
                        .cursor(CursorIcon::Pointer)
                        .on_sized(on_sized)
                        .on_pointer_over(on_enter_row)
                        .on_pointer_out(on_leave_row)
                        .on_pointer_move(on_pointer_move)
                        .on_pointer_down(on_pointer_down)
                        .on_global_pointer_move(on_global_pointer_move)
                        .on_global_pointer_up(on_global_pointer_up)
                        .on_press(on_press)
                        .on_mouse_down(on_mouse_down)
                        .child(folder_icon)
                        .maybe_child(hint_badge),
                )
                .maybe_child(tabs_popup)
                .maybe_child(ghost)
                .into_element();
        }

        // FLD-04: Hover Reset/Unload active tabs button when any child tab is loaded.
        let unload_core = core.clone();
        let unload_button = (hovered() && !is_renaming && has_loaded_child && !other_folder_dragging).then(|| {
            KitTooltip::new("Unload folder tabs").child(
                rect()
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt("Unload folder tabs")
                    .width(Size::px(20.0))
                    .height(Size::px(20.0))
                    .corner_radius(CornerRadius::new_all(5.0))
                    .background(if unload_hovered() {
                        palette.surface_pill
                    } else {
                        Color::TRANSPARENT
                    })
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(move |_| unload_hovered.set_if_modified(true))
                    .on_pointer_out(move |_| unload_hovered.set_if_modified(false))
                    .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        unload_core.invoke_or_log(Command::FolderUnloadTabs { folder_id });
                    })
                    .child(
                        rect()
                            .width(Size::px(10.0))
                            .height(Size::px(1.5))
                            .corner_radius(CornerRadius::new_all(1.0))
                            .background(if unload_hovered() {
                                palette.text
                            } else {
                                palette.text_muted
                            }),
                    ),
            )
        });

        // On hover the row's actions take the stack's place, so the name keeps its room.
        let stack = (folder_collapsed && tab_count > 0 && !is_renaming && unload_button.is_none()).then(|| {
            FolderFaviconStack {
                tabs: self.deep_tabs.iter().take(FOLDER_STACK_MAX).cloned().collect(),
                count: tab_count,
            }
        });

        // The name shrinks to fit so the chevron can sit right after it, as in the mockup, until the row runs out.
        let shown_icons = stack.as_ref().map_or(0, |s| s.tabs.len()) as f32;
        let stack_width = if stack.is_some() {
            shown_icons * 16.0 + (shown_icons - 1.0).max(0.0) * 3.0 + 6.0 + 7.0 * tab_count.to_string().len() as f32
        } else {
            0.0
        };
        let unload_width = if unload_button.is_some() { 20.0 } else { 0.0 };
        let gaps = 8.0 * (2.0 + f32::from(u8::from(stack.is_some())) + f32::from(u8::from(unload_button.is_some())));
        let name_max = (header_anchor.read().width - 14.0 - 18.0 - 12.0 - stack_width - unload_width - gaps).max(24.0);

        let center_el: Element = if is_renaming && let Some(state) = sidebar_state {
            InlineRenameField {
                draft: state.rename_draft,
                placeholder: "Folder name",
                on_commit: EventHandler::new({
                    let core = core.clone();
                    move |text: String| commit_rename(&core, state, RenameTarget::Folder(folder_id), text)
                }),
                on_cancel: EventHandler::new(move |_| {
                    state.cancel_rename();
                }),
                key: DiffKey::from(&("folder-rename", folder_id.0)),
            }
            .into_element()
        } else {
            rect()
                .width(Size::flex(1.0))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(5.0)
                .child(
                    label()
                        .text(self.folder.name.clone())
                        .max_width(Size::px(name_max))
                        .font_size(12.5)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(palette.text)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis),
                )
                .child(FolderChevron {
                    open: !folder_collapsed,
                    color: if hovered() { palette.text } else { palette.text_muted },
                })
                .into_element()
        };

        rect()
            .width(Size::fill())
            .child(
                rect()
                    .a11y_id(a11y_id)
                    .a11y_focusable(!is_renaming)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(state_label)
                    .width(Size::fill())
                    .height(Size::px(TAB_ROW_HEIGHT))
                    .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                    .spacing(8.0)
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .corner_radius(CornerRadius::new_all(TAB_ROW_RADIUS))
                    .background(bg)
                    .border(border)
                    .opacity(if is_being_dragged { 0.42 } else { 1.0 })
                    .cursor(CursorIcon::Pointer)
                    .on_sized(on_sized)
                    .on_pointer_over(on_enter_row)
                    .on_pointer_out(on_leave_row)
                    .on_pointer_move(on_pointer_move)
                    .on_pointer_down(on_pointer_down)
                    .on_global_pointer_move(on_global_pointer_move)
                    .on_global_pointer_up(on_global_pointer_up)
                    .on_press(on_press)
                    .on_mouse_down(on_mouse_down)
                    .child(folder_icon)
                    .child(center_el)
                    .maybe_child(unload_button)
                    .maybe_child(stack)
                    .maybe_child(hint_badge),
            )
            .maybe_child(tabs_popup)
            .maybe_child(ghost)
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// FLD-02 & FLD-03: Animated folder icon with 300ms `skewX(±16deg)` back/front flaps, custom icon support, and
/// active-tab dots morph when collapsed.
#[derive(Clone, PartialEq)]
struct AnimatedFolderIcon {
    custom_icon: String,
    is_open: bool,
    show_active_dots: bool,
    color: Color,
    key: DiffKey,
}

impl KeyExt for AnimatedFolderIcon {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for AnimatedFolderIcon {
    fn render(&self) -> impl IntoElement {
        let open_anim = use_animation_with_dependencies(&self.is_open, move |conf, open| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *open { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::FOLDER_FLAP)
                .ease(Ease::Out)
                .function(Function::Cubic)
        });

        let contrast = use_increase_contrast();
        let open_t = open_anim.get().value().clamp(0.0, 1.0);
        let color = self.color;
        let show_dots = self.show_active_dots && open_t < 0.25;

        if is_custom_folder_icon(&self.custom_icon) {
            let inner: Element = if is_emoji_icon(&self.custom_icon) {
                label()
                    .text(self.custom_icon.clone())
                    .font_size(13.5)
                    .color(color)
                    .into_element()
            } else {
                Icon::new(self.custom_icon.clone())
                    .size(IconSize::Regular)
                    .role(ThemeRole::Text)
                    .into_element()
            };
            return rect()
                .width(Size::px(18.0))
                .height(Size::px(18.0))
                .center()
                .child(inner)
                .into_element();
        }

        // The set's own folder (IconGuide.md: no drawings outside the set), its layers moving as it opens: the front
        // drops and tips open while the back lifts. Collapsed with live tabs inside, three dots are cut out of the
        // front, as details are in the filled style.
        let drawing = icon_entry("folder").and_then(|entry| icon_drawing(entry, IconSize::Regular));
        let colour = Color4f::new(
            color.r() as f32 / 255.0,
            color.g() as f32 / 255.0,
            color.b() as f32 / 255.0,
            color.a() as f32 / 255.0,
        );
        rect()
            .width(Size::px(18.0))
            .height(Size::px(18.0))
            .interactive(Interactive::No)
            .background(Fill::Callback(RenderCallback::new(move |ctx| {
                let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
                    return;
                };
                let Some(drawing) = drawing.as_ref() else {
                    return;
                };
                let size = IconSize::Regular.px();
                let (w, h) = (ctx.size.width, ctx.size.height);
                canvas.save();
                canvas.translate(((w - size) / 2.0, (h - size) / 2.0));
                canvas.save_layer(&Default::default());
                let style = IconStyle {
                    hide_secondary: contrast,
                    ..IconStyle::mono(colour)
                };
                let fx = move |layer: &IconLayer| match layer.role {
                    LayerRole::Front => LayerFx {
                        offset: (0.04 * open_t, 0.07 * open_t),
                        stretch: 1.0 - 0.22 * open_t,
                        rotate: -6.0 * open_t,
                        ..LayerFx::default()
                    },
                    LayerRole::Secondary | LayerRole::Primary => LayerFx {
                        offset: (-0.02 * open_t, -0.03 * open_t),
                        ..LayerFx::default()
                    },
                    _ => LayerFx::default(),
                };
                paint_icon(canvas, drawing, size, &style, Some(&fx));
                if show_dots {
                    let mut cut = sk::Paint::default();
                    cut.set_anti_alias(true);
                    cut.set_blend_mode(sk::BlendMode::DstOut);
                    for dx in [0.33_f32, 0.5, 0.67] {
                        canvas.draw_circle(sk::Point::new(dx * size, 0.6 * size), 0.075 * size, &cut);
                    }
                }
                canvas.restore();
                canvas.restore();
            })))
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// FLD-01: 250px searchable hover popup listing all tabs inside a collapsed folder (`#zen-folder-tabs-popup`).
#[derive(Clone, PartialEq)]
struct FolderTabsPopup {
    folder_id: FolderId,
    shown: bool,
    tabs: Vec<Tab>,
    active_tab: Option<TabId>,
    anchor: AnchorRect,
    query: State<String>,
    popup_open: State<bool>,
    popup_hovered: State<bool>,
    popup_seq: State<u64>,
    header_hovered: State<bool>,
}

impl Component for FolderTabsPopup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let search_a11y = use_hook(AccessibilityId::new_unique);
        let sidebar_state = try_use_sidebar_state();
        let folder_id = self.folder_id;
        let searching = self.shown && sidebar_state.is_some_and(|s| *s.folder_search.read() == Some(folder_id));
        // The row `Enter` opens, moved with the arrows while searching.
        let mut selected = use_state(|| 0usize);
        let mut scroll = use_scroll_controller(ScrollConfig::default);

        let query_text = self.query.read().trim().to_ascii_lowercase();
        let filtered: Vec<&Tab> = self
            .tabs
            .iter()
            .filter(|tab| {
                query_text.is_empty()
                    || tab.display_title().to_ascii_lowercase().contains(&query_text)
                    || tab.url.to_ascii_lowercase().contains(&query_text)
            })
            .collect();

        let root_size = *Platform::get().current_window().root_size.read();
        let win_w = root_size.width.max(400.0);
        let win_h = root_size.height.max(300.0);
        let list_h = if filtered.is_empty() {
            48.0
        } else {
            (filtered.len() as f32 * 40.0 + (filtered.len().saturating_sub(1)) as f32 * 2.0 + 8.0).min(263.0)
        };
        let popup_h = 37.0 + list_h;
        let est_h = popup_h;
        let cursor = (*selected.read()).min(filtered.len().saturating_sub(1));
        let found: Vec<TabId> = filtered.iter().map(|tab| tab.id).collect();
        let content_h = filtered.len() as f32 * 42.0 + 6.0;

        use_side_effect_with_deps(&query_text, move |_| selected.set_if_modified(0));
        use_side_effect_with_deps(&(cursor, searching), move |&(cursor, searching)| {
            if searching {
                scroll_item_into_view(&mut scroll, 4.0 + cursor as f32 * 42.0, 40.0, list_h, content_h);
            }
        });
        use_side_effect_with_deps(&self.shown, move |&shown| {
            if !shown && let Some(state) = sidebar_state {
                state.end_folder_search(folder_id);
            }
        });
        use_drop(move || {
            if let Some(state) = sidebar_state {
                state.end_folder_search(folder_id);
            }
        });
        // Prefer placing beside the sidebar folder row when space allows.
        let anchor_right = self.anchor.x + self.anchor.width;
        let side_x = if anchor_right + 10.0 + FOLDER_POPUP_WIDTH <= win_w - 8.0 {
            anchor_right + 10.0
        } else if self.anchor.x - 10.0 - FOLDER_POPUP_WIDTH >= 8.0 {
            self.anchor.x - 10.0 - FOLDER_POPUP_WIDTH
        } else {
            self.anchor.x.clamp(8.0, (win_w - FOLDER_POPUP_WIDTH - 8.0).max(8.0))
        };
        let side_y = self.anchor.y.clamp(8.0, (win_h - est_h - 8.0).max(8.0));
        if self.shown
            && let Some(state) = sidebar_state
        {
            let mut keep_clear = state.flyout_area.0;
            keep_clear.set_if_modified(Some(AnchorRect {
                x: side_x,
                y: side_y,
                width: FOLDER_POPUP_WIDTH,
                height: popup_h,
            }));
        }

        let mut popup_open = self.popup_open;
        let mut popup_hovered = self.popup_hovered;
        let mut popup_seq = self.popup_seq;
        let header_hovered = self.header_hovered;
        let active_tab = self.active_tab;

        let rows: Vec<Element> = if filtered.is_empty() {
            vec![
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(16.0, 8.0, 16.0, 8.0))
                    .center()
                    .child(
                        label()
                            .text("No matching tabs")
                            .font_size(11.5)
                            .color(palette.text_muted),
                    )
                    .into_element(),
            ]
        } else {
            let ring = theme.color(if core.model().read().vim_mode_enabled {
                ThemeRole::ModeExplorer
            } else {
                ThemeRole::Accent
            });
            filtered
                .into_iter()
                .enumerate()
                .map(|(row, tab)| {
                    let tab_id = tab.id;
                    let is_active = active_tab == Some(tab_id);
                    let click_core = core.clone();
                    rect()
                        .key(tab_id.0)
                        .a11y_role(AccessibilityRole::MenuItem)
                        .a11y_alt(tab.display_title())
                        .width(Size::fill())
                        .height(Size::px(40.0))
                        .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                        .spacing(8.0)
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .corner_radius(CornerRadius::new_all(6.0))
                        .background(if is_active {
                            palette.tab_selected_bg
                        } else {
                            Color::TRANSPARENT
                        })
                        .border(if searching && row == cursor {
                            Border::new().width(2.0).alignment(BorderAlignment::Inner).fill(ring)
                        } else {
                            Border::new().width(0.0).fill(Color::TRANSPARENT)
                        })
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            popup_open.set(false);
                            click_core.invoke_or_log(Command::TabActivate { tab_id });
                        })
                        .child(TabFavicon::new(tab.favicon_image.clone(), tab.favicon.clone()).tile(18.0, 11.0, 4.5))
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .spacing(1.0)
                                .child(
                                    label()
                                        .text(tab.display_title())
                                        .font_size(12.0)
                                        .font_weight(FontWeight::MEDIUM)
                                        .color(palette.text)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                )
                                .child(
                                    label()
                                        .text(tab.url.clone())
                                        .font_size(10.0)
                                        .color(palette.text_muted)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                ),
                        )
                        .into_element()
                })
                .collect()
        };

        let open_core = core.clone();
        let dismiss_core = core.clone();
        let mut query = self.query;
        let search_field: Element = if searching && let Some(state) = sidebar_state {
            let on_key = move |e: Event<KeyboardEventData>| {
                e.stop_propagation();
                let ctrl = e.modifiers.contains(Modifiers::CONTROL);
                let step = match &e.key {
                    Key::Named(NamedKey::ArrowDown) => 1,
                    Key::Named(NamedKey::ArrowUp) => -1,
                    Key::Named(NamedKey::Tab) if e.modifiers.contains(Modifiers::SHIFT) => -1,
                    Key::Named(NamedKey::Tab) => 1,
                    Key::Character(c) if ctrl && (c.eq_ignore_ascii_case("n") || c.eq_ignore_ascii_case("j")) => 1,
                    Key::Character(c) if ctrl && (c.eq_ignore_ascii_case("p") || c.eq_ignore_ascii_case("k")) => -1,
                    Key::Named(NamedKey::Escape) => {
                        e.prevent_default();
                        query.set(String::new());
                        state.end_folder_search(folder_id);
                        return false;
                    }
                    Key::Named(NamedKey::Enter) => {
                        e.prevent_default();
                        // The rows as typed by now, which the list may not have redrawn yet.
                        if let Some(tab_id) = found.get(cursor).copied() {
                            state.end_folder_search(folder_id);
                            popup_open.set(false);
                            let in_explorer = is_explorer_active(&open_core.model().peek());
                            if in_explorer {
                                open_core.invoke_or_log(Command::ExplorerClose);
                            }
                            open_core.invoke_or_log(Command::TabActivate { tab_id });
                        }
                        return false;
                    }
                    _ => return true,
                };
                e.prevent_default();
                if !found.is_empty() {
                    let next = (cursor as isize + step).rem_euclid(found.len() as isize);
                    selected.set(next as usize);
                }
                false
            };
            TextField::new(self.query)
                .a11y_id(search_a11y)
                .auto_focus(true)
                .placeholder("Search tabs...")
                .width(Size::flex(1.0))
                .color(palette.text)
                .placeholder_color(palette.text_muted)
                .on_pre_key_down(on_key)
                .on_blur(move |_| state.end_folder_search(folder_id))
                .into_element()
        } else {
            let typed = self.query.read().clone();
            let key_hint = {
                let model = core.model().read();
                is_explorer_cursor(&model, &FocusTarget::Folder(folder_id))
            };
            rect()
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt("Search tabs")
                .width(Size::flex(1.0))
                .height(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .cursor(CursorIcon::Text)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if let Some(state) = sidebar_state {
                        state.start_folder_search(folder_id);
                    }
                })
                .child(
                    label()
                        .width(Size::flex(1.0))
                        .color(if typed.is_empty() {
                            palette.text_muted
                        } else {
                            palette.text
                        })
                        .text(if typed.is_empty() {
                            "Search tabs...".to_string()
                        } else {
                            typed
                        })
                        .max_lines(1),
                )
                .maybe_child(key_hint.then(|| KeyLabel::new("i")))
                .into_element()
        };

        rect()
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .position(Position::new_global().left(side_x).top(side_y))
            .width(Size::px(FOLDER_POPUP_WIDTH))
            .height(Size::px(popup_h))
            .child(
                surface_glass(14.0)
                    .width(Size::px(FOLDER_POPUP_WIDTH))
                    .height(Size::px(popup_h))
                    .shown(self.shown)
                    .child(
                        rect()
                            .width(Size::px(FOLDER_POPUP_WIDTH))
                            .height(Size::px(popup_h))
                            .corner_radius(CornerRadius::new_all(10.0))
                            .overflow(Overflow::Clip)
                            .on_pointer_over(move |_| popup_hovered.set_if_modified(true))
                            .on_pointer_out(move |_| {
                                popup_hovered.set_if_modified(false);
                                if searching {
                                    return;
                                }
                                let seq = popup_seq.peek().wrapping_add(1);
                                popup_seq.set(seq);
                                spawn(async move {
                                    timer(FOLDER_POPUP_LEAVE_GRACE).await;
                                    if *popup_seq.peek() == seq && !*popup_hovered.peek() && !*header_hovered.peek() {
                                        popup_open.set_if_modified(false);
                                    }
                                });
                            })
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                                // The explorer closes the list by moving off the folder, and a search field takes
                                // its own `Escape` first.
                                let held = searching || is_explorer_active(&dismiss_core.model().peek());
                                if !held && matches!(e.key, Key::Named(NamedKey::Escape)) {
                                    popup_open.set_if_modified(false);
                                }
                            })
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .height(Size::px(36.0))
                                    .padding(Gaps::new(0.0, 8.0, 0.0, 10.0))
                                    .spacing(6.0)
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .cross_align(Alignment::center())
                                    .child(Icon::new("search").size(IconSize::Regular).role(ThemeRole::TextMuted))
                                    .child(search_field),
                            )
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .height(Size::px(1.0))
                                    .background(palette.divider),
                            )
                            .child(
                                ScrollView::new_controlled(scroll)
                                    .width(Size::fill())
                                    .height(Size::px(list_h))
                                    .child(
                                        rect()
                                            .width(Size::fill())
                                            .padding(Gaps::new_all(4.0))
                                            .spacing(2.0)
                                            .children(rows),
                                    ),
                            ),
                    ),
            )
    }
}
