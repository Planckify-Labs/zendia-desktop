/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Gallery section showcasing cross-boundary drag-and-drop surfaces: tab-list insertion, load-in-tab,
//! space-icon dwell hover, split-edge drop zone, address-bar drop highlight, page file-drop hover feedback,
//! and outgoing drags from Downloads and History.

use crate::gallery::registry::GalleryCore;
use crate::ui::chrome::WindowShell;
use crate::ui::chrome::sidebar::{SidebarViewState, try_use_sidebar_state};
use crate::ui::core_view::use_core;
use crate::ui::dnd::{
    ActiveDragSession, DragContextState, DragSourceOrigin, RectBounds, ResolvedDropHit, try_use_drag_context,
};
use crate::ui::kit::{Icon, IconSize, KitChip, Pill, surface_glass};
use crate::ui::library::try_use_library_state;
use crate::ui::liquid_glass::GlassVariant;
use crate::ui::page::{PageArea, PaneMode};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::path::PathBuf;
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::dnd::{DragPayload, DropTarget};
use zendia_browser_core::library::LibrarySection;
use zendia_browser_core::model::{DownloadId, HistoryEntryId, SpaceId, TabId, TabMoveTarget};
use zendia_browser_core::split::DropZone;
use zendia_module_api::ui::UiTone;

const DOCS_TAB: TabId = TabId(12);
const SECOND_TAB: TabId = TabId(11);

#[derive(Clone)]
pub struct DndSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for DndSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for DndSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl DndSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

fn configure_fixture(state_id: &str, gallery_core: &GalleryCore, sidebar_state: Option<SidebarViewState>) {
    if let Some(state) = sidebar_state {
        state.reset();
    }
    let stub = gallery_core.stub();
    let mut model = super::gallery_sample_model();
    model.theme = stub.model().theme.clone();
    model.active_tab = Some(DOCS_TAB);
    if let Some(window) = model.windows.first_mut() {
        window.active_tab = Some(DOCS_TAB);
    }
    if let Some(space) = model.spaces.iter_mut().find(|s| s.id == SpaceId(1)) {
        space.last_active_tab = Some(DOCS_TAB);
    }
    if let Some(tab) = model.tabs.iter_mut().find(|t| t.id == DOCS_TAB) {
        tab.url = "https://docs.zendia.dev/guides/drag-and-drop".to_string();
        tab.title = "Drag & Drop Reference".to_string();
    }
    if let Some(tab) = model.tabs.iter_mut().find(|t| t.id == SECOND_TAB) {
        tab.url = "https://zendia.dev/changelog".to_string();
        tab.title = "Release Changelog".to_string();
    }
    let _ = state_id;
    stub.replace_model(model);
}

fn build_preview_session(state_id: &str, stage: RectBounds, dnd: Option<&DragContextState>) -> ActiveDragSession {
    let sx = stage.x;
    let sy = stage.y;
    let sw = stage.width.max(720.0);
    let sh = stage.height.max(460.0);
    // Gallery's `gallery_sample_model()` defaults to `SidebarSide::Right` (240px wide).
    let sidebar_w = 240.0_f32;
    let sb_x = sx + sw - sidebar_w;
    let page_w = (sw - sidebar_w).max(200.0);
    let measured = dnd.map(DragContextState::rects_snapshot);

    match state_id {
        "drop-tab-list" => {
            let row_rect = measured
                .as_ref()
                .and_then(|r| r.tab_rows.get(&SECOND_TAB).map(|row| row.bounds))
                .unwrap_or(RectBounds {
                    x: sb_x + 12.0,
                    y: sy + 392.0,
                    width: sidebar_w - 24.0,
                    height: 36.0,
                });
            ActiveDragSession {
                source: DragSourceOrigin::External,
                payload: DragPayload::Link {
                    url: "https://docs.zendia.dev/extensions".to_string(),
                    title: Some("Zendia Extensions Guide".to_string()),
                },
                extra_urls: Vec::new(),
                is_pending_external: false,
                pointer_x: row_rect.x + 10.0,
                pointer_y: row_rect.y - 6.0,
                hovered: Some(ResolvedDropHit {
                    target: DropTarget::TabList {
                        target: TabMoveTarget::Normal {
                            space_id: Some(SpaceId(1)),
                            index: 2,
                        },
                    },
                    highlight_rect: row_rect,
                    insertion_line_y: Some(row_rect.y),
                    page_view_id: None,
                    action: None,
                    hint: "Open new tab here".to_string(),
                }),
                external_target_accepted: false,
                outside_source_window: false,
                is_gallery_preview: true,
                source_view_id: None,
                inside_by_compositor: false,
            }
        }
        "drop-tab-load" => {
            let row_rect = measured
                .as_ref()
                .and_then(|r| r.tab_rows.get(&SECOND_TAB).map(|row| row.bounds))
                .unwrap_or(RectBounds {
                    x: sb_x + 12.0,
                    y: sy + 392.0,
                    width: sidebar_w - 24.0,
                    height: 36.0,
                });
            ActiveDragSession {
                source: DragSourceOrigin::External,
                payload: DragPayload::Link {
                    url: "https://rust-lang.org/learn".to_string(),
                    title: Some("Learn Rust".to_string()),
                },
                extra_urls: Vec::new(),
                is_pending_external: false,
                pointer_x: row_rect.x + 10.0,
                pointer_y: row_rect.y + row_rect.height * 0.5,
                hovered: Some(ResolvedDropHit {
                    target: DropTarget::Tab { tab_id: SECOND_TAB },
                    highlight_rect: row_rect,
                    insertion_line_y: None,
                    page_view_id: None,
                    action: None,
                    hint: "Load in tab".to_string(),
                }),
                external_target_accepted: false,
                outside_source_window: false,
                is_gallery_preview: true,
                source_view_id: None,
                inside_by_compositor: false,
            }
        }
        "drop-space-icon" => {
            let space_rect = measured
                .as_ref()
                .and_then(|r| r.space_icons.get(&SpaceId(2)).copied())
                .unwrap_or(RectBounds {
                    x: sb_x + sidebar_w * 0.52,
                    y: sy + sh - 38.0,
                    width: 28.0,
                    height: 28.0,
                });
            ActiveDragSession {
                source: DragSourceOrigin::External,
                payload: DragPayload::Link {
                    url: "https://linear.app/zendia/roadmap".to_string(),
                    title: Some("Q4 Roadmap".to_string()),
                },
                extra_urls: Vec::new(),
                is_pending_external: false,
                pointer_x: space_rect.x,
                pointer_y: space_rect.y - 6.0,
                hovered: Some(ResolvedDropHit {
                    target: DropTarget::SpaceIcon { space_id: SpaceId(2) },
                    highlight_rect: space_rect,
                    insertion_line_y: None,
                    page_view_id: None,
                    action: None,
                    hint: "Open in Work · 500 ms dwell".to_string(),
                }),
                external_target_accepted: false,
                outside_source_window: false,
                is_gallery_preview: true,
                source_view_id: None,
                inside_by_compositor: false,
            }
        }
        "drop-split-edge" => {
            let page_rect = RectBounds {
                x: sx + 8.0,
                y: sy + 8.0,
                width: (page_w - 12.0).max(200.0),
                height: (sh - 16.0).max(200.0),
            };
            ActiveDragSession {
                source: DragSourceOrigin::External,
                payload: DragPayload::Link {
                    url: "https://developer.mozilla.org/en-US/docs/Web/API/HTML_Drag_and_Drop_API".to_string(),
                    title: Some("MDN Drag and Drop API".to_string()),
                },
                extra_urls: Vec::new(),
                is_pending_external: false,
                pointer_x: page_rect.x + page_rect.width - 280.0,
                pointer_y: page_rect.y + page_rect.height * 0.44,
                hovered: Some(ResolvedDropHit {
                    target: DropTarget::SplitEdge {
                        target_tab_id: DOCS_TAB,
                        zone: DropZone::Right,
                    },
                    highlight_rect: page_rect,
                    insertion_line_y: None,
                    page_view_id: None,
                    action: None,
                    hint: "Split right".to_string(),
                }),
                external_target_accepted: false,
                outside_source_window: false,
                is_gallery_preview: true,
                source_view_id: None,
                inside_by_compositor: false,
            }
        }
        "drop-address-bar" => {
            let addr_rect = measured.as_ref().and_then(|r| r.address_bar).unwrap_or(RectBounds {
                x: sb_x + 12.0,
                y: sy + 44.0,
                width: sidebar_w - 24.0,
                height: 34.0,
            });
            ActiveDragSession {
                source: DragSourceOrigin::External,
                payload: DragPayload::Text {
                    text: "rust async drag and drop".to_string(),
                },
                extra_urls: Vec::new(),
                is_pending_external: false,
                pointer_x: addr_rect.x + 8.0,
                pointer_y: addr_rect.y + addr_rect.height * 0.5,
                hovered: Some(ResolvedDropHit {
                    target: DropTarget::AddressBar,
                    highlight_rect: addr_rect,
                    insertion_line_y: None,
                    page_view_id: None,
                    action: None,
                    hint: "Navigate or search".to_string(),
                }),
                external_target_accepted: false,
                outside_source_window: false,
                is_gallery_preview: true,
                source_view_id: None,
                inside_by_compositor: false,
            }
        }
        "drop-page-hover" => {
            let page_rect = RectBounds {
                x: sx + 8.0,
                y: sy + 8.0,
                width: (page_w - 12.0).max(200.0),
                height: (sh - 16.0).max(200.0),
            };
            ActiveDragSession {
                source: DragSourceOrigin::External,
                payload: DragPayload::Files {
                    paths: vec![PathBuf::from("/home/demo/Documents/architecture-review.pdf")],
                },
                extra_urls: Vec::new(),
                is_pending_external: false,
                pointer_x: page_rect.x + page_rect.width * 0.42,
                pointer_y: page_rect.y + page_rect.height * 0.46,
                hovered: Some(ResolvedDropHit {
                    target: DropTarget::Page { tab_id: DOCS_TAB },
                    highlight_rect: page_rect,
                    insertion_line_y: None,
                    page_view_id: None,
                    action: None,
                    hint: "Drop file on page".to_string(),
                }),
                external_target_accepted: false,
                outside_source_window: false,
                is_gallery_preview: true,
                source_view_id: None,
                inside_by_compositor: false,
            }
        }
        "drag-download-out" => ActiveDragSession {
            source: DragSourceOrigin::Internal,
            payload: DragPayload::Download {
                download_id: DownloadId(1),
                path: PathBuf::from("/home/demo/Downloads/zendia-release-notes.pdf"),
                url: "https://zendia.dev/files/zendia-release-notes.pdf".to_string(),
                filename: "zendia-release-notes.pdf".to_string(),
            },
            extra_urls: Vec::new(),
            is_pending_external: false,
            pointer_x: sx + sw * 0.48,
            pointer_y: sy + sh * 0.36,
            hovered: None,
            external_target_accepted: true,
            outside_source_window: true,
            is_gallery_preview: true,
            source_view_id: None,
            inside_by_compositor: false,
        },
        _ => ActiveDragSession {
            source: DragSourceOrigin::Internal,
            payload: DragPayload::HistoryEntry {
                entry_id: HistoryEntryId(1),
                url: "https://zendia.dev/changelog".to_string(),
                title: "Release Changelog".to_string(),
            },
            extra_urls: Vec::new(),
            is_pending_external: false,
            pointer_x: sx + sw * 0.48,
            pointer_y: sy + sh * 0.36,
            hovered: None,
            external_target_accepted: true,
            outside_source_window: true,
            is_gallery_preview: true,
            source_view_id: None,
            inside_by_compositor: false,
        },
    }
}

fn summary_for_state(state_id: &str) -> &'static str {
    match state_id {
        "drop-tab-list" => "Incoming Link -> Tab List Insertion (new tab at index)",
        "drop-tab-load" => "Incoming Link -> Existing Tab Row (middle 50% loads in tab)",
        "drop-space-icon" => "Incoming Link -> Space Icon (500 ms zen.tabs.dnd-switch-space-delay)",
        "drop-split-edge" => "Incoming Link -> Split Edge (DropZone::Right)",
        "drop-address-bar" => "Incoming Text -> Address Bar (navigate or search)",
        "drop-page-hover" => "Incoming File -> Web Page Hover Feedback (DragStart / DragMove / DragEnd)",
        "drag-download-out" => "Outgoing Download File -> External App (application/x-moz-file + text/uri-list)",
        "drag-history-link" => "Outgoing History Link -> External App (text/x-moz-url + text/uri-list + text/plain)",
        _ => "Drag & Drop Across Boundaries",
    }
}

impl Component for DndSection {
    fn render_key(&self) -> DiffKey {
        self.key.clone().or(DiffKey::from(&self.state_id))
    }

    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let sidebar_state = try_use_sidebar_state();
        let library_state = try_use_library_state();
        let drag_ctx: Option<DragContextState> = try_use_drag_context();

        let mut applied_state = use_state(String::new);
        let mut stage_bounds = use_state(|| RectBounds {
            x: 268.0,
            y: 120.0,
            width: 960.0,
            height: 620.0,
        });

        use_drop({
            let drag_ctx = drag_ctx.clone();
            move || {
                if let Some(ref dnd) = drag_ctx {
                    dnd.set_gallery_preview(None);
                }
                if let Some(lib) = library_state {
                    let mut open = lib.open;
                    open.set_if_modified(false);
                    let mut pinned = lib.pinned_progress;
                    pinned.set_if_modified(None);
                }
            }
        });

        if *applied_state.peek() != self.state_id {
            applied_state.set(self.state_id.clone());
            configure_fixture(&self.state_id, &self.gallery_core, sidebar_state);
            if let Some(lib) = library_state {
                let mut open = lib.open;
                let mut section = lib.section;
                let mut pinned = lib.pinned_progress;
                match self.state_id.as_str() {
                    "drag-download-out" => {
                        section.set(LibrarySection::Downloads);
                        open.set(true);
                        pinned.set(Some(1.0));
                    }
                    "drag-history-link" => {
                        section.set(LibrarySection::History);
                        open.set(true);
                        pinned.set(Some(1.0));
                    }
                    _ => {
                        open.set_if_modified(false);
                        pinned.set_if_modified(None);
                    }
                }
            }
        }

        let current_stage = *stage_bounds.read();
        let preview = build_preview_session(&self.state_id, current_stage, drag_ctx.as_ref());
        if let Some(ref dnd) = drag_ctx
            && dnd.session.peek().as_ref() != Some(&preview)
        {
            dnd.set_gallery_preview(Some(preview.clone()));
        }

        let active_url = {
            let model = core.model().read();
            model.active_tab().map(|t| t.url.clone()).unwrap_or_default()
        };
        let mut location = use_state(|| active_url.clone());
        let location_a11y_id = use_hook(AccessibilityId::new_unique);
        if *location.peek() != active_url {
            location.set(active_url);
        }

        let page_drop_hint = (self.state_id == "drop-page-hover").then(|| "Drop file on page".to_string());
        let page_el: Element = if let Some(hint) = page_drop_hint {
            let accent = theme.color(ThemeRole::Accent);
            rect()
                .width(Size::fill())
                .height(Size::fill())
                .child(PageArea::new(PaneMode::Placeholder))
                .child(
                    rect()
                        .position(Position::new_absolute().left(0.0).top(0.0))
                        .width(Size::percent(100.0))
                        .height(Size::percent(100.0))
                        .interactive(Interactive::No)
                        .border(
                            Border::new()
                                .width(2.0)
                                .alignment(BorderAlignment::Inner)
                                .fill(accent.with_a(180)),
                        )
                        .child(
                            rect()
                                .position(Position::new_absolute().left(0.0).bottom(24.0))
                                .width(Size::percent(100.0))
                                .direction(Direction::Horizontal)
                                .main_align(Alignment::center())
                                .cross_align(Alignment::center())
                                .interactive(Interactive::No)
                                .child(
                                    surface_glass(999.0)
                                        .variant(GlassVariant::Default)
                                        .elevated(true)
                                        .optical(true)
                                        .adaptive(false)
                                        .pops_in(false)
                                        .child(
                                            rect()
                                                .padding(Gaps::new(7.0, 14.0, 7.0, 14.0))
                                                .direction(Direction::Horizontal)
                                                .cross_align(Alignment::center())
                                                .spacing(8.0)
                                                .child(
                                                    Icon::new("downloads")
                                                        .size(IconSize::Regular)
                                                        .role(ThemeRole::Accent),
                                                )
                                                .child(
                                                    label()
                                                        .text(hint)
                                                        .font_size(12.5)
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .color(theme.color(ThemeRole::Text)),
                                                ),
                                        ),
                                ),
                        ),
                )
                .into_element()
        } else {
            PageArea::new(PaneMode::Placeholder).into_element()
        };

        let reset_core = Arc::clone(&self.gallery_core);
        let reset_state = self.state_id.clone();
        let info_strip = rect()
            .width(Size::fill())
            .padding(Gaps::new(6.0, 12.0, 6.0, 12.0))
            .direction(Direction::Horizontal)
            .content(Content::wrap())
            .cross_align(Alignment::center())
            .main_align(Alignment::SpaceBetween)
            .spacing(theme.spacing.sm)
            .background(theme.color(ThemeRole::SurfaceRaised))
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::BorderSubtle)),
            )
            .child(Pill::new(summary_for_state(&self.state_id)).tone(UiTone::Accent))
            .child(KitChip::new("Reset State").on_press(move |_| {
                configure_fixture(&reset_state, &reset_core, sidebar_state);
            }));

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .padding(Gaps::new_all(12.0))
            .spacing(10.0)
            .child(info_strip)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .corner_radius(CornerRadius::new_all(10.0))
                    .overflow(Overflow::Clip)
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(theme.color(ThemeRole::Border)),
                    )
                    .on_sized(move |e: Event<SizedEventData>| {
                        let next = RectBounds::from_area(e.area);
                        if (*stage_bounds.peek() != next) && next.width > 100.0 && next.height > 100.0 {
                            stage_bounds.set(next);
                        }
                    })
                    .child(WindowShell::new(location, location_a11y_id, page_el).interactive_window_controls(false)),
            )
    }
}
