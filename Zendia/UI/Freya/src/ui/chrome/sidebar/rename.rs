/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The pending tab, folder or space rename, and the floating box that takes it when no row draws a field: the
//! collapsed rail, essential tiles and tabs tucked inside a closed folder.

use crate::ui::chrome::layout::ChromePalette;
use crate::ui::chrome::menus::AnchorRect;
use crate::ui::chrome::sidebar::state::{SidebarFlyout, SidebarViewState, try_use_sidebar_state};
use crate::ui::chrome::sidebar::tab_row::InlineRenameField;
use crate::ui::core_view::{CoreView, use_core};
use crate::ui::kit::liquid::surface_glass;
use crate::ui::kit::use_surface_theme;
use crate::ui::theme::POPUP_OVERLAY_LEVEL;
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{BrowserModel, FolderId, SpaceId, TabId};

const BOX_WIDTH: f32 = 220.0;
const BOX_HEIGHT: f32 = 56.0;
const BOX_GAP: f32 = 10.0;
/// Time the rows get to mount their own field before the floating box takes over.
const INLINE_FIELD_GRACE: Duration = Duration::from_millis(50);

/// What is being renamed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RenameTarget {
    Tab(TabId),
    Folder(FolderId),
    Space(SpaceId),
}

impl RenameTarget {
    fn label(self) -> &'static str {
        match self {
            Self::Tab(_) => "Tab title",
            Self::Folder(_) => "Folder name",
            Self::Space(_) => "Space name",
        }
    }
}

/// Ends the rename and applies `text`. An empty name leaves a folder or space as it was; a tab takes it as a reset.
pub fn commit_rename(core: &CoreView, state: SidebarViewState, target: RenameTarget, text: String) {
    state.cancel_rename();
    let name = text.trim().to_string();
    match target {
        RenameTarget::Tab(tab_id) => {
            state.trigger_rename_pulse(tab_id);
            core.invoke_or_log(Command::TabRename {
                tab_id: Some(tab_id),
                title: text,
            });
        }
        RenameTarget::Folder(folder_id) if !name.is_empty() => {
            core.invoke_or_log(Command::FolderRename { folder_id, name });
        }
        RenameTarget::Space(space_id) if !name.is_empty() => {
            core.invoke_or_log(Command::SpaceRename { space_id, name });
        }
        RenameTarget::Folder(_) | RenameTarget::Space(_) => {}
    }
}

/// Context of the floating box, so its own field isn't taken for a row's.
#[derive(Clone, Copy, PartialEq)]
struct InFloatingRename;

/// Counts a row's rename field as mounted, which keeps the floating box away.
pub fn use_inline_rename_presence() {
    let counted = use_hook(|| {
        let state = try_use_sidebar_state()?;
        if try_consume_context::<InFloatingRename>().is_some() {
            return None;
        }
        let mut fields = state.inline_rename_fields;
        *fields.write() += 1;
        Some(fields)
    });
    use_drop(move || {
        if let Some(mut fields) = counted {
            let left = fields.peek().saturating_sub(1);
            fields.set(left);
        }
    });
}

/// The row the box stands beside: the renamed item's own, or what hides it.
fn rename_anchor(state: SidebarViewState, model: &BrowserModel, target: RenameTarget) -> AnchorRect {
    let found = match target {
        RenameTarget::Tab(tab_id) => {
            let hidden_in = model
                .tab(tab_id)
                .and_then(|tab| tab.folder_id)
                .filter(|id| model.active_tab != Some(tab_id) && model.folder(*id).is_some_and(|f| f.collapsed));
            match hidden_in {
                Some(folder_id) => state.folder_anchor(folder_id),
                None => state.tab_anchor(tab_id),
            }
        }
        RenameTarget::Folder(folder_id) => state.folder_anchor(folder_id),
        RenameTarget::Space(space_id) => state.space_anchor(space_id),
    };
    found.unwrap_or_else(|| {
        let (x, y, width, _) = state.sidebar_bounds.peek().unwrap_or_default();
        AnchorRect {
            x,
            y,
            width,
            height: BOX_HEIGHT,
        }
    })
}

/// Mounted once in the sidebar frame.
#[derive(Clone, PartialEq)]
pub struct FloatingRename;

impl Component for FloatingRename {
    fn render(&self) -> impl IntoElement {
        use_provide_context(|| InFloatingRename);
        let core = use_core();
        let theme = use_surface_theme();
        let palette = ChromePalette::for_theme(&theme);
        let state = try_use_sidebar_state();
        let mut shown_for = use_state(|| None::<RenameTarget>);
        let mut wait_seq = use_state(|| 0u64);

        let target = state.and_then(|s| {
            let tab = (*s.renaming_tab.read()).map(RenameTarget::Tab);
            let folder = (*s.renaming_folder.read()).map(RenameTarget::Folder);
            let space = (*s.renaming_space.read()).map(RenameTarget::Space);
            tab.or(folder).or(space)
        });
        let no_field = state.is_some_and(|s| *s.inline_rename_fields.read() == 0);

        use_side_effect_with_deps(&(target, no_field), move |&(target, no_field)| {
            let seq = wait_seq.peek().wrapping_add(1);
            wait_seq.set(seq);
            let Some(state) = state else {
                return;
            };
            let Some(target) = target.filter(|_| no_field) else {
                shown_for.set_if_modified(None);
                state.release_flyout(SidebarFlyout::Rename);
                return;
            };
            spawn(async move {
                timer(INLINE_FIELD_GRACE).await;
                if *wait_seq.peek() == seq && *state.inline_rename_fields.peek() == 0 {
                    state.claim_flyout(SidebarFlyout::Rename);
                    shown_for.set(Some(target));
                }
            });
        });
        use_drop(move || {
            if let Some(state) = state {
                state.release_flyout(SidebarFlyout::Rename);
            }
        });

        let shown = (*shown_for.read()).filter(|shown| Some(*shown) == target);
        let Some((state, target)) = state.zip(shown) else {
            // Out of the flow, so the islands keep their spacing.
            return rect().position(Position::new_absolute()).into_element();
        };

        let anchor = rename_anchor(
            state,
            &core.read_slices(crate::ui::core_view::SliceMask::TABS | crate::ui::core_view::SliceMask::SPACES),
            target,
        );
        let window = *Platform::get().current_window().root_size.read();
        let (win_w, win_h) = (window.width.max(400.0), window.height.max(300.0));
        let right = anchor.x + anchor.width + BOX_GAP;
        let x = if right + BOX_WIDTH <= win_w - 8.0 {
            right
        } else {
            (anchor.x - BOX_GAP - BOX_WIDTH).max(8.0)
        };
        let y = (anchor.y + (anchor.height - BOX_HEIGHT) * 0.5).clamp(8.0, (win_h - BOX_HEIGHT - 8.0).max(8.0));
        let mut keep_clear = state.flyout_area.0;
        keep_clear.set_if_modified(Some(AnchorRect {
            x,
            y,
            width: BOX_WIDTH,
            height: BOX_HEIGHT,
        }));

        let commit_core = core.clone();
        rect()
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .position(Position::new_global().left(x).top(y))
            .width(Size::px(BOX_WIDTH))
            .height(Size::px(BOX_HEIGHT))
            .child(
                surface_glass(14.0)
                    .width(Size::px(BOX_WIDTH))
                    .height(Size::px(BOX_HEIGHT))
                    .child(
                        rect()
                            .width(Size::px(BOX_WIDTH))
                            .height(Size::px(BOX_HEIGHT))
                            .padding(Gaps::new(8.0, 12.0, 8.0, 12.0))
                            .spacing(4.0)
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .child(label().text(target.label()).font_size(10.0).color(palette.text_muted))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .child(InlineRenameField {
                                        draft: state.rename_draft,
                                        placeholder: target.label(),
                                        on_commit: EventHandler::new(move |text: String| {
                                            commit_rename(&commit_core, state, target, text);
                                        }),
                                        on_cancel: EventHandler::new(move |_| state.cancel_rename()),
                                        key: DiffKey::from(&("floating-rename", format!("{target:?}"))),
                                    }),
                            ),
                    ),
            )
            .into_element()
    }
}
