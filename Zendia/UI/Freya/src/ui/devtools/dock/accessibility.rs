/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Accessibility Inspector panel backed by Ladybird's `ParentAccessibilityActor`, `AccessibilityActor`,
//! `AccessibilityWalkerActor`, and `AccessibilityNodeActor`.

use crate::devtools_client::{DevToolsClientCommand, DevToolsSessionController, DevToolsSnapshot};
use crate::ui::devtools::{GlassActionButton, GlassActionTone};
use crate::ui::theme::{ResolvedTheme, ThemeRole};
use freya::prelude::*;
use std::sync::Arc;

fn collect_a11y_rows(snapshot: &DevToolsSnapshot, actor: &str, depth: usize, out: &mut Vec<(String, usize)>) {
    if !snapshot.a11y_nodes.contains_key(actor) {
        return;
    }
    out.push((actor.to_string(), depth));
    if snapshot.a11y_expanded.contains(actor)
        && let Some(kids) = snapshot.a11y_children.get(actor)
    {
        for child in kids {
            collect_a11y_rows(snapshot, child, depth + 1, out);
        }
    }
}

pub(super) fn render(
    theme: &ResolvedTheme,
    snapshot: &DevToolsSnapshot,
    session: Option<Arc<DevToolsSessionController>>,
    is_narrow: bool,
) -> Element {
    if !snapshot.a11y_enabled && snapshot.a11y_roots.is_empty() {
        let s_en = session;
        return rect()
            .width(Size::fill())
            .height(Size::fill())
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .spacing(10.0)
            .padding(Gaps::new(20.0, 20.0, 20.0, 20.0))
            .child(
                label()
                    .text("Accessibility Inspector")
                    .font_size(14.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(theme.color(ThemeRole::Text)),
            )
            .child(
                label()
                    .text("Turn on accessibility features for this tab to inspect roles, names, and DOM bindings.")
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::TextMuted)),
            )
            .child(
                GlassActionButton::new("Turn On Accessibility Features")
                    .tone(GlassActionTone::Primary)
                    .on_press(move |_| {
                        if let Some(ref s) = s_en {
                            s.send(DevToolsClientCommand::EnableAccessibility);
                        }
                    }),
            )
            .into_element();
    }

    let mut rows = Vec::new();
    for root in &snapshot.a11y_roots {
        collect_a11y_rows(snapshot, root, 0, &mut rows);
    }

    let mut tree = rect()
        .width(Size::fill())
        .padding(Gaps::new(6.0, 8.0, 10.0, 8.0))
        .spacing(2.0);
    for (actor, depth) in rows.into_iter().take(250) {
        let Some(node) = snapshot.a11y_nodes.get(&actor) else {
            continue;
        };
        let is_sel = snapshot.selected_a11y_node.as_deref() == Some(actor.as_str());
        let is_exp = snapshot.a11y_expanded.contains(&actor);
        let has_kids = node.child_count > 0;
        let chevron = if !has_kids {
            " "
        } else if is_exp {
            "▾"
        } else {
            "▸"
        };
        let s_tog = session.clone();
        let a_tog = actor.clone();
        let s_sel = session.clone();
        let a_sel = actor.clone();

        tree = tree.child(
            rect()
                .key(format!("a11y-{actor}"))
                .width(Size::fill())
                .padding(Gaps::new(3.0, 6.0, 3.0, 6.0 + (depth.min(14) as f32) * 14.0))
                .corner_radius(CornerRadius::new_all(5.0))
                .background(if is_sel {
                    theme.color(ThemeRole::Selection)
                } else {
                    Color::TRANSPARENT
                })
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(5.0)
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| {
                    if let Some(ref s) = s_sel {
                        s.send(DevToolsClientCommand::SelectA11yNode { actor: a_sel.clone() });
                    }
                })
                .child(
                    rect()
                        .width(Size::px(14.0))
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            if has_kids && let Some(ref s) = s_tog {
                                s.send(DevToolsClientCommand::ToggleA11yNode { actor: a_tog.clone() });
                            }
                        })
                        .child(
                            label()
                                .text(chevron)
                                .font_size(11.0)
                                .color(theme.color(ThemeRole::TextMuted)),
                        ),
                )
                .child(
                    label()
                        .text(node.role.clone())
                        .font_size(11.5)
                        .font_family("monospace")
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(theme.color(ThemeRole::Info))
                        .max_lines(1),
                )
                .maybe_child((!node.name.is_empty()).then(|| {
                    label()
                        .text(format!("\"{}\"", node.name))
                        .width(Size::flex(1.0))
                        .font_size(11.5)
                        .font_family("monospace")
                        .color(theme.color(ThemeRole::Text))
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                })),
        );
    }

    let mut props_col = rect()
        .width(Size::fill())
        .padding(Gaps::new(8.0, 10.0, 10.0, 10.0))
        .spacing(6.0);
    if let Some(ref p) = snapshot.selected_a11y_props {
        let s_jump = session.clone();
        let a_jump = p.actor.clone();
        props_col = props_col
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .child(
                        label()
                            .text("Properties")
                            .width(Size::flex(1.0))
                            .font_size(12.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        GlassActionButton::new("Inspect DOM Node")
                            .tone(GlassActionTone::Primary)
                            .compact(true)
                            .on_press(move |_| {
                                if let Some(ref s) = s_jump {
                                    s.send(DevToolsClientCommand::InspectA11yDomNode { actor: a_jump.clone() });
                                }
                            }),
                    ),
            )
            .child(prop_row(theme, "role", &p.role))
            .child(prop_row(theme, "name", &p.name))
            .child(prop_row(theme, "description", &p.description))
            .child(prop_row(theme, "value", &p.value))
            .child(prop_row(theme, "domNodeType", &p.dom_node_type.to_string()))
            .child(prop_row(theme, "indexInParent", &p.index_in_parent.to_string()));
        for (rtype, target) in &p.relations {
            props_col = props_col.child(prop_row(theme, rtype, target));
        }
    } else {
        props_col = props_col.child(
            label()
                .text("Select an accessible object to inspect its properties.")
                .font_size(12.0)
                .color(theme.color(ThemeRole::TextMuted)),
        );
    }

    rect()
        .width(Size::fill())
        .height(Size::fill())
        .direction(if is_narrow {
            Direction::Vertical
        } else {
            Direction::Horizontal
        })
        .content(Content::Flex)
        .child(
            rect()
                .width(if is_narrow { Size::fill() } else { Size::flex(1.2) })
                .height(if is_narrow { Size::flex(1.1) } else { Size::fill() })
                .overflow(Overflow::Clip)
                .child(ScrollView::new().width(Size::fill()).height(Size::fill()).child(tree)),
        )
        .child(
            rect()
                .width(if is_narrow { Size::fill() } else { Size::px(1.0) })
                .height(if is_narrow { Size::px(1.0) } else { Size::fill() })
                .background(theme.color(ThemeRole::Border)),
        )
        .child(
            rect()
                .width(if is_narrow { Size::fill() } else { Size::flex(1.0) })
                .height(if is_narrow { Size::flex(1.0) } else { Size::fill() })
                .overflow(Overflow::Clip)
                .child(
                    ScrollView::new()
                        .width(Size::fill())
                        .height(Size::fill())
                        .child(props_col),
                ),
        )
        .into_element()
}

fn prop_row(theme: &ResolvedTheme, k: &str, v: &str) -> Element {
    rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .spacing(8.0)
        .child(
            label()
                .text(format!("{k}:"))
                .width(Size::px(110.0))
                .font_size(11.5)
                .font_family("monospace")
                .color(theme.color(ThemeRole::Info))
                .max_lines(1),
        )
        .child(
            label()
                .text(if v.is_empty() { "—" } else { v }.to_string())
                .width(Size::flex(1.0))
                .font_size(11.5)
                .font_family("monospace")
                .color(theme.color(ThemeRole::Text)),
        )
        .into_element()
}
