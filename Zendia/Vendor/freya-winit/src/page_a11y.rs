//! Splices web-page AccessKit subtrees into Freya's native AccessKit tree (`TreeId::ROOT`)
//! so screen readers (Orca / AT-SPI on Linux, VoiceOver on macOS, NVDA on Windows) see
//! Zendia's chrome and loaded web content in a single unified accessibility tree.

use std::collections::{HashMap, HashSet};

use accesskit::{ActionRequest, Node, NodeId as AccessKitNodeId, TreeUpdate};
use freya_core::integration::{AccessibilityId, AccessibilityTree, Tree};
use winit::window::WindowId;

/// Reserved bit prefix for web-page AccessKit node IDs so they can never collide with
/// Freya's sequential `AccessibilityId` values (`0, 1, 2, ...`).
pub const PAGE_A11Y_NODE_PREFIX: u64 = 1u64 << 62;

/// Encodes `(view_id, engine_node_id)` into a collision-free AccessKit [`AccessKitNodeId`].
///
/// Layout: `[bit 63: 0][bit 62: 1][bits 61..38: 24-bit view_id][bits 37..0: 38-bit engine_node_id]`.
pub fn encode_page_node_id(view_id: u64, engine_node_id: i64) -> AccessKitNodeId {
    let view_bits = (view_id & 0x00FF_FFFF) << 38;
    let node_bits = (engine_node_id as u64) & 0x003F_FFFF_FFFF;
    AccessKitNodeId(PAGE_A11Y_NODE_PREFIX | view_bits | node_bits)
}

/// Returns true if `node_id` belongs to a spliced web-page subtree.
pub fn is_page_node_id(node_id: AccessKitNodeId) -> bool {
    (node_id.0 & PAGE_A11Y_NODE_PREFIX) != 0
}

/// A validated AccessKit subtree representing one web page hosted under a Freya `PageSurface`.
#[derive(Clone, Debug)]
pub struct PageA11ySubtree {
    /// Freya `AccessibilityId` of the `PageSurface` host element in `TreeId::ROOT`.
    pub host_a11y_id: AccessibilityId,
    /// Hub `view_id` owning this web page.
    pub view_id: u64,
    /// AccessKit ID of the page's `RootWebArea` node.
    pub root_id: AccessKitNodeId,
    /// Currently focused AccessKit node inside this page, if any.
    pub focused_id: Option<AccessKitNodeId>,
    /// All AccessKit nodes belonging to this page (must include `root_id` and every referenced child).
    pub nodes: Vec<(AccessKitNodeId, Node)>,
    /// Reverse lookup from AccessKit node ID -> `(view_id, engine_node_id)` for action dispatch.
    pub node_to_engine: HashMap<AccessKitNodeId, (u64, i64)>,
}

impl PageA11ySubtree {
    /// Validates AccessKit tree invariants (non-empty, `root_id` exists, every node reachable
    /// from `root_id` as a strict acyclic tree with no duplicate/shared children) so
    /// `accesskit_consumer` can never panic when splicing this subtree.
    pub fn is_valid(&self) -> bool {
        if self.nodes.is_empty() || !is_page_node_id(self.root_id) {
            return false;
        }
        let by_id: HashMap<AccessKitNodeId, &Node> = self.nodes.iter().map(|(id, n)| (*id, n)).collect();
        if by_id.len() != self.nodes.len() || !by_id.contains_key(&self.root_id) {
            return false;
        }
        let mut visited: HashSet<AccessKitNodeId> = HashSet::with_capacity(self.nodes.len());
        let mut stack = vec![self.root_id];
        visited.insert(self.root_id);
        while let Some(id) = stack.pop() {
            let Some(node) = by_id.get(&id) else {
                return false;
            };
            for &child in node.children() {
                if !by_id.contains_key(&child) || !visited.insert(child) {
                    return false;
                }
                stack.push(child);
            }
        }
        visited.len() == self.nodes.len()
    }

    /// Returns the valid AccessKit focus target inside this page (`focused_id` if present, else `root_id`).
    pub fn effective_focus_id(&self) -> AccessKitNodeId {
        if let Some(fid) = self.focused_id
            && self.nodes.iter().any(|(id, _)| *id == fid)
        {
            return fid;
        }
        self.root_id
    }
}

/// An assistive-technology action targeted at a spliced web-page node.
#[derive(Clone, Debug)]
pub struct PageA11yActionEvent {
    pub window_id: WindowId,
    pub view_id: u64,
    pub engine_node_id: i64,
    pub request: ActionRequest,
}

struct MountedEntry {
    subtree: PageA11ySubtree,
    /// True when the page subtree changed and its nodes must be included in the next AccessKit update.
    dirty: bool,
    /// True once `subtree.nodes` have been emitted into the active AccessKit tree since `Init`.
    attached_in_adapter: bool,
}

/// Per-window registry of mounted web-page AccessKit subtrees, indexed by Freya host `AccessibilityId`.
#[derive(Default)]
pub(crate) struct PageA11yRegistry {
    mounted: HashMap<AccessibilityId, MountedEntry>,
    /// Hosts whose web-page subtree was removed and need their AccessKit node re-emitted without the old child.
    detached_hosts: HashSet<AccessibilityId>,
}

impl PageA11yRegistry {
    /// Installs or clears the web-page AccessKit subtree mounted under `host_a11y_id`.
    pub fn set_subtree(&mut self, host_a11y_id: AccessibilityId, subtree: Option<PageA11ySubtree>) {
        match subtree {
            Some(sub) if sub.is_valid() => {
                self.detached_hosts.remove(&host_a11y_id);
                self.mounted.insert(
                    host_a11y_id,
                    MountedEntry {
                        subtree: sub,
                        dirty: true,
                        attached_in_adapter: false,
                    },
                );
            }
            _ => {
                if self.mounted.remove(&host_a11y_id).is_some() {
                    self.detached_hosts.insert(host_a11y_id);
                }
            }
        }
    }

    /// Updates the focused AccessKit node within `host_a11y_id`'s mounted page subtree.
    pub fn set_focus(&mut self, host_a11y_id: AccessibilityId, focused_id: Option<AccessKitNodeId>) -> bool {
        let Some(entry) = self.mounted.get_mut(&host_a11y_id) else {
            return false;
        };
        let valid_focus = focused_id.filter(|fid| entry.subtree.nodes.iter().any(|(id, _)| id == fid));
        if entry.subtree.focused_id == valid_focus {
            return false;
        }
        entry.subtree.focused_id = valid_focus;
        true
    }

    /// Marks all mounted subtrees unattached so the next `Init` re-emits every page node.
    pub fn reset_for_init(&mut self) {
        self.detached_hosts.clear();
        for entry in self.mounted.values_mut() {
            entry.dirty = true;
            entry.attached_in_adapter = false;
        }
    }

    /// Resolves an AccessKit action target back to `(view_id, engine_node_id)` if it belongs to a page subtree.
    pub fn resolve_action(&self, target_node: AccessKitNodeId) -> Option<(u64, i64)> {
        if !is_page_node_id(target_node) {
            return None;
        }
        for entry in self.mounted.values() {
            if let Some(&mapped) = entry.subtree.node_to_engine.get(&target_node) {
                return Some(mapped);
            }
        }
        None
    }

    /// Splices all live mounted web-page subtrees into a Freya [`TreeUpdate`] (`Init` or `ProcessUpdate`)
    /// right before it is submitted to `accesskit_winit::Adapter`.
    pub fn splice_into_update(
        &mut self,
        update: &mut TreeUpdate,
        accessibility: &AccessibilityTree,
        tree: &Tree,
        title: &str,
        is_init: bool,
    ) {
        if is_init {
            self.reset_for_init();
        }

        // Map existing nodes in `update.nodes` by AccessibilityId for O(1) patching.
        let mut index_by_id: HashMap<AccessKitNodeId, usize> = HashMap::with_capacity(update.nodes.len());
        for (idx, (id, _)) in update.nodes.iter().enumerate() {
            index_by_id.insert(*id, idx);
        }

        // Re-emit any detached host node (without old page root) if it is still alive in Freya's tree.
        let detached: Vec<AccessibilityId> = self.detached_hosts.drain().collect();
        for host_id in detached {
            if !index_by_id.contains_key(&host_id)
                && let Some(&freya_node_id) = accessibility.map.get(&host_id)
                && let Some(layout_node) = tree.layout.get(&freya_node_id)
            {
                let mut host_node = AccessibilityTree::create_node(freya_node_id, layout_node, tree, title);
                let live_children: Vec<AccessKitNodeId> = host_node
                    .children()
                    .iter()
                    .copied()
                    .filter(|cid| accessibility.map.contains_key(cid) || index_by_id.contains_key(cid))
                    .collect();
                host_node.set_children(live_children);
                let idx = update.nodes.len();
                update.nodes.push((host_id, host_node));
                index_by_id.insert(host_id, idx);
            }
        }

        for (&host_id, entry) in &mut self.mounted {
            // Only splice onto host nodes that currently exist in Freya's live accessibility tree.
            let Some(&freya_node_id) = accessibility.map.get(&host_id) else {
                entry.attached_in_adapter = false;
                continue;
            };
            let Some(layout_node) = tree.layout.get(&freya_node_id) else {
                entry.attached_in_adapter = false;
                continue;
            };

            let host_in_update = index_by_id.contains_key(&host_id);
            let need_emit_nodes = is_init || entry.dirty || !entry.attached_in_adapter;

            if host_in_update || need_emit_nodes {
                let host_idx = if let Some(&idx) = index_by_id.get(&host_id) {
                    idx
                } else {
                    let mut host_node = AccessibilityTree::create_node(freya_node_id, layout_node, tree, title);
                    let live_children: Vec<AccessKitNodeId> = host_node
                        .children()
                        .iter()
                        .copied()
                        .filter(|cid| accessibility.map.contains_key(cid) || index_by_id.contains_key(cid))
                        .collect();
                    host_node.set_children(live_children);
                    let idx = update.nodes.len();
                    update.nodes.push((host_id, host_node));
                    index_by_id.insert(host_id, idx);
                    idx
                };

                let host_node = &mut update.nodes[host_idx].1;
                if !host_node.children().contains(&entry.subtree.root_id) {
                    let mut children = host_node.children().to_vec();
                    children.push(entry.subtree.root_id);
                    host_node.set_children(children);
                }

                if need_emit_nodes {
                    for (page_id, page_node) in &entry.subtree.nodes {
                        update.nodes.push((*page_id, page_node.clone()));
                    }
                    entry.dirty = false;
                    entry.attached_in_adapter = true;
                }
            }
        }

        // If Freya's focus is currently on a mounted PageSurface host, expose the page's focused node
        // (or RootWebArea) as the AccessKit focus target so screen readers read inside the document.
        if let Some(entry) = self.mounted.get(&update.focus)
            && entry.attached_in_adapter
        {
            update.focus = entry.subtree.effective_focus_id();
        }
    }
}
