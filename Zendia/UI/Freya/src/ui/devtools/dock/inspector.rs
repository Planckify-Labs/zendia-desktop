/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Inspector panel: syntax-colored DOM tree, breadcrumbs, live DOM editing (Outer HTML, attributes, tag/text,
//! duplicate, add child, delete, copy), CSS Rules with live inline `element.style` editing, searchable Computed
//! styles, Layout (Box Model + Flexbox/Grid highlighters), and Used Fonts.

use super::{copy_to_clipboard, subtab_pill};
use crate::devtools_client::{DevToolsClientCommand, DevToolsSessionController, DevToolsSnapshot, DomNode};
use crate::ui::devtools::{GlassActionButton, GlassActionTone};
use crate::ui::kit::TextField;
use crate::ui::theme::{ResolvedTheme, ThemeRole};
use freya::prelude::*;
use std::sync::Arc;
use zendia_automation::{INTO_FRAME, INTO_SHADOW_ROOT};

pub(super) struct InspectorUiState {
    pub dom_filter: State<String>,
    pub style_subtab: State<u8>,
    pub style_filter: State<String>,
    pub show_edit_bar: State<bool>,
    pub inline_style_prop: State<String>,
    pub inline_style_val: State<String>,
    pub attr_name_input: State<String>,
    pub attr_val_input: State<String>,
    pub html_editor_open: State<bool>,
    pub html_editor_buf: State<String>,
}

/// How to get to an element from the document (`AutomationRequest::ElementBoxOf`), or `None` for what has no box of
/// its own or is not in the document.
fn path_to_element(snapshot: &DevToolsSnapshot, actor: &str) -> Option<Vec<i32>> {
    let mut path = Vec::new();
    let mut node = snapshot.nodes.get(actor).filter(|node| node.node_type == 1)?;
    while let Some(parent_actor) = &node.parent {
        let parent = snapshot.nodes.get(parent_actor)?;
        let is_element = |node: &DomNode| {
            node.node_type == 1 && !node.node_name.starts_with("::") && !node.node_name.starts_with("_moz")
        };
        if node.is_shadow_root {
            path.push(INTO_SHADOW_ROOT);
        } else if node.node_type == 9 {
            path.push(INTO_FRAME);
        } else {
            let siblings = snapshot.children.get(parent_actor)?;
            let index = siblings
                .iter()
                .filter(|sibling| snapshot.nodes.get(*sibling).is_some_and(is_element))
                .position(|sibling| *sibling == node.actor)?;
            path.push(i32::try_from(index).ok()?);
        }
        node = parent;
    }
    path.reverse();
    (node.node_type == 9).then_some(path)
}

fn collect_dom_rows(
    snapshot: &DevToolsSnapshot,
    actor: &str,
    depth: usize,
    filter: &str,
    out: &mut Vec<(String, usize)>,
) {
    let Some(node) = snapshot.nodes.get(actor) else {
        return;
    };
    let matches_filter = filter.is_empty()
        || node.summary().to_ascii_lowercase().contains(filter)
        || node.breadcrumb_label().to_ascii_lowercase().contains(filter);
    if matches_filter {
        out.push((actor.to_string(), depth));
    }
    if (snapshot.expanded.contains(actor) || !filter.is_empty())
        && let Some(kids) = snapshot.children.get(actor)
    {
        for child in kids {
            collect_dom_rows(snapshot, child, depth + 1, filter, out);
        }
    }
}

fn render_dom_node_inline(theme: &ResolvedTheme, node: &DomNode, is_selected: bool) -> Element {
    let dim = !node.is_displayed;
    match node.node_type {
        3 => {
            let txt = node
                .short_value
                .as_deref()
                .or(node.node_value.as_deref())
                .unwrap_or("")
                .trim();
            let preview: String = txt.chars().take(72).collect();
            label()
                .text(format!("\"{preview}\""))
                .font_size(12.0)
                .font_family("monospace")
                .color(theme.color(ThemeRole::TextMuted))
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .into_element()
        }
        8 => label()
            .text(node.summary())
            .font_size(11.5)
            .font_family("monospace")
            .color(theme.color(ThemeRole::Success))
            .max_lines(1)
            .text_overflow(TextOverflow::Ellipsis)
            .into_element(),
        9 | 10 => label()
            .text(node.summary())
            .font_size(11.5)
            .font_family("monospace")
            .color(theme.color(ThemeRole::TextMuted))
            .max_lines(1)
            .into_element(),
        _ => {
            let tag_col = if is_selected {
                theme.color(ThemeRole::Text)
            } else if dim {
                theme.color(ThemeRole::TextMuted)
            } else {
                theme.color(ThemeRole::Info)
            };
            let attr_col = theme.color(ThemeRole::Accent);
            let val_col = theme.color(ThemeRole::Success);
            let mut row = rect()
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .child(
                    label()
                        .text(format!("<{}", node.display_name))
                        .font_size(12.0)
                        .font_family("monospace")
                        .font_weight(if is_selected {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .color(tag_col)
                        .max_lines(1),
                );
            for (k, v) in node.attrs.iter().take(4) {
                let short_v: String = v.chars().take(28).collect();
                row = row
                    .child(
                        label()
                            .text(format!(" {k}="))
                            .font_size(11.5)
                            .font_family("monospace")
                            .color(attr_col)
                            .max_lines(1),
                    )
                    .child(
                        label()
                            .text(format!("\"{short_v}\""))
                            .font_size(11.5)
                            .font_family("monospace")
                            .color(val_col)
                            .max_lines(1),
                    );
            }
            if node.attrs.len() > 4 {
                row = row.child(
                    label()
                        .text(" …")
                        .font_size(11.5)
                        .font_family("monospace")
                        .color(theme.color(ThemeRole::TextMuted))
                        .max_lines(1),
                );
            }
            row.child(
                label()
                    .text(">")
                    .font_size(12.0)
                    .font_family("monospace")
                    .color(tag_col)
                    .max_lines(1),
            )
            .into_element()
        }
    }
}

pub(super) fn render(
    theme: &ResolvedTheme,
    snapshot: &DevToolsSnapshot,
    session: Option<Arc<DevToolsSessionController>>,
    mut ui: InspectorUiState,
    save_element: Option<Callback<(Vec<i32>, String), ()>>,
    is_narrow: bool,
) -> Element {
    let filter_text = ui.dom_filter.read().trim().to_ascii_lowercase();
    let mut flat_rows = Vec::new();
    if let Some(ref root) = snapshot.root_actor {
        collect_dom_rows(snapshot, root, 0, &filter_text, &mut flat_rows);
    }

    // Sync outerHTML editor buffer when server returns outerHTML for selected node.
    if *ui.html_editor_open.read()
        && let Some((ref cached_actor, ref cached_html)) = snapshot.outer_html_cache
        && snapshot.selected_node.as_deref() == Some(cached_actor.as_str())
        && ui.html_editor_buf.peek().is_empty()
        && !cached_html.is_empty()
    {
        ui.html_editor_buf.set(cached_html.clone());
    }

    let refresh_sess = session.clone();
    let query_sess = session.clone();
    let leave_sess = session.clone();

    let mut tree_list = rect()
        .width(Size::fill())
        .spacing(1.0)
        .padding(Gaps::new(4.0, 8.0, 8.0, 8.0))
        .on_pointer_out(move |_| {
            if let Some(ref sess) = leave_sess {
                sess.send(DevToolsClientCommand::HoverNode { actor: None });
            }
        });

    if flat_rows.is_empty() {
        tree_list = tree_list.child(
            label()
                .text("Waiting for DOM tree…")
                .font_size(12.0)
                .color(theme.color(ThemeRole::TextMuted)),
        );
    } else {
        for (actor, depth) in flat_rows.into_iter().take(350) {
            let Some(node) = snapshot.nodes.get(&actor) else {
                continue;
            };
            let is_selected = snapshot.selected_node.as_deref() == Some(actor.as_str());
            let is_expanded = snapshot.expanded.contains(&actor);
            let has_children = node.num_children > 0;
            let chevron = if !has_children {
                " "
            } else if is_expanded {
                "▾"
            } else {
                "▸"
            };
            let toggle_sess = session.clone();
            let toggle_actor = actor.clone();
            let select_sess = session.clone();
            let select_actor = actor.clone();
            let hover_sess = session.clone();
            let hover_actor = actor.clone();

            tree_list = tree_list.child(
                rect()
                    .key(format!("dom-{actor}"))
                    .width(Size::fill())
                    .padding(Gaps::new(2.0, 6.0, 2.0, 6.0 + (depth.min(16) as f32) * 14.0))
                    .corner_radius(CornerRadius::new_all(5.0))
                    .background(if is_selected {
                        theme.color(ThemeRole::Selection)
                    } else {
                        Color::TRANSPARENT
                    })
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(4.0)
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(move |_| {
                        if let Some(ref sess) = hover_sess {
                            sess.send(DevToolsClientCommand::HoverNode {
                                actor: Some(hover_actor.clone()),
                            });
                        }
                    })
                    .on_press(move |_| {
                        if let Some(ref sess) = select_sess {
                            sess.send(DevToolsClientCommand::SelectNode {
                                actor: select_actor.clone(),
                            });
                        }
                    })
                    .child(
                        rect()
                            .width(Size::px(14.0))
                            .on_press(move |e: Event<PressEventData>| {
                                e.stop_propagation();
                                if has_children && let Some(ref sess) = toggle_sess {
                                    sess.send(DevToolsClientCommand::ToggleNode {
                                        actor: toggle_actor.clone(),
                                    });
                                }
                            })
                            .child(
                                label()
                                    .text(chevron)
                                    .font_size(11.0)
                                    .color(theme.color(ThemeRole::TextMuted)),
                            ),
                    )
                    .child(render_dom_node_inline(theme, node, is_selected)),
            );
        }
    }

    // Selected-node live DOM actions toolbar (+ Child, Duplicate, Edit HTML, Attr, Copy, Delete)
    let selected_dom_node = snapshot
        .selected_node
        .as_deref()
        .and_then(|a| snapshot.nodes.get(a))
        .cloned();
    let edit_bar_open = *ui.show_edit_bar.read();

    let node_actions_bar = selected_dom_node.as_ref().filter(|n| n.node_type == 1).map(|sel| {
        let actor_add = sel.actor.clone();
        let actor_dup = sel.actor.clone();
        let actor_del = sel.actor.clone();
        let actor_html = sel.actor.clone();
        let sel_summary = sel.summary();
        let s_add = session.clone();
        let s_dup = session.clone();
        let s_del = session.clone();
        let s_html = session.clone();
        let mut edit_toggle = ui.show_edit_bar;
        let mut html_open = ui.html_editor_open;
        let mut html_buf = ui.html_editor_buf;

        rect()
            .width(Size::fill())
            .padding(Gaps::new(3.0, 8.0, 3.0, 8.0))
            .background(theme.color(ThemeRole::Hover))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(4.0)
            .overflow(Overflow::Clip)
            .child(
                GlassActionButton::new("+ Attr")
                    .tone(if edit_bar_open {
                        GlassActionTone::Primary
                    } else {
                        GlassActionTone::Ghost
                    })
                    .compact(true)
                    .on_press(move |_| edit_toggle.toggle()),
            )
            .child(
                GlassActionButton::new("Edit HTML")
                    .tone(if *html_open.read() {
                        GlassActionTone::Primary
                    } else {
                        GlassActionTone::Ghost
                    })
                    .compact(true)
                    .on_press(move |_| {
                        let next = !*html_open.peek();
                        html_open.set(next);
                        if next {
                            html_buf.set(String::new());
                            if let Some(ref s) = s_html {
                                s.send(DevToolsClientCommand::RequestOuterHtml {
                                    actor: actor_html.clone(),
                                });
                            }
                        }
                    }),
            )
            .child(
                GlassActionButton::new("+ Child")
                    .tone(GlassActionTone::Ghost)
                    .compact(true)
                    .on_press(move |_| {
                        if let Some(ref s) = s_add {
                            s.send(DevToolsClientCommand::AddChildElement {
                                actor: actor_add.clone(),
                            });
                        }
                    }),
            )
            .child(
                GlassActionButton::new("Duplicate")
                    .tone(GlassActionTone::Ghost)
                    .compact(true)
                    .on_press(move |_| {
                        if let Some(ref s) = s_dup {
                            s.send(DevToolsClientCommand::DuplicateNode {
                                actor: actor_dup.clone(),
                            });
                        }
                    }),
            )
            .child(
                GlassActionButton::new("Copy")
                    .tone(GlassActionTone::Ghost)
                    .compact(true)
                    .on_press(move |_| copy_to_clipboard(sel_summary.clone())),
            )
            .maybe_child(
                path_to_element(snapshot, &sel.actor)
                    .zip(save_element)
                    .map(|(path, save)| {
                        let tag = sel.node_name.clone();
                        GlassActionButton::new("Save SVG")
                            .tone(GlassActionTone::Ghost)
                            .compact(true)
                            .on_press(move |_| save.call((path.clone(), tag.clone())))
                    }),
            )
            .child(rect().width(Size::flex(1.0)))
            .child(
                GlassActionButton::new("Delete")
                    .tone(GlassActionTone::Ghost)
                    .compact(true)
                    .on_press(move |_| {
                        if let Some(ref s) = s_del {
                            s.send(DevToolsClientCommand::RemoveNode {
                                actor: actor_del.clone(),
                            });
                        }
                    }),
            )
    });

    // Inline attribute editor drawer
    let attr_editor = (edit_bar_open && selected_dom_node.is_some()).then(|| {
        let sel_actor = selected_dom_node.as_ref().unwrap().actor.clone();
        let s_attr = session.clone();
        let mut an = ui.attr_name_input;
        let mut av = ui.attr_val_input;
        rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .child(
                rect().width(Size::px(110.0)).child(
                    TextField::new(an)
                        .placeholder("attr name")
                        .padding(Gaps::new(3.0, 6.0, 3.0, 6.0))
                        .corner_radius(CornerRadius::new_all(5.0))
                        .background(theme.color(ThemeRole::Hover)),
                ),
            )
            .child(
                rect().width(Size::flex(1.0)).child(
                    TextField::new(av)
                        .placeholder("value (empty to remove)")
                        .padding(Gaps::new(3.0, 6.0, 3.0, 6.0))
                        .corner_radius(CornerRadius::new_all(5.0))
                        .background(theme.color(ThemeRole::Hover)),
                ),
            )
            .child(
                GlassActionButton::new("Apply")
                    .tone(GlassActionTone::Primary)
                    .compact(true)
                    .on_press(move |_| {
                        let k = an.peek().trim().to_string();
                        let v = av.peek().clone();
                        if !k.is_empty()
                            && let Some(ref s) = s_attr
                        {
                            let val = if v.is_empty() { None } else { Some(v) };
                            s.send(DevToolsClientCommand::ModifyAttributes {
                                actor: sel_actor.clone(),
                                modifications: vec![(k, val)],
                            });
                            an.set(String::new());
                            av.set(String::new());
                        }
                    }),
            )
    });

    // Inline outerHTML editor drawer
    let html_editor = (*ui.html_editor_open.read() && selected_dom_node.is_some()).then(|| {
        let sel_actor = selected_dom_node.as_ref().unwrap().actor.clone();
        let s_save = session.clone();
        let buf = ui.html_editor_buf;
        let mut open_state = ui.html_editor_open;
        rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 8.0, 6.0, 8.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .child(
                rect().width(Size::flex(1.0)).child(
                    TextField::new(buf)
                        .placeholder("Outer HTML…")
                        .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
                        .corner_radius(CornerRadius::new_all(6.0))
                        .background(theme.color(ThemeRole::Hover)),
                ),
            )
            .child(
                GlassActionButton::new("Save HTML")
                    .tone(GlassActionTone::Primary)
                    .compact(true)
                    .on_press(move |_| {
                        let html = buf.peek().clone();
                        if let Some(ref s) = s_save {
                            s.send(DevToolsClientCommand::SetOuterHtml {
                                actor: sel_actor.clone(),
                                html,
                            });
                        }
                        open_state.set(false);
                    }),
            )
    });

    // DOM Breadcrumbs bar along the bottom of the DOM tree
    let crumbs = snapshot.selected_breadcrumbs();
    let breadcrumbs = (!crumbs.is_empty()).then(|| {
        let mut row = rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
            .background(theme.color(ThemeRole::Hover))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(4.0)
            .overflow(Overflow::Clip);
        for (idx, (actor, text)) in crumbs.into_iter().enumerate() {
            if idx > 0 {
                row = row.child(
                    label()
                        .text("›")
                        .font_size(11.0)
                        .color(theme.color(ThemeRole::TextMuted)),
                );
            }
            let s_crumb = session.clone();
            let a_crumb = actor.clone();
            let is_last = snapshot.selected_node.as_deref() == Some(actor.as_str());
            row = row.child(
                rect()
                    .key(format!("crumb-{actor}"))
                    .padding(Gaps::new(1.0, 5.0, 1.0, 5.0))
                    .corner_radius(CornerRadius::new_all(4.0))
                    .background(if is_last {
                        theme.color(ThemeRole::Selection)
                    } else {
                        Color::TRANSPARENT
                    })
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |_| {
                        if let Some(ref s) = s_crumb {
                            s.send(DevToolsClientCommand::SelectNode { actor: a_crumb.clone() });
                        }
                    })
                    .child(
                        label()
                            .text(text)
                            .font_size(11.0)
                            .font_family("monospace")
                            .color(if is_last {
                                theme.color(ThemeRole::Text)
                            } else {
                                theme.color(ThemeRole::TextMuted)
                            })
                            .max_lines(1),
                    ),
            );
        }
        row
    });

    let left_pane = rect()
        .width(if is_narrow { Size::fill() } else { Size::flex(1.35) })
        .height(if is_narrow { Size::flex(1.1) } else { Size::fill() })
        .overflow(Overflow::Clip)
        .content(Content::Flex)
        .direction(Direction::Vertical)
        .child(
            rect()
                .width(Size::fill())
                .padding(Gaps::new(6.0, 8.0, 4.0, 8.0))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(6.0)
                .child(
                    rect().width(Size::flex(1.0)).child(
                        TextField::new(ui.dom_filter)
                            .placeholder("Search HTML or tag (Enter to jump)…")
                            .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
                            .corner_radius(CornerRadius::new_all(6.0))
                            .background(theme.color(ThemeRole::Hover))
                            .on_submit(move |q| {
                                if let Some(ref s) = query_sess {
                                    s.send(DevToolsClientCommand::QuerySelector { selector: q });
                                }
                            }),
                    ),
                )
                .child(
                    GlassActionButton::new("Refresh")
                        .tone(GlassActionTone::Ghost)
                        .compact(true)
                        .on_press(move |_| {
                            if let Some(ref sess) = refresh_sess {
                                sess.send(DevToolsClientCommand::RefreshDom);
                            }
                        }),
                ),
        )
        .maybe_child(node_actions_bar)
        .maybe_child(attr_editor)
        .maybe_child(html_editor)
        .child(
            ScrollView::new()
                .width(Size::fill())
                .height(Size::flex(1.0))
                .child(tree_list),
        )
        .maybe_child(breadcrumbs);

    // Right pane: Rules | Computed | Layout | Fonts
    let subtab = *ui.style_subtab.read();
    let style_tabs = rect()
        .width(Size::fill())
        .padding(Gaps::new(6.0, 8.0, 4.0, 8.0))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(4.0)
        .child(subtab_pill(theme, "Rules", subtab == 0, move |_| {
            ui.style_subtab.set(0)
        }))
        .child(subtab_pill(theme, "Computed", subtab == 1, move |_| {
            ui.style_subtab.set(1)
        }))
        .child(subtab_pill(theme, "Layout", subtab == 2, move |_| {
            ui.style_subtab.set(2)
        }))
        .child(subtab_pill(theme, "Fonts", subtab == 3, move |_| {
            ui.style_subtab.set(3)
        }));

    let style_search_row = (subtab == 0 || subtab == 1).then(|| {
        rect().width(Size::fill()).padding(Gaps::new(0.0, 8.0, 4.0, 8.0)).child(
            TextField::new(ui.style_filter)
                .placeholder("Filter styles…")
                .padding(Gaps::new(3.0, 8.0, 3.0, 8.0))
                .corner_radius(CornerRadius::new_all(6.0))
                .background(theme.color(ThemeRole::Hover)),
        )
    });

    let style_q = ui.style_filter.read().trim().to_ascii_lowercase();
    let mut style_body = rect()
        .width(Size::fill())
        .padding(Gaps::new(4.0, 10.0, 10.0, 10.0))
        .spacing(8.0);

    match subtab {
        0 => {
            // Live inline element.style editor card (always available on selected element!)
            if let Some(ref sel) = selected_dom_node
                && sel.node_type == 1
            {
                let cur_style = sel.inline_style_attr().to_string();
                let sel_actor = sel.actor.clone();
                let s_style = session.clone();
                let mut sp = ui.inline_style_prop;
                let mut sv = ui.inline_style_val;
                style_body = style_body.child(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
                        .corner_radius(CornerRadius::new_all(6.0))
                        .background(theme.color(ThemeRole::Hover))
                        .spacing(4.0)
                        .child(
                            label()
                                .text("element.style (live edit)")
                                .font_size(11.0)
                                .font_family("monospace")
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::Accent)),
                        )
                        .child(
                            rect()
                                .width(Size::fill())
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::center())
                                .spacing(4.0)
                                .child(
                                    rect().width(Size::flex(1.0)).child(
                                        TextField::new(sp)
                                            .placeholder("property")
                                            .padding(Gaps::new(3.0, 6.0, 3.0, 6.0))
                                            .corner_radius(CornerRadius::new_all(5.0))
                                            .background(theme.color(ThemeRole::Surface)),
                                    ),
                                )
                                .child(
                                    rect().width(Size::flex(1.0)).child(
                                        TextField::new(sv)
                                            .placeholder("value")
                                            .padding(Gaps::new(3.0, 6.0, 3.0, 6.0))
                                            .corner_radius(CornerRadius::new_all(5.0))
                                            .background(theme.color(ThemeRole::Surface)),
                                    ),
                                )
                                .child(
                                    GlassActionButton::new("Set")
                                        .tone(GlassActionTone::Primary)
                                        .compact(true)
                                        .on_press(move |_| {
                                            let prop = sp.peek().trim().to_string();
                                            let val = sv.peek().trim().to_string();
                                            if !prop.is_empty()
                                                && let Some(ref s) = s_style
                                            {
                                                let next = upsert_inline_css(&cur_style, &prop, &val);
                                                s.send(DevToolsClientCommand::ModifyAttributes {
                                                    actor: sel_actor.clone(),
                                                    modifications: vec![("style".to_string(), Some(next))],
                                                });
                                                sp.set(String::new());
                                                sv.set(String::new());
                                            }
                                        }),
                                ),
                        ),
                );
            }

            if snapshot.applied_rules.is_empty() {
                style_body = style_body.child(
                    label()
                        .text("Select an element to inspect applied CSS rules.")
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::TextMuted)),
                );
            } else {
                for (idx, rule) in snapshot.applied_rules.iter().enumerate() {
                    let matching_decls: Vec<_> = rule
                        .declarations
                        .iter()
                        .filter(|d| {
                            style_q.is_empty()
                                || d.name.to_ascii_lowercase().contains(&style_q)
                                || d.value.to_ascii_lowercase().contains(&style_q)
                                || rule.selector.to_ascii_lowercase().contains(&style_q)
                        })
                        .collect();
                    if !style_q.is_empty() && matching_decls.is_empty() {
                        continue;
                    }
                    if let Some(ref inh) = rule.inherited_from {
                        style_body = style_body.child(
                            label()
                                .text(format!("Inherited from {inh}"))
                                .font_size(10.5)
                                .color(theme.color(ThemeRole::TextMuted)),
                        );
                    }
                    let mut card = rect()
                        .key(format!("rule-{idx}"))
                        .width(Size::fill())
                        .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
                        .corner_radius(CornerRadius::new_all(6.0))
                        .background(theme.color(ThemeRole::Hover))
                        .spacing(2.0)
                        .child(
                            rect()
                                .width(Size::fill())
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .spacing(8.0)
                                .child(
                                    label()
                                        .text(rule.selector.clone())
                                        .width(Size::flex(1.0))
                                        .font_size(11.5)
                                        .font_family("monospace")
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(theme.color(ThemeRole::Text))
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                )
                                .child(
                                    label()
                                        .text(rule.source.clone())
                                        .font_size(10.5)
                                        .color(theme.color(ThemeRole::TextMuted))
                                        .max_lines(1),
                                ),
                        );
                    for decl in matching_decls {
                        let imp = if decl.important { " !important" } else { "" };
                        card = card.child(
                            rect()
                                .width(Size::fill())
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .spacing(4.0)
                                .child(
                                    label()
                                        .text(format!("  {}:", decl.name))
                                        .font_size(11.5)
                                        .font_family("monospace")
                                        .color(theme.color(ThemeRole::Info))
                                        .max_lines(1),
                                )
                                .child(
                                    label()
                                        .text(format!("{}{imp};", decl.value))
                                        .width(Size::flex(1.0))
                                        .font_size(11.5)
                                        .font_family("monospace")
                                        .color(if decl.valid {
                                            theme.color(ThemeRole::Text)
                                        } else {
                                            theme.color(ThemeRole::Warning)
                                        })
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                ),
                        );
                    }
                    style_body = style_body.child(card);
                }
            }
        }
        1 => {
            let filtered: Vec<_> = snapshot
                .computed_styles
                .iter()
                .filter(|(k, v)| {
                    style_q.is_empty()
                        || k.to_ascii_lowercase().contains(&style_q)
                        || v.to_ascii_lowercase().contains(&style_q)
                })
                .take(180)
                .collect();
            if filtered.is_empty() {
                style_body = style_body.child(
                    label()
                        .text("No matching computed styles.")
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::TextMuted)),
                );
            } else {
                for (prop, val) in filtered {
                    style_body = style_body.child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .spacing(8.0)
                            .child(
                                label()
                                    .text(prop.clone())
                                    .font_size(11.5)
                                    .font_family("monospace")
                                    .color(theme.color(ThemeRole::Info))
                                    .max_lines(1),
                            )
                            .child(rect().width(Size::flex(1.0)))
                            .child(
                                label()
                                    .text(val.clone())
                                    .font_size(11.5)
                                    .font_family("monospace")
                                    .color(theme.color(ThemeRole::Text))
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            ),
                    );
                }
            }
        }
        2 => {
            if !snapshot.layout_overlays.is_empty() {
                style_body = style_body.child(
                    label()
                        .text("Flexbox / Grid Overlays")
                        .font_size(11.0)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(theme.color(ThemeRole::TextMuted)),
                );
                for ov in &snapshot.layout_overlays {
                    let s_ov = session.clone();
                    let na = ov.node_actor.clone();
                    let kind = ov.kind;
                    style_body = style_body.child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
                            .corner_radius(CornerRadius::new_all(6.0))
                            .background(theme.color(ThemeRole::Hover))
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .child(
                                label()
                                    .text(format!("[{}] {}", ov.kind, ov.label))
                                    .width(Size::flex(1.0))
                                    .font_size(11.5)
                                    .font_family("monospace")
                                    .color(theme.color(ThemeRole::Text))
                                    .max_lines(1),
                            )
                            .child(
                                GlassActionButton::new(if ov.active { "Overlay On" } else { "Show Overlay" })
                                    .tone(if ov.active {
                                        GlassActionTone::Primary
                                    } else {
                                        GlassActionTone::Ghost
                                    })
                                    .compact(true)
                                    .on_press(move |_| {
                                        if let Some(ref s) = s_ov {
                                            s.send(DevToolsClientCommand::ToggleLayoutOverlay {
                                                node_actor: na.clone(),
                                                kind,
                                            });
                                        }
                                    }),
                            ),
                    );
                }
            }

            if let Some(ref bm) = snapshot.box_model {
                style_body = style_body
                    .child(
                        label()
                            .text(format!(
                                "{} × {}  ·  display: {}  ·  position: {}  ·  box-sizing: {}",
                                bm.width, bm.height, bm.display, bm.position, bm.box_sizing
                            ))
                            .font_size(11.5)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(box_ring(
                        theme,
                        "margin",
                        &bm.margin,
                        theme.rgba(ThemeRole::Warning).with_alpha(0.16).to_color(),
                        box_ring(
                            theme,
                            "border",
                            &bm.border,
                            theme.rgba(ThemeRole::Info).with_alpha(0.16).to_color(),
                            box_ring(
                                theme,
                                "padding",
                                &bm.padding,
                                theme.rgba(ThemeRole::Success).with_alpha(0.18).to_color(),
                                rect()
                                    .padding(Gaps::new(8.0, 14.0, 8.0, 14.0))
                                    .corner_radius(CornerRadius::new_all(6.0))
                                    .background(theme.color(ThemeRole::Selection))
                                    .child(
                                        label()
                                            .text(format!("{} × {}", bm.width, bm.height))
                                            .font_size(11.5)
                                            .font_family("monospace")
                                            .color(theme.color(ThemeRole::Text)),
                                    )
                                    .into_element(),
                            ),
                        ),
                    ));
            } else {
                style_body = style_body.child(
                    label()
                        .text("Select an element to view Box Model metrics.")
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::TextMuted)),
                );
            }
        }
        _ => {
            if snapshot.used_fonts.is_empty() {
                style_body = style_body.child(
                    label()
                        .text("No used fonts reported for this element.")
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::TextMuted)),
                );
            } else {
                for (i, font) in snapshot.used_fonts.iter().enumerate() {
                    style_body = style_body.child(
                        rect()
                            .key(format!("font-{i}"))
                            .width(Size::fill())
                            .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
                            .corner_radius(CornerRadius::new_all(6.0))
                            .background(theme.color(ThemeRole::Hover))
                            .spacing(2.0)
                            .child(
                                label()
                                    .text(font.name.clone())
                                    .font_size(12.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .child(
                                label()
                                    .text(format!(
                                        "family: {} · weight: {} · style: {}",
                                        font.css_family, font.weight, font.style
                                    ))
                                    .font_size(11.0)
                                    .font_family("monospace")
                                    .color(theme.color(ThemeRole::TextMuted)),
                            ),
                    );
                }
            }
        }
    }

    let right_pane = rect()
        .width(if is_narrow { Size::fill() } else { Size::flex(1.0) })
        .height(if is_narrow { Size::flex(1.0) } else { Size::fill() })
        .overflow(Overflow::Clip)
        .content(Content::Flex)
        .direction(Direction::Vertical)
        .child(style_tabs)
        .maybe_child(style_search_row)
        .child(
            ScrollView::new()
                .width(Size::fill())
                .height(Size::flex(1.0))
                .child(style_body),
        );

    rect()
        .width(Size::fill())
        .height(Size::fill())
        .direction(if is_narrow {
            Direction::Vertical
        } else {
            Direction::Horizontal
        })
        .content(Content::Flex)
        .child(left_pane)
        .child(
            rect()
                .width(if is_narrow { Size::fill() } else { Size::px(1.0) })
                .height(if is_narrow { Size::px(1.0) } else { Size::fill() })
                .background(theme.color(ThemeRole::Border)),
        )
        .child(right_pane)
        .into_element()
}

fn upsert_inline_css(existing: &str, prop: &str, val: &str) -> String {
    let prop_lc = prop.to_ascii_lowercase();
    let mut parts: Vec<String> = existing
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|decl| {
            decl.split_once(':')
                .is_none_or(|(k, _)| k.trim().to_ascii_lowercase() != prop_lc)
        })
        .map(ToString::to_string)
        .collect();
    if !val.is_empty() {
        parts.push(format!("{prop}: {val}"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("{};", parts.join("; "))
    }
}

fn box_ring(theme: &ResolvedTheme, title: &str, edges: &[String; 4], bg: Color, inner: Element) -> Element {
    rect()
        .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
        .corner_radius(CornerRadius::new_all(8.0))
        .background(bg)
        .border(
            Border::new()
                .width(1.0)
                .alignment(BorderAlignment::Inner)
                .fill(theme.color(ThemeRole::BorderSubtle)),
        )
        .cross_align(Alignment::center())
        .spacing(4.0)
        .child(
            label()
                .text(format!("{title} · top {}", edges[0]))
                .font_size(10.5)
                .font_family("monospace")
                .color(theme.color(ThemeRole::TextMuted)),
        )
        .child(
            rect()
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .child(
                    label()
                        .text(edges[3].clone())
                        .font_size(10.5)
                        .font_family("monospace")
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .child(inner)
                .child(
                    label()
                        .text(edges[1].clone())
                        .font_size(10.5)
                        .font_family("monospace")
                        .color(theme.color(ThemeRole::TextMuted)),
                ),
        )
        .child(
            label()
                .text(edges[2].clone())
                .font_size(10.5)
                .font_family("monospace")
                .color(theme.color(ThemeRole::TextMuted)),
        )
        .into_element()
}
