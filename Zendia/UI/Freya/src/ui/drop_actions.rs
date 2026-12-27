/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The drop actions card: while something is dragged over the agent or web chat panel, a glass card says what a plain
//! drop does and lists the prompts that fit what is dragged (Summarize, Explain, Translate, Describe, …), plus "Every
//! site" on web chat. Dropping on a row sends that prompt at once (`dnd.ask`). Its rows are drop targets measured
//! where they are drawn ([`DragContextState::register_drop_action`]); the pointer never presses them, a drag only
//! hovers them, so they light with the drag's hover and never take pointer events.

use crate::ui::agent::dashed_rounded_box_fill;
use crate::ui::core_view::use_core;
use crate::ui::dnd::{
    ActionPanel, DragContextState, DropAction, DropActionRect, RectBounds, agent_drop_hint, try_use_drag_context,
    webchat_drop_hint,
};
use crate::ui::kit::selection_plate::SelectionPlate;
use crate::ui::kit::{Icon, IconSize, surface_glass, use_surface_theme};
use crate::ui::liquid_glass::GlassVariant;
use crate::ui::theme::ThemeRole;
use freya::prelude::*;
use zendia_browser_core::dnd::{DragPayload, drop_ask_kind, drop_quick_actions};
use zendia_browser_core::webchat::{AskKind, find_prompt, language_name};

/// Height of one action row.
const ROW_H: f32 = 34.0;
/// Padding inside the card, around its rows.
const CARD_PAD: f32 = 6.0;
/// The card's widest.
const CARD_MAX_W: f32 = 300.0;

/// One row of the card.
#[derive(Clone, Debug, PartialEq)]
pub struct DropActionRow {
    pub action: DropAction,
    pub label: String,
    pub icon: &'static str,
}

/// The icon for a web chat prompt offered on a drop (`IconGuide.md` meanings).
fn prompt_icon(id: &str) -> &'static str {
    match id {
        "explain" | "explain-image" => "help",
        "summarize" | "summarize-link" | "summarize-page" | "summarize-tabs" => "text-layout",
        "translate" | "translate-image" | "translate-page" => "translate",
        "describe" => "image",
        "ocr" => "document",
        "key-points" => "sparkles",
        "compare-tabs" => "tabs",
        _ => "sparkles",
    }
}

/// The rows a drag of `payload` gets over `panel`: the prompts that fit it, labelled in the chat language, and on
/// web chat "Every site" when there is more than one.
pub fn rows_for(
    panel: ActionPanel,
    payload: &DragPayload,
    custom_prompts_json: &str,
    lang_code: &str,
    site_count: usize,
) -> Vec<DropActionRow> {
    let lang = language_name(lang_code);
    let mut rows: Vec<DropActionRow> = drop_ask_kind(payload)
        .map(|kind| {
            drop_quick_actions(kind)
                .iter()
                .filter_map(|id| {
                    let prompt = find_prompt(id, kind, custom_prompts_json)?;
                    Some(DropActionRow {
                        action: DropAction::Prompt((*id).to_string()),
                        label: prompt.label_for(&lang),
                        icon: prompt_icon(id),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    if panel == ActionPanel::WebChat && site_count > 1 {
        rows.push(DropActionRow {
            action: DropAction::AllSites,
            label: "Add to every site".to_string(),
            icon: "web-chat",
        });
    }
    rows
}

/// What a drop on the panel's open area does, said at the top of the card.
fn plain_hint(panel: ActionPanel, payload: &DragPayload, site_name: &str) -> String {
    match panel {
        ActionPanel::Agent => agent_drop_hint(payload).to_string(),
        ActionPanel::WebChat => webchat_drop_hint(payload, site_name),
    }
}

/// The card, drawn over a panel (see the module's notes). Draws nothing while no drag is over `panel`.
#[derive(Clone, PartialEq)]
pub struct DropActionsOverlay {
    panel: ActionPanel,
    /// The web chat site a plain drop goes to (its name, for the hint).
    site_name: String,
    /// Whether to draw the panel's dashed drop outline too (the agent; web chat draws its own).
    outline: bool,
}

impl DropActionsOverlay {
    pub fn new(panel: ActionPanel) -> Self {
        Self {
            panel,
            site_name: String::new(),
            outline: panel == ActionPanel::Agent,
        }
    }

    pub fn site_name(mut self, name: impl Into<String>) -> Self {
        self.site_name = name.into();
        self
    }
}

impl Component for DropActionsOverlay {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let core = use_core();
        let drag_ctx = try_use_drag_context();
        let panel = self.panel;

        use_drop({
            let drag_ctx = drag_ctx.clone();
            move || {
                if let Some(ref ctx) = drag_ctx {
                    ctx.clear_drop_actions(panel);
                }
            }
        });

        let hover = drag_ctx.as_ref().and_then(|ctx| ctx.panel_hover(panel));
        let Some((payload, hit)) = hover else {
            // Gone: its rows must stop taking drops.
            if let Some(ref ctx) = drag_ctx {
                ctx.clear_drop_actions(panel);
            }
            return rect().into_element();
        };

        let (custom_json, lang_code, site_count) = {
            let model = core.model().read();
            (
                model.settings.webchat_custom_prompts_json.clone(),
                model
                    .webchat_recent_languages
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "en".to_string()),
                model.chat_sites.len(),
            )
        };
        let rows = rows_for(panel, &payload, &custom_json, &lang_code, site_count);
        let hovered_index = hit
            .action
            .as_ref()
            .and_then(|action| rows.iter().position(|row| &row.action == action));
        let accent = theme.color(ThemeRole::Accent);
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let hint = plain_hint(panel, &payload, &self.site_name);
        let kind_title = match drop_ask_kind(&payload) {
            Some(AskKind::Selection) => "Ask about the text",
            Some(AskKind::Link) => "Ask about the linked page",
            Some(AskKind::Image) => "Ask about the image",
            Some(AskKind::Video) => "Ask about the frame",
            Some(AskKind::Page) => "Ask about the page",
            Some(AskKind::Tabs) => "Ask about the pages",
            _ => "Or",
        };

        // The hovered row is lit as a glass menu lights its row, gliding between rows.
        let plate = SelectionPlate::new(
            hovered_index.map(|i| (i as f32 * ROW_H, ROW_H)),
            crate::ui::chrome::menus::context_menu::native_menu_hover_bg(&theme),
        )
        .corner_radius(9.0)
        .key("drop-action-plate");

        let mut list = rect().width(Size::fill()).direction(Direction::Vertical).child(plate);
        for (index, row) in rows.iter().enumerate() {
            let hovered = hovered_index == Some(index);
            let ctx_for_row: Option<DragContextState> = drag_ctx.clone();
            let row_rect = DropActionRect {
                panel,
                action: row.action.clone(),
                label: row.label.clone(),
                bounds: RectBounds {
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: 0.0,
                },
            };
            list = list.child(
                rect()
                    .key(format!("drop-action-{index}"))
                    .width(Size::fill())
                    .height(Size::px(ROW_H))
                    .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(9.0)
                    .interactive(Interactive::No)
                    .on_sized(move |e: Event<SizedEventData>| {
                        if let Some(ref ctx) = ctx_for_row {
                            let mut measured = row_rect.clone();
                            measured.bounds = RectBounds::from_area(e.area);
                            ctx.register_drop_action(measured);
                        }
                    })
                    .child(Icon::new(row.icon).size(IconSize::Regular).role(if hovered {
                        ThemeRole::Accent
                    } else {
                        ThemeRole::TextMuted
                    }))
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text(row.label.clone())
                            .font_size(13.0)
                            .font_weight(if hovered {
                                FontWeight::SEMI_BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .color(text)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    ),
            );
        }

        let has_rows = !rows.is_empty();
        let card = surface_glass(14.0)
            .variant(GlassVariant::Regular)
            .elevated(true)
            .pops_in(true)
            .child(
                rect()
                    .width(Size::px(CARD_MAX_W))
                    .padding(Gaps::new_all(CARD_PAD))
                    .direction(Direction::Vertical)
                    .spacing(4.0)
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(6.0, 10.0, if has_rows { 2.0 } else { 6.0 }, 10.0))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .child(
                                Icon::new(payload.icon_name())
                                    .size(IconSize::Regular)
                                    .role(ThemeRole::Accent),
                            )
                            .child(
                                label()
                                    .width(Size::flex(1.0))
                                    .text(hint)
                                    .font_size(13.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(if hit.action.is_none() { accent } else { text })
                                    .max_lines(2)
                                    .text_overflow(TextOverflow::Ellipsis),
                            ),
                    )
                    .maybe_child(has_rows.then(|| {
                        label()
                            .width(Size::fill())
                            .padding(Gaps::new(4.0, 10.0, 2.0, 10.0))
                            .text(format!("{kind_title} \u{2014} drop on one to send now"))
                            .font_size(11.0)
                            .color(muted)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                    }))
                    .maybe_child(has_rows.then_some(list)),
            );

        let outline = self.outline.then(|| {
            // Tinted, not filled: the conversation stays readable behind it, as web chat's drop frame does.
            let bg = theme.rgba(ThemeRole::Accent).with_alpha(0.10).to_color();
            let stroke = theme.rgba(ThemeRole::Accent).with_alpha(0.82).to_color();
            rect()
                .position(Position::new_absolute().top(0.0).left(0.0))
                .width(Size::percent(100.0))
                .height(Size::percent(100.0))
                .padding(Gaps::new_all(8.0))
                .interactive(Interactive::No)
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::fill())
                        .corner_radius(CornerRadius::new_all(14.0))
                        .background(dashed_rounded_box_fill(bg, stroke, 2.0, 14.0, 6.0, 4.0))
                        .interactive(Interactive::No),
                )
        });

        // Above everything the panel draws (the conversation's "Jump to latest" pill sits at 60 deep inside it).
        rect()
            .layer(Layer::Relative(120))
            .position(Position::new_absolute().top(0.0).left(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .interactive(Interactive::No)
            .maybe_child(outline)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .padding(Gaps::new(16.0, 16.0, 28.0, 16.0))
                    .main_align(Alignment::end())
                    .cross_align(Alignment::center())
                    .interactive(Interactive::No)
                    .child(card),
            )
            .into_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_browser_core::model::TabId;

    #[test]
    fn rows_fit_what_is_dragged() {
        let text = DragPayload::Text { text: "hello".into() };
        let rows = rows_for(ActionPanel::Agent, &text, "", "en", 3);
        let ids: Vec<_> = rows.iter().map(|r| r.action.clone()).collect();
        assert_eq!(
            ids,
            vec![
                DropAction::Prompt("explain".into()),
                DropAction::Prompt("summarize".into()),
                DropAction::Prompt("translate".into()),
            ]
        );
        assert_eq!(rows[2].label, "Translate to English");
        // Web chat adds every site when there are several; files get only that.
        let files = DragPayload::Files {
            paths: vec!["/tmp/a.pdf".into()],
        };
        assert_eq!(
            rows_for(ActionPanel::WebChat, &files, "", "en", 3)
                .into_iter()
                .map(|r| r.action)
                .collect::<Vec<_>>(),
            vec![DropAction::AllSites]
        );
        assert!(rows_for(ActionPanel::WebChat, &files, "", "en", 1).is_empty());
        let tab = DragPayload::Tabs {
            tab_ids: vec![TabId(1)],
        };
        assert_eq!(
            rows_for(ActionPanel::Agent, &tab, "", "en", 1)[0].label,
            "Summarize Page in English"
        );
    }
}
