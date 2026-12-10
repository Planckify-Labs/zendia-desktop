/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Web-page IME event bus + AccessKit / AT-SPI bridge for Ladybird web views.
//!
//! - Channels bridging `freya-winit` callbacks (`with_ime_handler`, `with_accessibility_lifecycle_handler`,
//!   `with_page_accessibility_action_handler`) into [`BrowserRuntime`](crate::runtime::BrowserRuntime).
//! - Conversion from `hub_protocol::WebView_AccessibilityNodeData` -> [`PageAccessibilityNode`] and from a
//!   sanitized [`PageAccessibilityTree`] -> [`PageA11ySubtree`] ready to splice into Freya's `TreeId::ROOT`.
//! - Conversion from `accesskit::ActionRequest` -> `HubServer::ViewPerformAccessibilityAction`.

use crate::ui::page::surface_store::SurfaceRect;
use freya::prelude::AccessibilityId;
use freya::winit::window::WindowId as OsWindowId;
use freya_winit::accesskit::{Action, Live, Node, Rect, Role, Toggled};
use freya_winit::page_a11y::{PageA11yActionEvent, PageA11ySubtree, encode_page_node_id};
use freya_winit::page_ime::PageImeEvent;
use hub_protocol::{
    WebView_AccessibilityNodeData, WebView_AccessibilityNodeData_CheckedState,
    WebView_AccessibilityNodeData_ExpandedState, WebView_AccessibilityNodeData_PressedState,
    WebView_AccessibilityTreeDelta, WebView_ViewImplementation_InputMethodState,
};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use zendia_browser_core::accessibility::{
    AccessibilityRect, CheckedState, ExpandedState, PageAccessibilityAction, PageAccessibilityDelta,
    PageAccessibilityNode, PageAccessibilityTree, PressedState,
};
use zendia_browser_core::ime::{ImeCaretRect, PageImeState};

// =====================================================================================================================
// Process-wide channels from freya-winit LaunchConfig callbacks
// =====================================================================================================================

fn ime_channel() -> &'static (
    async_channel::Sender<PageImeEvent>,
    async_channel::Receiver<PageImeEvent>,
) {
    static CHAN: OnceLock<(
        async_channel::Sender<PageImeEvent>,
        async_channel::Receiver<PageImeEvent>,
    )> = OnceLock::new();
    CHAN.get_or_init(async_channel::unbounded)
}

pub fn emit_ime_event(event: PageImeEvent) {
    let _ = ime_channel().0.try_send(event);
}

pub fn ime_event_receiver() -> async_channel::Receiver<PageImeEvent> {
    ime_channel().1.clone()
}

type A11yLifecycleChannel = (
    async_channel::Sender<(OsWindowId, bool)>,
    async_channel::Receiver<(OsWindowId, bool)>,
);

fn a11y_lifecycle_channel() -> &'static A11yLifecycleChannel {
    static CHAN: OnceLock<A11yLifecycleChannel> = OnceLock::new();
    CHAN.get_or_init(async_channel::unbounded)
}

pub fn emit_a11y_lifecycle(window_id: OsWindowId, active: bool) {
    let _ = a11y_lifecycle_channel().0.try_send((window_id, active));
}

pub fn a11y_lifecycle_receiver() -> async_channel::Receiver<(OsWindowId, bool)> {
    a11y_lifecycle_channel().1.clone()
}

fn page_a11y_action_channel() -> &'static (
    async_channel::Sender<PageA11yActionEvent>,
    async_channel::Receiver<PageA11yActionEvent>,
) {
    static CHAN: OnceLock<(
        async_channel::Sender<PageA11yActionEvent>,
        async_channel::Receiver<PageA11yActionEvent>,
    )> = OnceLock::new();
    CHAN.get_or_init(async_channel::unbounded)
}

pub fn emit_page_a11y_action(event: PageA11yActionEvent) {
    let _ = page_a11y_action_channel().0.try_send(event);
}

pub fn page_a11y_action_receiver() -> async_channel::Receiver<PageA11yActionEvent> {
    page_a11y_action_channel().1.clone()
}

static SCREEN_READER_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn is_screen_reader_active() -> bool {
    SCREEN_READER_ACTIVE.load(Ordering::Acquire)
}

pub fn set_screen_reader_active(active: bool) {
    SCREEN_READER_ACTIVE.store(active, Ordering::Release);
}

// =====================================================================================================================
// Hub <-> Core conversions for IME & Accessibility
// =====================================================================================================================

/// Converts Hub's `WebView::ViewImplementation::InputMethodState` into browser-core's [`PageImeState`].
pub fn page_ime_state_from_hub(state: &WebView_ViewImplementation_InputMethodState) -> PageImeState {
    PageImeState {
        is_enabled: state.is_enabled,
        cursor_position: state.cursor_position,
        anchor_position: state.anchor_position,
        text_before_cursor: state.text_before_cursor.to_string_lossy(),
        text_after_cursor: state.text_after_cursor.to_string_lossy(),
        caret_rect: state.caret_rect.as_ref().map(|r| ImeCaretRect {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        }),
    }
}

/// Converts one `hub_protocol::WebView_AccessibilityNodeData` into [`PageAccessibilityNode`].
pub fn a11y_node_from_hub(raw: &WebView_AccessibilityNodeData) -> PageAccessibilityNode {
    // The details that fewer nodes have come apart, and a node without any has the defaults.
    let default_details = hub_protocol::WebView_AccessibilityNodeDetails::default();
    let details = raw.details.as_ref().unwrap_or(&default_details);
    let text = |value: &hub_protocol::IpcUtf8String| value.as_str().unwrap_or_default().to_string();
    PageAccessibilityNode {
        id: raw.id,
        parent_id: raw.parent_id,
        child_ids: raw.child_ids.clone(),
        role: raw.role.to_string_lossy(),
        name: text(&raw.name),
        description: text(&details.description),
        value: text(&details.value),
        url: text(&details.url),
        language: text(&details.language),
        bounds: AccessibilityRect {
            x: raw.bounds.x,
            y: raw.bounds.y,
            width: raw.bounds.width,
            height: raw.bounds.height,
        },
        is_focused: raw.is_focused,
        is_disabled: raw.is_disabled,
        heading_level: raw.heading_level,
        hierarchical_level: raw.hierarchical_level,
        live: text(&details.live),
        column_span: details.column_span,
        row_span: details.row_span,
        cell_column_index: details.cell_column_index,
        table_row_count: details.table_row_count,
        table_column_count: details.table_column_count,
        table_caption_id: details.table_caption_id,
        table_summary: text(&details.table_summary),
        column_header_ids: details.column_header_ids.clone(),
        row_header_ids: details.row_header_ids.clone(),
        keybinding: text(&details.keybinding),
        value_numeric: details.value_numeric,
        value_minimum: details.value_minimum,
        value_maximum: details.value_maximum,
        value_step: details.value_step,
        is_selected: raw.is_selected,
        checked_state: match raw.checked_state {
            WebView_AccessibilityNodeData_CheckedState::NotApplicable => CheckedState::NotApplicable,
            WebView_AccessibilityNodeData_CheckedState::Unchecked => CheckedState::Unchecked,
            WebView_AccessibilityNodeData_CheckedState::Checked => CheckedState::Checked,
            WebView_AccessibilityNodeData_CheckedState::Mixed => CheckedState::Mixed,
        },
        expanded_state: match raw.expanded_state {
            WebView_AccessibilityNodeData_ExpandedState::NotApplicable => ExpandedState::NotApplicable,
            WebView_AccessibilityNodeData_ExpandedState::Collapsed => ExpandedState::Collapsed,
            WebView_AccessibilityNodeData_ExpandedState::Expanded => ExpandedState::Expanded,
        },
        is_editable: raw.is_editable,
        is_multi_line: raw.is_multi_line,
        is_password: raw.is_password,
        is_read_only: raw.is_read_only,
        is_required: raw.is_required,
        is_invalid: raw.is_invalid,
        is_multi_selectable: raw.is_multi_selectable,
        pressed_state: match raw.pressed_state {
            WebView_AccessibilityNodeData_PressedState::NotApplicable => PressedState::NotApplicable,
            WebView_AccessibilityNodeData_PressedState::NotPressed => PressedState::NotPressed,
            WebView_AccessibilityNodeData_PressedState::Pressed => PressedState::Pressed,
            WebView_AccessibilityNodeData_PressedState::Mixed => PressedState::Mixed,
        },
        is_visited: raw.is_visited,
        caret_offset: raw.caret_offset,
        selection_start: raw.selection_start,
        selection_end: raw.selection_end,
    }
}

pub fn a11y_delta_from_hub(raw: &WebView_AccessibilityTreeDelta) -> PageAccessibilityDelta {
    PageAccessibilityDelta {
        changed_nodes: raw.changed_nodes.iter().map(a11y_node_from_hub).collect(),
        removed_ids: raw.removed_ids.clone(),
    }
}

/// Maps an AccessKit [`Action`] received from AT-SPI / a screen reader onto a Ladybird engine action verb.
pub fn map_accesskit_action(action: Action) -> Option<PageAccessibilityAction> {
    match action {
        Action::Click => Some(PageAccessibilityAction::Press),
        Action::Focus => Some(PageAccessibilityAction::Focus),
        Action::ScrollIntoView => Some(PageAccessibilityAction::ScrollIntoView),
        _ => None,
    }
}

// =====================================================================================================================
// PageAccessibilityTree -> AccessKit PageA11ySubtree builder
// =====================================================================================================================

fn map_web_role(node: &PageAccessibilityNode) -> Role {
    match node.role.as_str() {
        "document" | "root web area" => Role::RootWebArea,
        "heading" => Role::Heading,
        "link" => Role::Link,
        "button" => Role::Button,
        "checkbox" | "check box" => Role::CheckBox,
        "radio" | "radio button" => Role::RadioButton,
        "switch" => Role::Switch,
        "textbox" | "text box" | "entry" => {
            if node.is_password {
                Role::PasswordInput
            } else if node.is_multi_line {
                Role::MultilineTextInput
            } else {
                Role::TextInput
            }
        }
        "searchbox" | "search box" => Role::SearchInput,
        "combobox" | "combo box" => Role::ComboBox,
        "listbox" => Role::ListBox,
        "option" => Role::ListBoxOption,
        "paragraph" => Role::Paragraph,
        "text leaf" | "static text" | "text" => Role::Label,
        "img" | "image" => Role::Image,
        "list" => Role::List,
        "listitem" | "list item" => Role::ListItem,
        "navigation" => Role::Navigation,
        "main" => Role::Main,
        "banner" => Role::Banner,
        "contentinfo" => Role::ContentInfo,
        "complementary" => Role::Complementary,
        "form" => Role::Form,
        "region" => Role::Region,
        "article" => Role::Article,
        "section" => Role::Section,
        "table" | "grid" | "treegrid" => Role::Table,
        "row" => Role::Row,
        "cell" | "gridcell" => Role::Cell,
        "columnheader" => Role::ColumnHeader,
        "rowheader" => Role::RowHeader,
        "dialog" => Role::Dialog,
        "alertdialog" => Role::AlertDialog,
        "alert" => Role::Alert,
        "status" => Role::Status,
        "progressbar" => Role::ProgressIndicator,
        "slider" => Role::Slider,
        "spinbutton" => Role::SpinButton,
        "tab" => Role::Tab,
        "tablist" => Role::TabList,
        "tabpanel" => Role::TabPanel,
        "menu" => Role::Menu,
        "menubar" => Role::MenuBar,
        "menuitem" => Role::MenuItem,
        "menuitemcheckbox" => Role::MenuItemCheckBox,
        "menuitemradio" => Role::MenuItemRadio,
        "toolbar" => Role::Toolbar,
        "separator" => Role::Splitter,
        "blockquote" => Role::Blockquote,
        "code" => Role::Code,
        "group" => Role::Group,
        "figure" => Role::Figure,
        "caption" => Role::Caption,
        "note" => Role::Note,
        "search" => Role::Search,
        "tree" => Role::Tree,
        "treeitem" => Role::TreeItem,
        _ => Role::GenericContainer,
    }
}

/// Collects text from immediate/descendant `"text leaf"` nodes when a semantic node (such as a heading,
/// link, or button) carries its text in child leaves instead of `node.name`.
fn fallback_text_from_children(tree: &PageAccessibilityTree, node_id: i64, depth: usize) -> String {
    if depth > 6 {
        return String::new();
    }
    let mut parts = Vec::new();
    for child_id in tree.exposed_children(node_id) {
        if let Some(child) = tree.node(child_id) {
            if matches!(child.role.as_str(), "text leaf" | "static text" | "text") {
                if !child.name.is_empty() {
                    parts.push(child.name.clone());
                }
            } else {
                let nested = fallback_text_from_children(tree, child_id, depth + 1);
                if !nested.is_empty() {
                    parts.push(nested);
                }
            }
        }
    }
    parts.join(" ").trim().to_string()
}

/// Converts a sanitized [`PageAccessibilityTree`] into a validated [`PageA11ySubtree`] anchored to
/// `host_a11y_id` with window-relative physical bounds.
pub fn build_accesskit_subtree(
    tree: &PageAccessibilityTree,
    view_id: u64,
    host_a11y_id: AccessibilityId,
    surface_rect: Option<SurfaceRect>,
    zoom_level: f32,
) -> Option<PageA11ySubtree> {
    let root_engine_id = tree.root_id()?;
    let dpr = surface_rect.map_or(1.0, |r| {
        if r.device_pixel_ratio.is_finite() && r.device_pixel_ratio > 0.05 {
            r.device_pixel_ratio
        } else {
            1.0
        }
    });
    let zoom = if zoom_level.is_finite() && zoom_level > 0.05 {
        f64::from(zoom_level)
    } else {
        1.0
    };
    let origin_x_phys = surface_rect.map_or(0.0, |r| f64::from(r.x) * dpr);
    let origin_y_phys = surface_rect.map_or(0.0, |r| f64::from(r.y) * dpr);
    let css_to_phys = dpr * zoom;

    let mut nodes = Vec::new();
    let mut node_to_engine = HashMap::new();
    let mut visited = HashSet::new();

    // Traverse from root using `exposed_children` (which flattens unnamed generic containers cleanly).
    let mut stack = vec![root_engine_id];
    visited.insert(root_engine_id);

    while let Some(engine_id) = stack.pop() {
        let Some(raw) = tree.node(engine_id) else {
            continue;
        };
        let ak_id = encode_page_node_id(view_id, engine_id);
        let role = map_web_role(raw);
        let mut ak_node = Node::new(role);

        // Compute children (guarding against any unexpected duplicates).
        let mut child_ak_ids = Vec::new();
        for child_engine_id in tree.exposed_children(engine_id) {
            if visited.insert(child_engine_id) {
                child_ak_ids.push(encode_page_node_id(view_id, child_engine_id));
                stack.push(child_engine_id);
            }
        }
        if !child_ak_ids.is_empty() {
            ak_node.set_children(child_ak_ids);
        }

        // Bounds in physical window pixels (matches Freya's `AccessibilityTree::create_node`).
        let x0 = origin_x_phys + f64::from(raw.bounds.x) * css_to_phys;
        let y0 = origin_y_phys + f64::from(raw.bounds.y) * css_to_phys;
        let w = f64::from(raw.bounds.width.max(0)) * css_to_phys;
        let h = f64::from(raw.bounds.height.max(0)) * css_to_phys;
        ak_node.set_bounds(Rect {
            x0,
            y0,
            x1: x0 + w,
            y1: y0 + h,
        });

        // Accessible name / value.
        // NB: `accesskit_atspi_common` reads `Role::Label`'s AT-SPI name from `value()`, whereas
        // semantic roles (`Heading`, `Link`, `Button`, `CheckBox`, `TextInput`, etc.) read from `label()`.
        let effective_name = if !raw.name.is_empty() {
            raw.name.clone()
        } else if matches!(
            role,
            Role::Heading
                | Role::Link
                | Role::Button
                | Role::CheckBox
                | Role::RadioButton
                | Role::Switch
                | Role::Tab
                | Role::MenuItem
                | Role::ListItem
        ) {
            fallback_text_from_children(tree, engine_id, 0)
        } else {
            String::new()
        };

        if role == Role::Label {
            if !effective_name.is_empty() {
                ak_node.set_value(effective_name);
            }
        } else {
            if !effective_name.is_empty() {
                ak_node.set_label(effective_name);
            }
            if !raw.value.is_empty() {
                ak_node.set_value(raw.value.clone());
            }
        }

        if !raw.description.is_empty() {
            ak_node.set_description(raw.description.clone());
        }
        if !raw.url.is_empty() {
            ak_node.set_url(raw.url.clone());
        }
        if !raw.language.is_empty() {
            ak_node.set_language(raw.language.clone());
        }
        if raw.heading_level > 0 {
            ak_node.set_level(raw.heading_level as usize);
        } else if raw.hierarchical_level > 0 {
            ak_node.set_level(raw.hierarchical_level as usize);
        }
        if !raw.keybinding.is_empty() {
            ak_node.set_keyboard_shortcut(raw.keybinding.clone());
        }

        if raw.is_disabled {
            ak_node.set_disabled();
        }
        if raw.is_read_only {
            ak_node.set_read_only();
        }
        if raw.is_required {
            ak_node.set_required();
        }
        if raw.is_selected {
            ak_node.set_selected(true);
        }
        if raw.is_multi_selectable {
            ak_node.set_multiselectable();
        }
        if raw.is_visited {
            ak_node.set_visited();
        }

        match raw.checked_state {
            CheckedState::Unchecked => ak_node.set_toggled(Toggled::False),
            CheckedState::Checked => ak_node.set_toggled(Toggled::True),
            CheckedState::Mixed => ak_node.set_toggled(Toggled::Mixed),
            CheckedState::NotApplicable => match raw.pressed_state {
                PressedState::NotPressed => ak_node.set_toggled(Toggled::False),
                PressedState::Pressed => ak_node.set_toggled(Toggled::True),
                PressedState::Mixed => ak_node.set_toggled(Toggled::Mixed),
                PressedState::NotApplicable => {}
            },
        }
        match raw.expanded_state {
            ExpandedState::Collapsed => ak_node.set_expanded(false),
            ExpandedState::Expanded => ak_node.set_expanded(true),
            ExpandedState::NotApplicable => {}
        }

        match raw.live.as_str() {
            "polite" => ak_node.set_live(Live::Polite),
            "assertive" => ak_node.set_live(Live::Assertive),
            "off" => ak_node.set_live(Live::Off),
            _ => {}
        }

        if let Some(val) = raw.value_numeric {
            ak_node.set_numeric_value(val);
        }
        if let Some(min) = raw.value_minimum {
            ak_node.set_min_numeric_value(min);
        }
        if let Some(max) = raw.value_maximum {
            ak_node.set_max_numeric_value(max);
        }
        if let Some(step) = raw.value_step {
            ak_node.set_numeric_value_step(step);
        }

        // Actions exposed over AT-SPI (`Action` & `Component` interfaces).
        ak_node.add_action(Action::ScrollIntoView);
        if !raw.is_disabled {
            if raw.is_focusable_role() {
                ak_node.add_action(Action::Focus);
            }
            if raw.is_clickable_role() {
                ak_node.add_action(Action::Click);
            }
        }

        node_to_engine.insert(ak_id, (view_id, engine_id));
        nodes.push((ak_id, ak_node));
    }

    let root_ak_id = encode_page_node_id(view_id, root_engine_id);
    let focused_ak_id = tree
        .effective_focus_id()
        .map(|fid| encode_page_node_id(view_id, fid))
        .filter(|ak| node_to_engine.contains_key(ak));

    let subtree = PageA11ySubtree {
        host_a11y_id,
        view_id,
        root_id: root_ak_id,
        focused_id: focused_ak_id,
        nodes,
        node_to_engine,
    };

    subtree.is_valid().then_some(subtree)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: i64, parent_id: i64, role: &str, name: &str, children: Vec<i64>) -> PageAccessibilityNode {
        PageAccessibilityNode {
            id,
            parent_id,
            child_ids: children,
            role: role.to_string(),
            name: name.to_string(),
            bounds: AccessibilityRect {
                x: 10,
                y: 20,
                width: 120,
                height: 32,
            },
            ..Default::default()
        }
    }

    #[test]
    fn builds_valid_accesskit_subtree_with_roles_actions_and_focus() {
        let mut tree = PageAccessibilityTree::new();
        let mut h1 = node(3, 2, "heading", "Hello World", vec![]);
        h1.heading_level = 1;
        let mut link = node(4, 2, "link", "Read more", vec![]);
        link.url = "https://example.test/more".to_string();
        let btn = node(5, 2, "button", "Subscribe", vec![]);
        tree.update_tree(
            vec![
                node(1, -1, "document", "Test Page", vec![2]),
                node(2, 1, "generic", "", vec![3, 4, 5]),
                h1,
                link,
                btn,
            ],
            1,
        );
        tree.set_focused_node(5);

        let rect = SurfaceRect {
            x: 200.0,
            y: 48.0,
            width: 800.0,
            height: 600.0,
            device_pixel_ratio: 1.0,
        };
        let subtree =
            build_accesskit_subtree(&tree, 7, AccessibilityId(42), Some(rect), 1.0).expect("subtree should be valid");
        assert!(subtree.is_valid());
        assert_eq!(subtree.root_id, encode_page_node_id(7, 1));
        assert_eq!(subtree.focused_id, Some(encode_page_node_id(7, 5)));
        // Unnamed generic (id=2) was flattened out: document + h1 + link + btn = 4 nodes.
        assert_eq!(subtree.nodes.len(), 4);

        let btn_ak_id = encode_page_node_id(7, 5);
        assert_eq!(subtree.node_to_engine.get(&btn_ak_id), Some(&(7, 5)));
        let btn_node = subtree
            .nodes
            .iter()
            .find(|(id, _)| *id == btn_ak_id)
            .map(|(_, n)| n)
            .unwrap();
        assert_eq!(btn_node.role(), Role::Button);
        assert_eq!(btn_node.label(), Some("Subscribe"));
        assert!(btn_node.supports_action(Action::Click));
        assert!(btn_node.supports_action(Action::Focus));
        assert!(btn_node.supports_action(Action::ScrollIntoView));
    }
}
