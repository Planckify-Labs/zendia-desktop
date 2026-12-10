/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Web page accessibility tree management and validation.
//!
//! Re-expresses Ladybird's `WebView::AccessibilityTreeManager` in Rust for the browser core:
//! sanitizes untrusted trees from WebContent (single root, cycle/shared-child rejection,
//! depth cap of 1000, orphan pruning), validates and applies incremental tree deltas
//! atomically, tracks DOM/document focus, detects live-region announcements, and defines
//! the accessibility actions forwarded to `HubServer::view_perform_accessibility_action`.

use std::collections::{HashMap, HashSet};

/// Maximum tree depth allowed during sanitization so hostile or malformed WebContent IPC
/// cannot overflow the UI process stack (matches Ladybird's `max_accessibility_tree_depth`).
pub const MAX_ACCESSIBILITY_TREE_DEPTH: usize = 1000;

/// Tri-state checkbox / radio / switch checked status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckedState {
    #[default]
    NotApplicable,
    Unchecked,
    Checked,
    Mixed,
}

/// Tri-state disclosure / tree / combobox expansion status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExpandedState {
    #[default]
    NotApplicable,
    Collapsed,
    Expanded,
}

/// Tri-state toggle button pressed status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PressedState {
    #[default]
    NotApplicable,
    NotPressed,
    Pressed,
    Mixed,
}

/// Axis-aligned rectangle in CSS pixels relative to the page viewport.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccessibilityRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// One node of a page's accessibility tree, matching `WebView::AccessibilityNodeData`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageAccessibilityNode {
    pub id: i64,
    pub parent_id: i64,
    pub child_ids: Vec<i64>,
    pub role: String,
    pub name: String,
    pub description: String,
    pub value: String,
    pub url: String,
    pub language: String,
    pub bounds: AccessibilityRect,
    pub is_focused: bool,
    pub is_disabled: bool,
    pub heading_level: i32,
    pub hierarchical_level: i32,
    pub live: String,
    pub column_span: i32,
    pub row_span: i32,
    pub cell_column_index: i32,
    pub table_row_count: i32,
    pub table_column_count: i32,
    pub table_caption_id: i64,
    pub table_summary: String,
    pub column_header_ids: Vec<i64>,
    pub row_header_ids: Vec<i64>,
    pub keybinding: String,
    pub value_numeric: Option<f64>,
    pub value_minimum: Option<f64>,
    pub value_maximum: Option<f64>,
    pub value_step: Option<f64>,
    pub is_selected: bool,
    pub checked_state: CheckedState,
    pub expanded_state: ExpandedState,
    pub is_editable: bool,
    pub is_multi_line: bool,
    pub is_password: bool,
    pub is_read_only: bool,
    pub is_required: bool,
    pub is_invalid: bool,
    pub is_multi_selectable: bool,
    pub pressed_state: PressedState,
    pub is_visited: bool,
    pub caret_offset: i32,
    pub selection_start: i32,
    pub selection_end: i32,
}

impl PageAccessibilityNode {
    /// Whether this node is an unnamed generic container (`<div>`, `<span>`) that adds no
    /// semantic meaning and should be flattened out when exposing children to AT-SPI / AccessKit.
    pub fn is_ignored_generic(&self) -> bool {
        self.role == "generic" && self.name.is_empty()
    }

    /// Whether this role can receive keyboard focus in the DOM.
    pub fn is_focusable_role(&self) -> bool {
        self.is_editable
            || self.is_focused
            || self.is_password
            || matches!(
                self.role.as_str(),
                "button"
                    | "link"
                    | "textbox"
                    | "searchbox"
                    | "checkbox"
                    | "radio"
                    | "combobox"
                    | "slider"
                    | "spinbutton"
                    | "menuitem"
                    | "menuitemcheckbox"
                    | "menuitemradio"
                    | "tab"
                    | "treeitem"
                    | "option"
                    | "switch"
            )
    }

    /// Whether activating (clicking/pressing) this node triggers an interactive control.
    pub fn is_clickable_role(&self) -> bool {
        matches!(
            self.role.as_str(),
            "button"
                | "link"
                | "checkbox"
                | "radio"
                | "menuitem"
                | "menuitemcheckbox"
                | "menuitemradio"
                | "tab"
                | "switch"
                | "option"
                | "treeitem"
                | "combobox"
        )
    }
}

/// Incremental update to a page's accessibility tree, matching `WebView::AccessibilityTreeDelta`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageAccessibilityDelta {
    pub changed_nodes: Vec<PageAccessibilityNode>,
    pub removed_ids: Vec<i64>,
}

/// Live-region announcement emitted when text in a polite or assertive region changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveRegionAnnouncement {
    pub text: String,
    pub politeness: String,
}

/// Accessibility action requested by an assistive technology, mapped to Hub's string verb.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageAccessibilityAction {
    Press,
    Focus,
    ScrollIntoView,
}

impl PageAccessibilityAction {
    /// Exact action verb expected by `Services/WebContent/ConnectionFromClient::perform_accessibility_action`.
    pub fn as_hub_action(self) -> &'static str {
        match self {
            Self::Press => "press",
            Self::Focus => "focus",
            Self::ScrollIntoView => "scroll_into_view",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "press" | "click" => Some(Self::Press),
            "focus" => Some(Self::Focus),
            "scroll_into_view" | "scroll-into-view" | "scrollintoview" => Some(Self::ScrollIntoView),
            _ => None,
        }
    }
}

/// Sanitized accessibility tree for one live Hub web view.
#[derive(Clone, Debug, Default)]
pub struct PageAccessibilityTree {
    nodes: HashMap<i64, PageAccessibilityNode>,
    root_id: i64,
    sequence: u64,
    whole_tree_was_repaired: bool,
    focused_id_from_content: Option<i64>,
    focus_shown_on_root: bool,
    generation: u64,
}

fn sanitize_tree(mut nodes: Vec<PageAccessibilityNode>) -> (Vec<PageAccessibilityNode>, i64, bool) {
    let mut index_by_id: HashMap<i64, usize> = HashMap::with_capacity(nodes.len());
    let mut root_id: i64 = -1;
    for (idx, node) in nodes.iter().enumerate() {
        if index_by_id.contains_key(&node.id) {
            continue;
        }
        index_by_id.insert(node.id, idx);
        if node.parent_id == -1 && root_id == -1 {
            root_id = node.id;
        }
    }
    if root_id == -1 {
        return (Vec::new(), -1, !nodes.is_empty());
    }

    let mut accepted_children: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut parent_of: HashMap<i64, i64> = HashMap::new();
    let mut visited: HashSet<i64> = HashSet::new();
    let mut queue: Vec<(i64, usize)> = Vec::new();

    visited.insert(root_id);
    parent_of.insert(root_id, -1);
    queue.push((root_id, 0));

    let mut head = 0;
    while head < queue.len() {
        let (id, depth) = queue[head];
        head += 1;
        let idx = index_by_id[&id];
        let mut kept = Vec::new();
        if depth < MAX_ACCESSIBILITY_TREE_DEPTH {
            for &child_id in &nodes[idx].child_ids {
                if !index_by_id.contains_key(&child_id) || visited.contains(&child_id) {
                    continue;
                }
                visited.insert(child_id);
                parent_of.insert(child_id, id);
                kept.push(child_id);
                queue.push((child_id, depth + 1));
            }
        }
        accepted_children.insert(id, kept);
    }

    let original_len = nodes.len();
    let mut repaired = false;
    let mut emitted: HashSet<i64> = HashSet::with_capacity(visited.len());
    let mut result = Vec::with_capacity(visited.len());

    for mut node in nodes.drain(..) {
        if !visited.contains(&node.id) || !emitted.insert(node.id) {
            continue;
        }
        let parent_id = parent_of[&node.id];
        let child_ids = accepted_children.remove(&node.id).unwrap_or_default();
        if node.parent_id != parent_id || node.child_ids != child_ids {
            repaired = true;
        }
        node.parent_id = parent_id;
        node.child_ids = child_ids;
        result.push(node);
    }
    if result.len() != original_len {
        repaired = true;
    }

    (result, root_id, repaired)
}

impl PageAccessibilityTree {
    pub fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            root_id: -1,
            sequence: 0,
            whole_tree_was_repaired: false,
            focused_id_from_content: None,
            focus_shown_on_root: false,
            generation: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() || self.root_id == -1
    }

    pub fn root_id(&self) -> Option<i64> {
        (self.root_id != -1 && self.nodes.contains_key(&self.root_id)).then_some(self.root_id)
    }

    pub fn root(&self) -> Option<&PageAccessibilityNode> {
        self.root_id().and_then(|id| self.nodes.get(&id))
    }

    pub fn node(&self, id: i64) -> Option<&PageAccessibilityNode> {
        self.nodes.get(&id)
    }

    pub fn nodes(&self) -> &HashMap<i64, PageAccessibilityNode> {
        &self.nodes
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
        self.root_id = -1;
        self.sequence = 0;
        self.whole_tree_was_repaired = false;
        self.focused_id_from_content = None;
        self.focus_shown_on_root = false;
        self.generation = self.generation.wrapping_add(1);
    }

    /// Replaces the held tree with a sanitized full tree snapshot and returns any live-region announcements.
    pub fn update_tree(&mut self, nodes: Vec<PageAccessibilityNode>, sequence: u64) -> Vec<LiveRegionAnnouncement> {
        let (sanitized, root_id, repaired) = sanitize_tree(nodes);
        let mut announcements = Vec::new();

        if !self.nodes.is_empty() {
            let new_by_id: HashMap<i64, &PageAccessibilityNode> = sanitized.iter().map(|n| (n.id, n)).collect();
            let mut announced_regions: HashSet<i64> = HashSet::new();

            for new_node in &sanitized {
                let mut live_value = "";
                let mut live_region_id = -1;
                let mut cursor = Some(new_node);
                while let Some(ancestor) = cursor {
                    if !ancestor.live.is_empty() {
                        live_value = ancestor.live.as_str();
                        live_region_id = ancestor.id;
                        break;
                    }
                    if ancestor.parent_id == -1 {
                        break;
                    }
                    cursor = new_by_id.get(&ancestor.parent_id).copied();
                }
                if live_value.is_empty() || live_value == "off" {
                    continue;
                }

                match self.nodes.get(&new_node.id) {
                    None => {
                        if !new_node.name.is_empty()
                            && self.nodes.contains_key(&live_region_id)
                            && announced_regions.insert(live_region_id)
                        {
                            announcements.push(LiveRegionAnnouncement {
                                text: new_node.name.clone(),
                                politeness: live_value.to_string(),
                            });
                        }
                    }
                    Some(old_node) => {
                        if old_node.name != new_node.name && !new_node.name.is_empty() {
                            announcements.push(LiveRegionAnnouncement {
                                text: new_node.name.clone(),
                                politeness: live_value.to_string(),
                            });
                        }
                    }
                }
            }
        }

        self.nodes.clear();
        self.root_id = root_id;
        self.sequence = sequence;
        self.whole_tree_was_repaired = repaired;
        self.focus_shown_on_root = false;
        self.focused_id_from_content = None;
        self.generation = self.generation.wrapping_add(1);

        for node in sanitized {
            if node.is_focused {
                self.focused_id_from_content = Some(node.id);
            }
            self.nodes.insert(node.id, node);
        }

        announcements
    }

    /// Validates and applies a sequenced delta atomically. Returns `None` if the delta does not match the held tree
    /// (caller should call `view_request_accessibility_tree` to fetch a fresh full tree); otherwise returns
    /// `(removed_ids, live_announcements)`.
    pub fn apply_delta(
        &mut self,
        delta: &PageAccessibilityDelta,
        base_sequence: u64,
        sequence: u64,
    ) -> Option<(Vec<i64>, Vec<LiveRegionAnnouncement>)> {
        if self.whole_tree_was_repaired || base_sequence != self.sequence || self.root_id == -1 {
            return None;
        }

        let mut changed: HashMap<i64, &PageAccessibilityNode> = HashMap::with_capacity(delta.changed_nodes.len());
        for node in &delta.changed_nodes {
            if node.id < 0 || changed.insert(node.id, node).is_some() {
                return None;
            }
        }

        let mut removed: HashSet<i64> = HashSet::with_capacity(delta.removed_ids.len());
        for &id in &delta.removed_ids {
            if id < 0
                || id == self.root_id
                || !self.nodes.contains_key(&id)
                || changed.contains_key(&id)
                || !removed.insert(id)
            {
                return None;
            }
        }

        let final_node = |id: i64| -> Option<&PageAccessibilityNode> {
            if let Some(n) = changed.get(&id) {
                return Some(*n);
            }
            if removed.contains(&id) {
                return None;
            }
            self.nodes.get(&id)
        };

        let mut new_parent: HashMap<i64, i64> = HashMap::new();
        for node in &delta.changed_nodes {
            for &child_id in &node.child_ids {
                if child_id < 0 || child_id == self.root_id || final_node(child_id).is_none() {
                    return None;
                }
                if new_parent.insert(child_id, node.id).is_some() {
                    return None;
                }
            }
        }

        let keeps_child_list = |id: i64| !changed.contains_key(&id) && !removed.contains(&id);

        for node in &delta.changed_nodes {
            if !self.nodes.contains_key(&node.id) && !new_parent.contains_key(&node.id) {
                return None;
            }
        }

        for (&child_id, &parent_id) in &new_parent {
            if let Some(old_parent) = self.nodes.get(&child_id).map(|n| n.parent_id)
                && old_parent != parent_id
                && keeps_child_list(old_parent)
            {
                return None;
            }
        }

        let check_left_behind = |id: i64| -> bool {
            self.nodes
                .get(&id)
                .map(|n| {
                    n.child_ids
                        .iter()
                        .all(|cid| removed.contains(cid) || new_parent.contains_key(cid))
                })
                .unwrap_or(false)
        };
        for node in &delta.changed_nodes {
            if self.nodes.contains_key(&node.id) && !check_left_behind(node.id) {
                return None;
            }
        }
        for &id in &removed {
            let old_parent = self.nodes.get(&id).map(|n| n.parent_id)?;
            if !check_left_behind(id) || keeps_child_list(old_parent) {
                return None;
            }
        }

        let final_parent_of = |id: i64| -> i64 {
            if let Some(&p) = new_parent.get(&id) {
                p
            } else {
                self.nodes.get(&id).map_or(-1, |n| n.parent_id)
            }
        };

        let mut depth_of: HashMap<i64, usize> = HashMap::new();
        depth_of.insert(self.root_id, 0);
        let mut walked: HashSet<i64> = HashSet::new();

        for (&moved_id, &parent_id) in &new_parent {
            if self.nodes.get(&moved_id).is_some_and(|n| n.parent_id == parent_id) {
                continue;
            }
            if walked.contains(&moved_id) {
                continue;
            }
            let mut chain: Vec<i64> = Vec::new();
            let mut cur = moved_id;
            while !depth_of.contains_key(&cur) {
                if chain.len() > MAX_ACCESSIBILITY_TREE_DEPTH {
                    return None;
                }
                chain.push(cur);
                cur = final_parent_of(cur);
                if cur == -1 {
                    return None;
                }
            }
            let mut depth = depth_of[&cur];
            for &cid in chain.iter().rev() {
                depth += 1;
                depth_of.insert(cid, depth);
            }
            if depth > MAX_ACCESSIBILITY_TREE_DEPTH {
                return None;
            }

            let mut stack = vec![(moved_id, depth)];
            while let Some((id, node_depth)) = stack.pop() {
                if !walked.insert(id) {
                    continue;
                }
                let node = final_node(id)?;
                if !node.child_ids.is_empty() && node_depth == MAX_ACCESSIBILITY_TREE_DEPTH {
                    return None;
                }
                for &child_id in &node.child_ids {
                    stack.push((child_id, node_depth + 1));
                }
            }
        }

        // Collect live-region announcements before mutating self.nodes.
        let mut announcements = Vec::new();
        let mut announced_regions: HashSet<i64> = HashSet::new();
        for changed_node in &delta.changed_nodes {
            if changed_node.name.is_empty() {
                continue;
            }
            let mut live_region_id = -1;
            let mut live_value = "";
            let mut cur = changed_node.id;
            while cur != -1 {
                let Some(ancestor) = final_node(cur) else {
                    break;
                };
                if !ancestor.live.is_empty() {
                    live_region_id = cur;
                    live_value = ancestor.live.as_str();
                    break;
                }
                cur = final_parent_of(cur);
            }
            if live_value.is_empty() || live_value == "off" {
                continue;
            }
            match self.nodes.get(&changed_node.id) {
                None => {
                    if !self.nodes.contains_key(&live_region_id) || !announced_regions.insert(live_region_id) {
                        continue;
                    }
                }
                Some(old) if old.name == changed_node.name => continue,
                Some(_) => {}
            }
            announcements.push(LiveRegionAnnouncement {
                text: changed_node.name.clone(),
                politeness: live_value.to_string(),
            });
        }

        let resolved_parents: Vec<i64> = delta
            .changed_nodes
            .iter()
            .map(|changed_node| {
                if changed_node.id == self.root_id {
                    -1
                } else {
                    final_parent_of(changed_node.id)
                }
            })
            .collect();

        for &id in &delta.removed_ids {
            self.nodes.remove(&id);
        }
        for (&child_id, &parent_id) in &new_parent {
            if !changed.contains_key(&child_id)
                && let Some(node) = self.nodes.get_mut(&child_id)
            {
                node.parent_id = parent_id;
            }
        }
        for (changed_node, parent_id) in delta.changed_nodes.iter().zip(resolved_parents) {
            let mut stored = changed_node.clone();
            stored.parent_id = parent_id;
            if stored.is_focused {
                self.focused_id_from_content = Some(stored.id);
            } else if self.focused_id_from_content == Some(stored.id) {
                self.focused_id_from_content = None;
            }
            self.nodes.insert(stored.id, stored);
        }
        if let Some(fid) = self.focused_id_from_content
            && !self.nodes.contains_key(&fid)
        {
            self.focused_id_from_content = None;
        }
        if self.focus_shown_on_root {
            self.focus_shown_on_root = false;
            for (&id, node) in &mut self.nodes {
                node.is_focused = Some(id) == self.focused_id_from_content;
            }
        }
        self.sequence = sequence;
        self.generation = self.generation.wrapping_add(1);

        Some((delta.removed_ids.clone(), announcements))
    }

    /// Marks the DOM node reported focused by `view_accessibility_focus_changed`.
    pub fn set_focused_node(&mut self, node_id: i64) {
        self.focused_id_from_content = self.nodes.contains_key(&node_id).then_some(node_id);
        self.focus_shown_on_root = false;
        for (&id, node) in &mut self.nodes {
            node.is_focused = id == node_id;
        }
        self.generation = self.generation.wrapping_add(1);
    }

    /// Marks the document root focused for AT navigation until the next content focus update.
    pub fn show_focus_on_root(&mut self) {
        self.focus_shown_on_root = true;
        let root = self.root_id;
        for (&id, node) in &mut self.nodes {
            node.is_focused = id == root;
        }
        self.generation = self.generation.wrapping_add(1);
    }

    /// Returns the currently focused node ID (excluding the root when no specific element is focused).
    pub fn focused_node_id(&self) -> Option<i64> {
        if self.focus_shown_on_root {
            return None;
        }
        if let Some(id) = self.focused_id_from_content
            && id != self.root_id
            && self.nodes.contains_key(&id)
        {
            return Some(id);
        }
        self.nodes
            .iter()
            .find_map(|(&id, n)| (n.is_focused && id != self.root_id).then_some(id))
    }

    /// Returns the effective AT focus target: the focused DOM node if present, else the document root.
    pub fn effective_focus_id(&self) -> Option<i64> {
        self.focused_node_id().or_else(|| self.root_id())
    }

    /// Collects unignored descendant children of `node_id`, flattening unnamed `generic` containers.
    pub fn exposed_children(&self, node_id: i64) -> Vec<i64> {
        let mut out = Vec::new();
        self.gather_unignored_children(node_id, &mut out);
        out
    }

    fn gather_unignored_children(&self, node_id: i64, out: &mut Vec<i64>) {
        let Some(node) = self.nodes.get(&node_id) else {
            return;
        };
        for &child_id in &node.child_ids {
            let Some(child) = self.nodes.get(&child_id) else {
                continue;
            };
            if child.is_ignored_generic() {
                self.gather_unignored_children(child_id, out);
            } else {
                out.push(child_id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_node(id: i64, parent_id: i64, role: &str, name: &str, children: Vec<i64>) -> PageAccessibilityNode {
        PageAccessibilityNode {
            id,
            parent_id,
            child_ids: children,
            role: role.to_string(),
            name: name.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn sanitize_breaks_cycles_and_prunes_orphans() {
        let mut tree = PageAccessibilityTree::new();
        let nodes = vec![
            make_node(1, -1, "document", "Doc", vec![2, 999]),
            // Cycle back to root + child 3
            make_node(2, 1, "heading", "Title", vec![1, 3]),
            make_node(3, 2, "text leaf", "Title", vec![]),
            // Orphan not reachable from root
            make_node(42, 40, "button", "Orphan", vec![]),
        ];
        tree.update_tree(nodes, 1);
        assert_eq!(tree.root_id(), Some(1));
        assert_eq!(tree.node(1).unwrap().child_ids, vec![2]);
        assert_eq!(tree.node(2).unwrap().child_ids, vec![3]);
        assert!(tree.node(42).is_none());
        // Repaired trees reject subsequent deltas so caller re-requests full tree.
        assert!(tree.apply_delta(&PageAccessibilityDelta::default(), 1, 2).is_none());
    }

    #[test]
    fn delta_updates_nodes_removes_nodes_and_announces_live_region() {
        let mut tree = PageAccessibilityTree::new();
        let mut live = make_node(2, 1, "status", "", vec![3]);
        live.live = "polite".to_string();
        let nodes = vec![
            make_node(1, -1, "document", "Doc", vec![2, 4]),
            live,
            make_node(3, 2, "text leaf", "Initial", vec![]),
            make_node(4, 1, "button", "Click me", vec![]),
        ];
        tree.update_tree(nodes, 10);

        let delta = PageAccessibilityDelta {
            changed_nodes: vec![
                make_node(1, -1, "document", "Doc", vec![2]),
                make_node(3, 2, "text leaf", "Saved!", vec![]),
            ],
            removed_ids: vec![4],
        };
        let (removed, announcements) = tree.apply_delta(&delta, 10, 11).expect("delta should apply");
        assert_eq!(removed, vec![4]);
        assert!(tree.node(4).is_none());
        assert_eq!(tree.node(3).unwrap().name, "Saved!");
        assert_eq!(tree.sequence(), 11);
        assert_eq!(announcements.len(), 1);
        assert_eq!(announcements[0].text, "Saved!");
        assert_eq!(announcements[0].politeness, "polite");
    }

    #[test]
    fn focus_tracking_and_generic_flattening() {
        let mut tree = PageAccessibilityTree::new();
        let nodes = vec![
            make_node(1, -1, "document", "Doc", vec![2]),
            make_node(2, 1, "generic", "", vec![3, 4]),
            make_node(3, 2, "heading", "Welcome", vec![]),
            make_node(4, 2, "button", "Submit", vec![]),
        ];
        tree.update_tree(nodes, 1);
        assert_eq!(tree.exposed_children(1), vec![3, 4]);
        assert_eq!(tree.effective_focus_id(), Some(1));

        tree.set_focused_node(4);
        assert_eq!(tree.focused_node_id(), Some(4));
        assert_eq!(tree.effective_focus_id(), Some(4));
        assert!(tree.node(4).unwrap().is_focused);

        tree.show_focus_on_root();
        assert_eq!(tree.focused_node_id(), None);
        assert_eq!(tree.effective_focus_id(), Some(1));
    }

    #[test]
    fn action_verb_round_trip() {
        assert_eq!(PageAccessibilityAction::Press.as_hub_action(), "press");
        assert_eq!(PageAccessibilityAction::Focus.as_hub_action(), "focus");
        assert_eq!(
            PageAccessibilityAction::ScrollIntoView.as_hub_action(),
            "scroll_into_view"
        );
        assert_eq!(
            PageAccessibilityAction::parse("click"),
            Some(PageAccessibilityAction::Press)
        );
    }
}
