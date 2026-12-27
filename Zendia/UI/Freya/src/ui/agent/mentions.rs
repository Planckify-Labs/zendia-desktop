/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tab mentions in the agent panel (`Documentation/TabMentions.md`): the `@` picker above the composer, and the chips
//! that show which tabs a request points at.

use crate::ui::agent::agent_badge_emblem;
use crate::ui::chrome::menus::context_menu::native_menu_hover_bg;
use crate::ui::chrome::sidebar::favicon::TabFavicon;
use crate::ui::kit::selection_plate::SelectionPlate;
use crate::ui::kit::{Icon, IconSize, KitTooltip, surface_glass, use_surface_theme};
use crate::ui::liquid_glass::GlassVariant;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::mention::{MentionCandidate, MentionSection};
use zendia_browser_core::model::{BrowserModel, FaviconImage, TabId};

/// Height of one picker row.
const ROW_H: f32 = 34.0;
/// Height of a section's heading.
const HEAD_H: f32 = 22.0;
/// The tallest the list grows before it scrolls.
const LIST_MAX_H: f32 = 296.0;
/// Padding inside the picker card.
const CARD_PAD: f32 = 6.0;
/// Height of a chip.
const CHIP_H: f32 = 24.0;
/// The space between chips.
const CHIP_GAP: f32 = 5.0;
/// The widest a chip's name is drawn.
const CHIP_NAME_MAX_W: f32 = 130.0;

/// The agent working in a tab, when it is not the chat being written to.
#[derive(Clone, Debug, PartialEq)]
pub struct TabHolder {
    pub agent_id: String,
    pub name: String,
}

/// Who holds `tab_id`. `writing_agent` is the agent of the composer's own chat while that chat is working.
pub fn tab_holder(model: &BrowserModel, tab_id: TabId, writing_agent: Option<&str>) -> Option<TabHolder> {
    let agent_id = model.driving_tabs.get(&tab_id)?;
    if writing_agent == Some(agent_id.0.as_str()) {
        return None;
    }
    Some(TabHolder {
        agent_id: agent_id.0.clone(),
        name: model
            .agent(agent_id)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| agent_id.0.clone()),
    })
}

/// A tab as a chip or a picker row draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct TabFace {
    pub favicon: Option<String>,
    pub favicon_image: Option<FaviconImage>,
    pub title: String,
    pub url: String,
    pub unloaded: bool,
    pub audible: bool,
    pub closed: bool,
    pub holder: Option<TabHolder>,
}

impl TabFace {
    pub fn of(model: &BrowserModel, tab_id: TabId, writing_agent: Option<&str>) -> Self {
        let tab = model.tab(tab_id);
        Self {
            favicon: tab.and_then(|t| t.favicon.clone()),
            favicon_image: tab.and_then(|t| t.favicon_image.clone()),
            title: tab.map(|t| t.display_title()).unwrap_or_default(),
            url: tab.map(|t| t.url.clone()).unwrap_or_default(),
            unloaded: model.is_tab_unloaded(tab_id),
            audible: tab.is_some_and(|t| t.is_audible && !t.is_muted),
            closed: tab.is_none(),
            holder: tab_holder(model, tab_id, writing_agent),
        }
    }
}

/// One row of the picker.
#[derive(Clone, Debug, PartialEq)]
pub struct MentionRow {
    pub candidate: MentionCandidate,
    pub face: TabFace,
}

fn group_icon(candidate: &MentionCandidate) -> &'static str {
    match candidate.title.as_str() {
        "Split view" => "split",
        "All tabs in this space" => "tabs",
        _ => "folder",
    }
}

/// Where each row's top is in the list, with the headings that come before them, and the list's whole height.
fn row_tops(rows: &[MentionRow], sectioned: bool) -> (Vec<f32>, f32) {
    let mut tops = Vec::with_capacity(rows.len());
    let mut y = 0.0;
    let mut last: Option<MentionSection> = None;
    for row in rows {
        if sectioned && last != Some(row.candidate.section) {
            last = Some(row.candidate.section);
            y += HEAD_H;
        }
        tops.push(y);
        y += ROW_H;
    }
    (tops, y)
}

/// The `@` picker: a glass card listing the tabs that fit what is typed. The composer's keys move `cursor`.
#[derive(Clone, PartialEq)]
pub struct MentionPicker {
    pub rows: Vec<MentionRow>,
    pub cursor: State<usize>,
    /// Whether the rows come by section (nothing typed yet) or by how well they match.
    pub sectioned: bool,
    pub width: f32,
    pub on_pick: EventHandler<usize>,
}

impl Component for MentionPicker {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let scroll = use_scroll_controller(ScrollConfig::default);
        let cursor = (*self.cursor.read()).min(self.rows.len().saturating_sub(1));
        let (tops, height) = row_tops(&self.rows, self.sectioned);
        let list_h = height.min(LIST_MAX_H);

        // Keys can move the cursor out of view. A row under the pointer is left where it is, or scrolling to it would
        // put another one there.
        let mut hovered = use_state(|| None::<usize>);
        let mut shown_from = use_state(|| 0.0f32);
        let top = tops.get(cursor).copied().unwrap_or(0.0);
        use_side_effect_with_deps(
            &(cursor, top.to_bits(), list_h.to_bits()),
            move |&(cursor, top, list_h)| {
                let (top, list_h) = (f32::from_bits(top), f32::from_bits(list_h));
                let by_pointer = *hovered.peek() == Some(cursor);
                hovered.set_if_modified(None);
                if by_pointer {
                    return;
                }
                let mut scroll = scroll;
                let from = *shown_from.peek();
                let next = if top < from {
                    // With its heading, when it is the first of a section.
                    (top - HEAD_H).max(0.0)
                } else if top + ROW_H > from + list_h {
                    top + ROW_H - list_h
                } else {
                    return;
                };
                shown_from.set(next);
                scroll.scroll_to_y(-next.round() as i32);
            },
        );

        let mut list = rect().width(Size::fill()).child(
            SelectionPlate::new(Some((top, ROW_H)), native_menu_hover_bg(&theme))
                .corner_radius(9.0)
                .key("mention-plate"),
        );
        let mut last: Option<MentionSection> = None;
        for (index, row) in self.rows.iter().enumerate() {
            if self.sectioned && last != Some(row.candidate.section) {
                last = Some(row.candidate.section);
                list = list.child(
                    rect()
                        .key(format!("mention-head-{}", row.candidate.section.title()))
                        .width(Size::fill())
                        .height(Size::px(HEAD_H))
                        .padding(Gaps::new(7.0, 10.0, 0.0, 10.0))
                        .child(
                            label()
                                .text(row.candidate.section.title())
                                .font_size(10.5)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::TextMuted))
                                .max_lines(1),
                        ),
                );
            }
            list = list.child(
                MentionRowView {
                    row: row.clone(),
                    index,
                    current: index == cursor,
                    cursor: self.cursor,
                    hovered,
                    on_pick: self.on_pick.clone(),
                    key: DiffKey::None,
                }
                .key(format!("{}-{:?}", row.candidate.title, row.candidate.tab_ids)),
            );
        }

        surface_glass(14.0)
            .variant(GlassVariant::Regular)
            .elevated(true)
            .pops_in(true)
            .child(
                rect()
                    .width(Size::px(self.width))
                    .padding(Gaps::new_all(CARD_PAD))
                    .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                    .child(
                        ScrollView::new_controlled(scroll)
                            .width(Size::fill())
                            .height(Size::px(list_h))
                            .show_scrollbar(height > LIST_MAX_H)
                            .child(list),
                    ),
            )
    }
}

#[derive(Clone, PartialEq)]
struct MentionRowView {
    row: MentionRow,
    index: usize,
    current: bool,
    cursor: State<usize>,
    hovered: State<Option<usize>>,
    on_pick: EventHandler<usize>,
    key: DiffKey,
}

impl KeyExt for MentionRowView {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for MentionRowView {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let candidate = &self.row.candidate;
        let face = &self.row.face;
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let index = self.index;
        let mut cursor = self.cursor;
        let mut hovered = self.hovered;
        let on_pick = self.on_pick.clone();

        let leading = if candidate.group {
            rect()
                .width(Size::px(18.0))
                .height(Size::px(18.0))
                .center()
                .child(
                    Icon::new(group_icon(candidate))
                        .size(IconSize::Regular)
                        .role(ThemeRole::Accent),
                )
                .into_element()
        } else {
            TabFavicon::new(face.favicon_image.clone(), face.favicon.clone())
                .faded(face.unloaded)
                .into_element()
        };

        let trailing = |label_text: String, color: Color| {
            label()
                .text(label_text)
                .font_size(10.5)
                .color(color)
                .max_lines(1)
                .into_element()
        };
        let badge = if let Some(holder) = &face.holder {
            rect()
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(4.0)
                .child(agent_badge_emblem(&holder.agent_id, 14.0, 9.0, 999.0, false))
                .child(trailing("working here".to_string(), theme.color(ThemeRole::Warning)))
                .into_element()
        } else if candidate.group {
            trailing(candidate.detail.clone(), muted)
        } else if candidate.this_tab {
            trailing("This tab".to_string(), theme.color(ThemeRole::Accent))
        } else if face.unloaded {
            trailing("Unloaded".to_string(), muted)
        } else if face.audible {
            Icon::new("sound")
                .size(IconSize::Small)
                .role(ThemeRole::TextMuted)
                .into_element()
        } else {
            rect()
                .max_width(Size::px(120.0))
                .child(
                    label()
                        .text(candidate.detail.clone())
                        .font_size(10.5)
                        .color(muted)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis),
                )
                .into_element()
        };

        rect()
            .width(Size::fill())
            .height(Size::px(ROW_H))
            .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(9.0)
            .cursor(CursorIcon::Pointer)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(format!("Mention {}", candidate.title))
            .on_pointer_over(move |_| {
                if *cursor.peek() != index {
                    hovered.set(Some(index));
                    cursor.set(index);
                }
            })
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_pick.call(index);
            })
            .child(leading)
            .child(
                rect().width(Size::flex(1.0)).overflow(Overflow::Clip).child(
                    label()
                        .width(Size::fill())
                        .text(candidate.title.clone())
                        .font_size(12.5)
                        .font_weight(if self.current {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .color(text)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis),
                ),
            )
            .child(badge)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// A mentioned tab under the composer's context line, or under a sent request.
#[derive(Clone, PartialEq)]
pub struct MentionChip {
    pub label: String,
    pub face: TabFace,
    /// Takes the mention out of the draft (composer chips).
    pub on_remove: Option<EventHandler<()>>,
    /// Shows the tab (chips of a sent request).
    pub on_press: Option<EventHandler<()>>,
    pub key: DiffKey,
}

impl KeyExt for MentionChip {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

/// About how wide `chip` is drawn, for packing chips into rows.
fn chip_width(label_text: &str, face: &TabFace, removable: bool) -> f32 {
    let name = (label_text.chars().count() as f32 * 6.6).min(CHIP_NAME_MAX_W);
    let extra = if face.holder.is_some() { 17.0 } else { 0.0 }
        + if removable { 18.0 } else { 0.0 }
        + if face.closed { 42.0 } else { 0.0 };
    name + 34.0 + extra
}

impl Component for MentionChip {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut hovered = use_state(|| false);
        let face = &self.face;
        let accent = theme.rgba(ThemeRole::Accent);
        let border = if face.holder.is_some() {
            theme.rgba(ThemeRole::Warning).with_alpha(0.75).to_color()
        } else {
            accent.with_alpha(0.34).to_color()
        };
        let fill = accent
            .with_alpha(if *hovered.read() && self.on_press.is_some() {
                0.22
            } else {
                0.12
            })
            .to_color();
        let name_color = theme.color(if face.closed {
            ThemeRole::TextMuted
        } else {
            ThemeRole::Text
        });
        let on_press = self.on_press.clone();

        let chip = rect()
            .height(Size::px(CHIP_H))
            .padding(Gaps::new(
                0.0,
                if self.on_remove.is_some() { 3.0 } else { 8.0 },
                0.0,
                6.0,
            ))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(5.0)
            .corner_radius(CornerRadius::new_all(999.0))
            .background(fill)
            .border(Border::new().width(0.8).alignment(BorderAlignment::Inner).fill(border))
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| hovered.set_if_modified(false))
            .maybe(on_press.is_some(), |el| {
                el.cursor(CursorIcon::Pointer).a11y_role(AccessibilityRole::Button)
            })
            .on_press(move |e: Event<PressEventData>| {
                if let Some(on_press) = &on_press {
                    e.stop_propagation();
                    on_press.call(());
                }
            })
            .child(
                TabFavicon::new(face.favicon_image.clone(), face.favicon.clone())
                    .tile(14.0, 9.0, 3.5)
                    .faded(face.unloaded || face.closed),
            )
            .child(
                rect().max_width(Size::px(CHIP_NAME_MAX_W)).child(
                    label()
                        .text(self.label.clone())
                        .font_size(11.0)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(name_color)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis),
                ),
            )
            .maybe_child(face.closed.then(|| {
                label()
                    .text("closed")
                    .font_size(10.0)
                    .color(theme.color(ThemeRole::Warning))
                    .max_lines(1)
            }))
            .maybe_child(
                face.holder
                    .as_ref()
                    .map(|holder| agent_badge_emblem(&holder.agent_id, 13.0, 8.5, 999.0, false)),
            )
            .maybe_child(self.on_remove.clone().map(|on_remove| {
                rect()
                    .width(Size::px(17.0))
                    .height(Size::px(17.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(format!("Remove {}", self.label))
                    .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        on_remove.call(());
                    })
                    .child(Icon::new("close").size(IconSize::Small).role(ThemeRole::TextMuted))
            }));

        let tip = match &face.holder {
            Some(holder) => format!("{} is working in {}", holder.name, face.title),
            None if face.closed => "This tab was closed".to_string(),
            None if face.url.is_empty() => face.title.clone(),
            None => format!("{}\n{}", face.title, face.url),
        };
        KitTooltip::new(tip).child(chip)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// `chips` packed into rows no wider than `width`, aligned to the end for a sent request.
pub fn chip_rows(chips: Vec<MentionChip>, width: f32, align_end: bool) -> Element {
    let mut rows: Vec<Vec<MentionChip>> = Vec::new();
    let mut used = 0.0;
    for chip in chips {
        let w = chip_width(&chip.label, &chip.face, chip.on_remove.is_some());
        match rows.last_mut() {
            Some(row) if used + CHIP_GAP + w <= width => {
                used += CHIP_GAP + w;
                row.push(chip);
            }
            _ => {
                used = w;
                rows.push(vec![chip]);
            }
        }
    }
    let align = if align_end {
        Alignment::end()
    } else {
        Alignment::start()
    };
    let mut stack = rect().spacing(CHIP_GAP).cross_align(align);
    if !align_end {
        stack = stack.width(Size::fill());
    }
    for row in rows {
        let mut line = rect()
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(CHIP_GAP);
        for chip in row {
            line = line.child(chip);
        }
        stack = stack.child(line);
    }
    stack.into_element()
}
