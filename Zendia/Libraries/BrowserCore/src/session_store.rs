// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The session kept in the profile, `session.json`: everything the old Zendia's (Zen's) session manager restored at
//! start (`browser.startup.page = 3`) — all normal windows, their spaces with names, icons and colours, pinned tabs,
//! essentials, folders, split views, each tab's unloaded state and engine back/forward history snapshot, which tab and
//! space were in front per window, recently closed tabs, and recently closed windows.
//!
//! Restoring loads only the active tab of each restored window; every other tab waits, unloaded, until it is chosen
//! (`browser.sessionstore.restore_pinned_tabs_on_demand` and the restore-on-demand default). Private windows and
//! private tabs are never written.

use crate::model::{
    BrowserModel, Essential, FaviconImage, Folder, FolderId, HistoryEntry, HistoryEntryId, MAX_FAVICON_SIDE, PinnedTab,
    SessionHistoryBlob, Space, SpaceGradient, SpaceId, SplitDirection, SplitGroup, SplitGroupId, Tab, TabId, TabKind,
    Window, WindowId,
};
use crate::space_appearance::SpaceAppearance;
use crate::windows::{ClosedWindowEntry, WindowKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

pub const SESSION_FILE: &str = "session.json";
pub const SESSION_VERSION: u32 = 3;
/// Recently closed tabs kept (`browser.sessionstore.max_tabs_undo`, 25).
pub const CLOSED_TABS_KEPT: usize = 25;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionFile {
    pub version: u32,
    pub saved_at: u64,
    pub windows: Vec<WindowRecord>,
    pub closed_tabs: Vec<ClosedTabRecord>,
    pub closed_windows: Vec<ClosedWindowRecord>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowRecord {
    /// `normal` (synced) or `blank` (unsynced). Empty defaults to `normal` for v2 compatibility.
    pub kind: String,
    pub spaces: Vec<SpaceRecord>,
    pub active_space: Option<usize>,
    pub tabs: Vec<TabRecord>,
    pub folders: Vec<FolderRecord>,
    pub splits: Vec<SplitRecord>,
    pub active_tab: Option<usize>,
    /// When a secondary synced window had a shared pinned/essential tab active, its index in `windows[0].tabs`.
    pub active_shared_tab: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpaceRecord {
    pub name: String,
    pub icon: String,
    pub stops: Vec<[u8; 3]>,
    pub angle: f32,
    pub opacity: f32,
    pub last_active_tab: Option<usize>,
    /// The container ("Profile") whose browsing session the space's tabs open in; none for the ordinary session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    /// What its colours were chosen as, and whether it's light or dark by itself. `stops` is only what they mixed to
    /// when the session was saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub appearance: Option<SpaceAppearance>,
}

/// What was chosen for how a space looks: none if nothing was.
fn space_look(model: &BrowserModel, space_id: SpaceId) -> Option<SpaceAppearance> {
    let appearance = SpaceAppearance {
        // Kept as the space's container.
        profile: SpaceAppearance::default().profile,
        ..model.space_appearances.get(&space_id)?.clone()
    };
    (appearance != SpaceAppearance::default()).then_some(appearance)
}

/// A space's container, as the session keeps it: none for the ordinary session ("Default").
fn space_container(model: &BrowserModel, space_id: SpaceId) -> Option<String> {
    let profile = model.space_appearance(space_id).profile;
    let profile = profile.trim();
    (!profile.is_empty() && !profile.eq_ignore_ascii_case("default")).then(|| profile.to_string())
}

/// Gives a restored space its look and its container back.
fn restore_space_appearance(model: &mut BrowserModel, space_id: SpaceId, record: &SpaceRecord) {
    if let Some(look) = &record.appearance {
        model.space_appearances.insert(space_id, look.clone());
    }
    if let Some(container) = &record.container {
        let mut appearance = model.space_appearance(space_id);
        appearance.profile = container.clone();
        model.space_appearances.insert(space_id, appearance);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabRecord {
    pub url: String,
    pub title: String,
    pub custom_title: Option<String>,
    /// `normal`, `pinned` or `essential`.
    pub kind: String,
    pub space: Option<usize>,
    pub folder: Option<usize>,
    pub split: Option<usize>,
    pub order: Option<usize>,
    /// The address a pinned tab was pinned at (Zen's reset button).
    pub pinned_url: Option<String>,
    pub muted: bool,
    /// Whether the tab was explicitly unloaded/discarded when the session was saved.
    pub unloaded: bool,
    /// Hex-encoded `WebView::SessionHistorySnapshot` carrying the tab's full back/forward list.
    pub history_snapshot: Option<String>,
    /// The page's favicon (`<width>x<height>:` and its RGBA pixels, deflated, in base64), so a restored tab shows its
    /// site's icon before it loads, as Firefox's session store keeps a tab's `image`.
    pub favicon: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderRecord {
    pub space: usize,
    pub name: String,
    pub icon: String,
    pub collapsed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SplitRecord {
    pub space: usize,
    /// `horizontal`, `vertical` or `grid`.
    pub direction: String,
    pub ratios: Vec<f32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClosedTabRecord {
    pub url: String,
    pub title: String,
    pub closed_at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClosedWindowRecord {
    pub title: String,
    pub tab_count: usize,
    pub closed_at: u64,
    pub window: WindowRecord,
}

/// Summary of what [`restore`] created across all restored windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestoredSession {
    /// Active tab of the primary (first) restored window, if any.
    pub primary_active_tab: Option<TabId>,
    /// `(window_id, active_tab)` for every restored window in order (first entry is the primary window).
    pub windows: Vec<(WindowId, Option<TabId>)>,
}

fn kind_name(kind: TabKind) -> &'static str {
    match kind {
        TabKind::Normal => "normal",
        TabKind::Pinned => "pinned",
        TabKind::Essential => "essential",
        TabKind::Background => "background",
    }
}

fn kind_of(name: &str) -> TabKind {
    match name {
        "pinned" => TabKind::Pinned,
        "essential" => TabKind::Essential,
        "background" => TabKind::Background,
        _ => TabKind::Normal,
    }
}

fn window_kind_name(kind: WindowKind) -> &'static str {
    match kind {
        WindowKind::Normal => "normal",
        WindowKind::Blank => "blank",
        WindowKind::Private => "private",
        WindowKind::Popup => "popup",
    }
}

fn window_kind_of(name: &str) -> WindowKind {
    match name {
        "blank" => WindowKind::Blank,
        _ => WindowKind::Normal,
    }
}

fn direction_name(direction: SplitDirection) -> String {
    format!("{direction:?}").to_ascii_lowercase()
}

fn direction_of(name: &str) -> SplitDirection {
    match name {
        "vertical" => SplitDirection::Vertical,
        "grid" => SplitDirection::Grid,
        _ => SplitDirection::Horizontal,
    }
}

/// Whether a URL is a real page worth keeping in a session or closed window.
pub fn is_saveable_url(url: &str) -> bool {
    !(url.is_empty() || url == "about:blank" || url == "about:newtab" || url == "about:privatebrowsing")
}

/// Whether a tab is worth restoring: pinned tabs and essentials always, normal tabs and explicitly pinned background
/// tabs when they show a saveable page. Unpinned background tabs (both user and agent) are ephemeral across restarts.
fn keeps(model: &BrowserModel, tab: &Tab) -> bool {
    if model.private_tabs.contains(&tab.id) || model.is_glance_tab(tab.id) {
        return false;
    }
    match tab.kind {
        TabKind::Pinned | TabKind::Essential => true,
        TabKind::Normal => is_saveable_url(&tab.url),
        TabKind::Background => model.is_background_tab_pinned(tab.id) && is_saveable_url(&tab.url),
    }
}

fn build_tab_record(
    model: &BrowserModel,
    tab: &Tab,
    space_index: &dyn Fn(SpaceId) -> Option<usize>,
    folders: &[&Folder],
    splits: &[&SplitGroup],
) -> TabRecord {
    TabRecord {
        url: tab.url.clone(),
        title: tab.title.clone(),
        custom_title: tab.custom_title.clone(),
        kind: kind_name(tab.kind).to_string(),
        space: tab.space_id.and_then(space_index),
        folder: tab.folder_id.and_then(|id| folders.iter().position(|f| f.id == id)),
        split: tab.split_group_id.and_then(|id| splits.iter().position(|g| g.id == id)),
        order: match tab.kind {
            TabKind::Pinned => model.pinned_tabs.iter().find(|p| p.tab_id == tab.id).map(|p| p.order),
            TabKind::Essential => model.essentials.iter().find(|e| e.tab_id == tab.id).map(|e| e.order),
            TabKind::Normal | TabKind::Background => None,
        },
        pinned_url: model.pinned_urls.get(&tab.id).cloned(),
        muted: tab.is_muted,
        unloaded: model.unloaded_tabs.contains(&tab.id),
        history_snapshot: model.tab_session_history.get(&tab.id).map(SessionHistoryBlob::to_hex),
        favicon: tab.favicon_image.as_ref().and_then(encode_favicon),
    }
}

/// The largest side a favicon is kept at in the session: the sidebar draws it at 16 to 18 px, 36 at twice the scale.
const SESSION_FAVICON_MAX_SIDE: u32 = MAX_FAVICON_SIDE;

/// A favicon as [`TabRecord::favicon`] keeps it, shrunk to [`SESSION_FAVICON_MAX_SIDE`] if larger.
/// Favicons already within the size cap reuse their stored deflate bytes without recompressing.
fn encode_favicon(image: &FaviconImage) -> Option<String> {
    use base64::Engine as _;
    if image.width <= SESSION_FAVICON_MAX_SIDE && image.height <= SESSION_FAVICON_MAX_SIDE {
        return Some(format!(
            "{}x{}:{}",
            image.width,
            image.height,
            base64::engine::general_purpose::STANDARD.encode(image.deflated_bytes())
        ));
    }
    let rgba = image.decode_rgba()?;
    let shrunk = FaviconImage::new_capped(image.width, image.height, rgba, SESSION_FAVICON_MAX_SIDE)?;
    Some(format!(
        "{}x{}:{}",
        shrunk.width,
        shrunk.height,
        base64::engine::general_purpose::STANDARD.encode(shrunk.deflated_bytes())
    ))
}

fn decode_favicon(text: &str) -> Option<FaviconImage> {
    use base64::Engine as _;
    let (size, data) = text.split_once(':')?;
    let (width, height) = size.split_once('x')?;
    let (width, height): (u32, u32) = (width.parse().ok()?, height.parse().ok()?);
    if width == 0 || height == 0 || width > SESSION_FAVICON_MAX_SIDE || height > SESSION_FAVICON_MAX_SIDE {
        return None;
    }
    let packed = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    FaviconImage::from_deflated(width, height, packed)
}

/// Captures a single closing normal window into a [`ClosedWindowEntry`] if it has saveable non-pinned tabs.
///
/// Private and unsynced Blank windows return `None`, matching old Zendia's `SessionStore.sys.mjs` exclusion rules.
pub fn snapshot_closed_window(
    model: &BrowserModel,
    window_id: WindowId,
    now: u64,
    next_id: u64,
) -> Option<ClosedWindowEntry> {
    let window = model.window(window_id)?;
    if window.is_private || window.kind != WindowKind::Normal {
        return None;
    }
    let synced_spaces: Vec<&Space> = model
        .spaces
        .iter()
        .filter(|space| !model.space_owners.contains_key(&space.id))
        .collect();
    let space_index = |id: SpaceId| synced_spaces.iter().position(|s| s.id == id);

    // Collect this window's own normal tabs that have saveable URLs (shared pinned/essential tabs remain in other windows).
    let own_tabs: Vec<&Tab> = model
        .tabs
        .iter()
        .filter(|tab| {
            tab.kind == TabKind::Normal && model.is_tab_visible_in_window(tab, window_id) && keeps(model, tab)
        })
        .collect();
    if own_tabs.is_empty() {
        return None;
    }
    let own_ids: BTreeSet<TabId> = own_tabs.iter().map(|t| t.id).collect();
    let splits: Vec<&SplitGroup> = model
        .split_groups
        .iter()
        .filter(|g| g.tab_ids.iter().all(|id| own_ids.contains(id)))
        .collect();
    let tab_index = |id: TabId| own_tabs.iter().position(|t| t.id == id);

    let active_tab = window.active_tab.and_then(tab_index).or(Some(0));
    let title = active_tab
        .and_then(|i| own_tabs.get(i))
        .map(|tab| tab.display_title())
        .unwrap_or_else(|| window.title.clone());

    let record = WindowRecord {
        kind: window_kind_name(window.kind).to_string(),
        spaces: Vec::new(),
        active_space: window.active_space.and_then(space_index),
        tabs: own_tabs
            .iter()
            .map(|tab| build_tab_record(model, tab, &space_index, &[], &splits))
            .collect(),
        folders: Vec::new(),
        splits: splits
            .iter()
            .map(|group| SplitRecord {
                space: space_index(group.space_id).unwrap_or(0),
                direction: direction_name(group.direction),
                ratios: group.ratios.clone(),
            })
            .collect(),
        active_tab,
        active_shared_tab: None,
    };

    Some(ClosedWindowEntry {
        id: next_id,
        title,
        tab_count: own_tabs.len(),
        closed_at_unix: now,
        record,
    })
}

/// The session of `model`, ready to write. Saves every non-private window and excludes all private tabs.
pub fn snapshot(model: &BrowserModel, now: u64) -> SessionFile {
    let synced_spaces: Vec<&Space> = model
        .spaces
        .iter()
        .filter(|space| !model.space_owners.contains_key(&space.id))
        .collect();
    let synced_space_index = |id: SpaceId| synced_spaces.iter().position(|s| s.id == id);
    let synced_folders: Vec<&Folder> = model
        .folders
        .iter()
        .filter(|folder| !model.space_owners.contains_key(&folder.space_id))
        .collect();

    let mut non_private_windows: Vec<&Window> = model.windows.iter().filter(|w| !w.is_private).collect();
    // The first window in the file carries what all normal windows share.
    non_private_windows.sort_by_key(|window| !window.kind.is_synced());
    let mut window_records = Vec::new();
    let mut primary_synced_tabs: Vec<TabId> = Vec::new();
    let mut saved_primary_synced = false;

    for window in &non_private_windows {
        if window.kind.is_synced() {
            if !saved_primary_synced {
                saved_primary_synced = true;
                let tabs: Vec<&Tab> = model
                    .tabs
                    .iter()
                    .filter(|tab| model.is_tab_visible_in_window(tab, window.id) && keeps(model, tab))
                    .collect();
                primary_synced_tabs = tabs.iter().map(|t| t.id).collect();
                let tab_ids_set: BTreeSet<TabId> = tabs.iter().map(|t| t.id).collect();
                let splits: Vec<&SplitGroup> = model
                    .split_groups
                    .iter()
                    .filter(|g| g.tab_ids.iter().all(|id| tab_ids_set.contains(id)))
                    .collect();
                let tab_index = |id: TabId| tabs.iter().position(|t| t.id == id);
                let active_space = window.active_space.or(model.active_space);
                let active_tab = window.active_tab.or(model.active_tab);

                window_records.push(WindowRecord {
                    kind: window_kind_name(WindowKind::Normal).to_string(),
                    spaces: synced_spaces
                        .iter()
                        .map(|space| SpaceRecord {
                            name: space.name.clone(),
                            icon: space.icon.clone(),
                            stops: space.gradient.stops.iter().map(|(r, g, b)| [*r, *g, *b]).collect(),
                            angle: space.gradient.angle_deg,
                            opacity: space.gradient.opacity,
                            last_active_tab: model
                                .window_space_last_active
                                .get(&(window.id, space.id))
                                .copied()
                                .or(space.last_active_tab)
                                .and_then(tab_index),
                            container: space_container(model, space.id),
                            appearance: space_look(model, space.id),
                        })
                        .collect(),
                    active_space: active_space.and_then(synced_space_index),
                    tabs: tabs
                        .iter()
                        .map(|tab| build_tab_record(model, tab, &synced_space_index, &synced_folders, &splits))
                        .collect(),
                    folders: synced_folders
                        .iter()
                        .map(|folder| FolderRecord {
                            space: synced_space_index(folder.space_id).unwrap_or(0),
                            name: folder.name.clone(),
                            icon: folder.icon.clone(),
                            collapsed: folder.collapsed,
                        })
                        .collect(),
                    splits: splits
                        .iter()
                        .map(|group| SplitRecord {
                            space: synced_space_index(group.space_id).unwrap_or(0),
                            direction: direction_name(group.direction),
                            ratios: group.ratios.clone(),
                        })
                        .collect(),
                    active_tab: active_tab.and_then(tab_index),
                    active_shared_tab: None,
                });
            } else {
                // Secondary synced window: saves its own normal tabs, active space, active tab, and splits.
                let own_tabs: Vec<&Tab> = model
                    .tabs
                    .iter()
                    .filter(|tab| {
                        tab.kind == TabKind::Normal
                            && model.is_tab_visible_in_window(tab, window.id)
                            && keeps(model, tab)
                    })
                    .collect();
                let own_ids: BTreeSet<TabId> = own_tabs.iter().map(|t| t.id).collect();
                let splits: Vec<&SplitGroup> = model
                    .split_groups
                    .iter()
                    .filter(|g| g.tab_ids.iter().all(|id| own_ids.contains(id)))
                    .collect();
                let local_tab_index = |id: TabId| own_tabs.iter().position(|t| t.id == id);
                let active_tab = window.active_tab.and_then(local_tab_index);
                let active_shared_tab = if active_tab.is_none() {
                    window
                        .active_tab
                        .and_then(|id| primary_synced_tabs.iter().position(|shared| *shared == id))
                } else {
                    None
                };
                if own_tabs.is_empty() && active_shared_tab.is_none() {
                    continue;
                }

                window_records.push(WindowRecord {
                    kind: window_kind_name(WindowKind::Normal).to_string(),
                    spaces: Vec::new(),
                    active_space: window.active_space.and_then(synced_space_index),
                    tabs: own_tabs
                        .iter()
                        .map(|tab| build_tab_record(model, tab, &synced_space_index, &synced_folders, &splits))
                        .collect(),
                    folders: Vec::new(),
                    splits: splits
                        .iter()
                        .map(|group| SplitRecord {
                            space: synced_space_index(group.space_id).unwrap_or(0),
                            direction: direction_name(group.direction),
                            ratios: group.ratios.clone(),
                        })
                        .collect(),
                    active_tab,
                    active_shared_tab,
                });
            }
        } else if window.kind.is_blank() {
            let local_spaces: Vec<&Space> = model
                .spaces
                .iter()
                .filter(|space| model.space_owners.get(&space.id).copied() == Some(window.id))
                .collect();
            let local_space_index = |id: SpaceId| local_spaces.iter().position(|s| s.id == id);
            let own_tabs: Vec<&Tab> = model
                .tabs
                .iter()
                .filter(|tab| model.is_tab_visible_in_window(tab, window.id) && keeps(model, tab))
                .collect();
            let own_ids: BTreeSet<TabId> = own_tabs.iter().map(|t| t.id).collect();
            let splits: Vec<&SplitGroup> = model
                .split_groups
                .iter()
                .filter(|g| g.tab_ids.iter().all(|id| own_ids.contains(id)))
                .collect();
            let tab_index = |id: TabId| own_tabs.iter().position(|t| t.id == id);

            window_records.push(WindowRecord {
                kind: window_kind_name(WindowKind::Blank).to_string(),
                spaces: local_spaces
                    .iter()
                    .map(|space| SpaceRecord {
                        name: space.name.clone(),
                        icon: space.icon.clone(),
                        stops: space.gradient.stops.iter().map(|(r, g, b)| [*r, *g, *b]).collect(),
                        angle: space.gradient.angle_deg,
                        opacity: space.gradient.opacity,
                        last_active_tab: space.last_active_tab.and_then(tab_index),
                        container: space_container(model, space.id),
                        appearance: space_look(model, space.id),
                    })
                    .collect(),
                active_space: window.active_space.and_then(local_space_index),
                tabs: own_tabs
                    .iter()
                    .map(|tab| build_tab_record(model, tab, &local_space_index, &[], &splits))
                    .collect(),
                folders: Vec::new(),
                splits: splits
                    .iter()
                    .map(|group| SplitRecord {
                        space: local_space_index(group.space_id).unwrap_or(0),
                        direction: direction_name(group.direction),
                        ratios: group.ratios.clone(),
                    })
                    .collect(),
                active_tab: window.active_tab.and_then(tab_index),
                active_shared_tab: None,
            });
        }
    }

    // Fallback when a standalone model (e.g., tests) has no windows vector populated.
    if window_records.is_empty() && model.windows.is_empty() {
        let tabs: Vec<&Tab> = model.tabs.iter().filter(|tab| keeps(model, tab)).collect();
        let tab_index = |id: TabId| tabs.iter().position(|t| t.id == id);
        let splits: Vec<&SplitGroup> = model.split_groups.iter().collect();
        window_records.push(WindowRecord {
            kind: window_kind_name(WindowKind::Normal).to_string(),
            spaces: synced_spaces
                .iter()
                .map(|space| SpaceRecord {
                    name: space.name.clone(),
                    icon: space.icon.clone(),
                    stops: space.gradient.stops.iter().map(|(r, g, b)| [*r, *g, *b]).collect(),
                    angle: space.gradient.angle_deg,
                    opacity: space.gradient.opacity,
                    last_active_tab: space.last_active_tab.and_then(tab_index),
                    container: space_container(model, space.id),
                    appearance: space_look(model, space.id),
                })
                .collect(),
            active_space: model.active_space.and_then(synced_space_index),
            tabs: tabs
                .iter()
                .map(|tab| build_tab_record(model, tab, &synced_space_index, &synced_folders, &splits))
                .collect(),
            folders: synced_folders
                .iter()
                .map(|folder| FolderRecord {
                    space: synced_space_index(folder.space_id).unwrap_or(0),
                    name: folder.name.clone(),
                    icon: folder.icon.clone(),
                    collapsed: folder.collapsed,
                })
                .collect(),
            splits: splits
                .iter()
                .map(|group| SplitRecord {
                    space: synced_space_index(group.space_id).unwrap_or(0),
                    direction: direction_name(group.direction),
                    ratios: group.ratios.clone(),
                })
                .collect(),
            active_tab: model.active_tab.and_then(tab_index),
            active_shared_tab: None,
        });
    }

    let max_windows_undo = model.settings.max_windows_undo;
    SessionFile {
        version: SESSION_VERSION,
        saved_at: now,
        windows: window_records,
        closed_tabs: model
            .closed_tabs
            .iter()
            .take(CLOSED_TABS_KEPT)
            .map(|entry| ClosedTabRecord {
                url: entry.url.clone(),
                title: entry.title.clone(),
                closed_at: entry.visited_at_unix,
            })
            .collect(),
        closed_windows: model
            .closed_windows
            .iter()
            .take(max_windows_undo)
            .map(|entry| ClosedWindowRecord {
                title: entry.title.clone(),
                tab_count: entry.tab_count,
                closed_at: entry.closed_at_unix,
                window: entry.record.clone(),
            })
            .collect(),
    }
}

/// Puts a saved multi-window session into `model` in place of its spaces, windows, and tabs.
///
/// New ids start at `next_tab`, `next_folder`, and `next_split`; returns the [`RestoredSession`] describing each
/// restored window and its active tab to load immediately, plus the updated id counters.
pub fn restore(
    model: &mut BrowserModel,
    file: &SessionFile,
    mut next_tab: u64,
    mut next_folder: u64,
    mut next_split: u64,
) -> (RestoredSession, u64, u64, u64) {
    let Some(first_window) = file.windows.first().filter(|w| !w.spaces.is_empty()) else {
        return (
            RestoredSession {
                primary_active_tab: model.active_tab,
                windows: model.windows.iter().map(|w| (w.id, w.active_tab)).collect(),
            },
            next_tab,
            next_folder,
            next_split,
        );
    };

    let mut next_space_id = model.spaces.iter().map(|s| s.id.0).max().unwrap_or(0) + 1;
    let synced_space_ids: Vec<SpaceId> = (0..first_window.spaces.len())
        .map(|_| {
            let id = SpaceId(next_space_id);
            next_space_id += 1;
            id
        })
        .collect();
    let synced_space_at = |index: Option<usize>| index.and_then(|i| synced_space_ids.get(i).copied());

    let primary_window_id = model.windows.first().map(|w| w.id).unwrap_or(WindowId(1));

    let first_tab_ids: Vec<TabId> = first_window
        .tabs
        .iter()
        .map(|_| {
            let id = TabId(next_tab);
            next_tab += 1;
            id
        })
        .collect();
    let folder_ids: Vec<FolderId> = first_window
        .folders
        .iter()
        .map(|_| {
            let id = FolderId(next_folder);
            next_folder += 1;
            id
        })
        .collect();
    let first_split_ids: Vec<SplitGroupId> = first_window
        .splits
        .iter()
        .map(|_| {
            let id = SplitGroupId(next_split);
            next_split += 1;
            id
        })
        .collect();

    model.spaces = first_window
        .spaces
        .iter()
        .zip(&synced_space_ids)
        .map(|(record, id)| Space {
            id: *id,
            name: record.name.clone(),
            icon: record.icon.clone(),
            gradient: SpaceGradient {
                stops: record.stops.iter().map(|[r, g, b]| (*r, *g, *b)).collect(),
                angle_deg: record.angle,
                opacity: record.opacity,
            },
            last_active_tab: record.last_active_tab.and_then(|i| first_tab_ids.get(i).copied()),
        })
        .collect();
    for (record, id) in first_window.spaces.iter().zip(&synced_space_ids) {
        restore_space_appearance(model, *id, record);
    }
    model.space_owners.clear();
    model.tab_windows.clear();
    model.window_space_last_active.clear();
    model.tab_session_history.clear();
    model.background_tabs.clear();
    model.pinned_background_tabs.clear();
    model.private_tabs.clear();

    model.tabs = first_window
        .tabs
        .iter()
        .zip(&first_tab_ids)
        .map(|(record, id)| {
            let kind = kind_of(&record.kind);
            if kind == TabKind::Normal {
                model.tab_windows.insert(*id, primary_window_id);
            } else if kind == TabKind::Background {
                model
                    .background_tabs
                    .insert(*id, crate::background_tabs::BackgroundTabOwner::User);
                model.pinned_background_tabs.insert(*id);
            }
            if let Some(snapshot) = &record.history_snapshot
                && !snapshot.is_empty()
            {
                model
                    .tab_session_history
                    .insert(*id, SessionHistoryBlob::from_hex(snapshot));
            }
            Tab {
                id: *id,
                view_id: None,
                space_id: if kind == TabKind::Background {
                    None
                } else {
                    synced_space_at(record.space).or_else(|| synced_space_ids.first().copied())
                },
                folder_id: if kind == TabKind::Background {
                    None
                } else {
                    record.folder.and_then(|i| folder_ids.get(i).copied())
                },
                split_group_id: if kind == TabKind::Background {
                    None
                } else {
                    record.split.and_then(|i| first_split_ids.get(i).copied())
                },
                kind,
                title: record.title.clone(),
                custom_title: record.custom_title.clone(),
                url: record.url.clone(),
                favicon: crate::onboarding::mark_of_site(&record.url),
                favicon_image: record.favicon.as_deref().and_then(decode_favicon),
                is_loading: false,
                can_navigate_back: false,
                can_navigate_forward: false,
                can_undo: false,
                can_redo: false,
                is_node_picker_active: false,
                is_audible: false,
                is_muted: record.muted,
                closing: false,
            }
        })
        .collect();

    model.pinned_tabs = first_window
        .tabs
        .iter()
        .zip(&first_tab_ids)
        .filter(|(record, _)| record.kind == "pinned")
        .enumerate()
        .map(|(i, (record, id))| PinnedTab {
            tab_id: *id,
            space_id: synced_space_at(record.space)
                .or_else(|| synced_space_ids.first().copied())
                .unwrap_or(SpaceId(0)),
            order: record.order.unwrap_or(i),
        })
        .collect();
    model.essentials = first_window
        .tabs
        .iter()
        .zip(&first_tab_ids)
        .filter(|(record, _)| record.kind == "essential")
        .enumerate()
        .map(|(i, (record, id))| Essential {
            tab_id: *id,
            order: record.order.unwrap_or(i),
        })
        .collect();
    model.pinned_urls = first_window
        .tabs
        .iter()
        .zip(&first_tab_ids)
        .filter_map(|(record, id)| record.pinned_url.clone().map(|url| (*id, url)))
        .collect();
    model.folders = first_window
        .folders
        .iter()
        .zip(&folder_ids)
        .enumerate()
        .map(|(index, (record, id))| Folder {
            id: *id,
            space_id: synced_space_ids
                .get(record.space)
                .copied()
                .unwrap_or(synced_space_ids[0]),
            name: record.name.clone(),
            icon: record.icon.clone(),
            collapsed: record.collapsed,
            tab_ids: first_window
                .tabs
                .iter()
                .zip(&first_tab_ids)
                .filter(|(tab, _)| tab.folder == Some(index))
                .map(|(_, id)| *id)
                .collect(),
        })
        .collect();
    model.split_groups = first_window
        .splits
        .iter()
        .zip(&first_split_ids)
        .enumerate()
        .filter_map(|(index, (record, id))| {
            let members: Vec<TabId> = first_window
                .tabs
                .iter()
                .zip(&first_tab_ids)
                .filter(|(tab, _)| tab.split == Some(index))
                .map(|(_, id)| *id)
                .collect();
            (members.len() >= 2).then(|| SplitGroup {
                id: *id,
                space_id: synced_space_ids
                    .get(record.space)
                    .copied()
                    .unwrap_or(synced_space_ids[0]),
                direction: direction_of(&record.direction),
                ratios: if record.ratios.len() == members.len() {
                    record.ratios.clone()
                } else {
                    vec![1.0 / members.len() as f32; members.len()]
                },
                tab_ids: members,
                tree: None,
                zoomed_tab: None,
            })
        })
        .collect();

    let primary_active_space = synced_space_at(first_window.active_space).or_else(|| synced_space_ids.first().copied());
    let primary_active_tab = first_window
        .active_tab
        .and_then(|i| first_tab_ids.get(i).copied())
        .filter(|id| model.tab(*id).is_some_and(|t| t.kind != TabKind::Background));
    let mut restored_windows = vec![Window::new_normal(
        primary_window_id,
        primary_active_space,
        primary_active_tab,
    )];
    let mut active_tabs_to_load: BTreeSet<TabId> = BTreeSet::new();
    if let Some(active) = primary_active_tab {
        active_tabs_to_load.insert(active);
    }
    let mut restored_window_summaries = vec![(primary_window_id, primary_active_tab)];

    // Restore additional saved windows (secondary synced normal windows & blank unsynced windows).
    let mut next_window_id = primary_window_id.0 + 1;
    for win_record in file.windows.iter().skip(1) {
        let kind = window_kind_of(&win_record.kind);
        if !kind.is_blank() && win_record.tabs.is_empty() && win_record.active_shared_tab.is_none() {
            continue;
        }
        let win_id = WindowId(next_window_id);
        next_window_id += 1;

        let local_space_ids: Vec<SpaceId> = if kind.is_blank() {
            if win_record.spaces.is_empty() {
                let id = SpaceId(next_space_id);
                next_space_id += 1;
                model.spaces.push(Space {
                    id,
                    name: "Default".to_string(),
                    icon: "window".to_string(),
                    gradient: SpaceGradient {
                        stops: vec![(34, 36, 54)],
                        angle_deg: 135.0,
                        opacity: 0.0,
                    },
                    last_active_tab: None,
                });
                model.space_owners.insert(id, win_id);
                vec![id]
            } else {
                win_record
                    .spaces
                    .iter()
                    .map(|record| {
                        let id = SpaceId(next_space_id);
                        next_space_id += 1;
                        model.spaces.push(Space {
                            id,
                            name: record.name.clone(),
                            icon: record.icon.clone(),
                            gradient: SpaceGradient {
                                stops: record.stops.iter().map(|[r, g, b]| (*r, *g, *b)).collect(),
                                angle_deg: record.angle,
                                opacity: record.opacity,
                            },
                            last_active_tab: None,
                        });
                        restore_space_appearance(model, id, record);
                        model.space_owners.insert(id, win_id);
                        id
                    })
                    .collect()
            }
        } else {
            synced_space_ids.clone()
        };
        let win_space_at = |index: Option<usize>| index.and_then(|i| local_space_ids.get(i).copied());

        let win_tab_ids: Vec<TabId> = win_record
            .tabs
            .iter()
            .map(|_| {
                let id = TabId(next_tab);
                next_tab += 1;
                id
            })
            .collect();
        let win_split_ids: Vec<SplitGroupId> = win_record
            .splits
            .iter()
            .map(|_| {
                let id = SplitGroupId(next_split);
                next_split += 1;
                id
            })
            .collect();

        for (record, id) in win_record.tabs.iter().zip(&win_tab_ids) {
            let tab_kind = if kind_of(&record.kind) == TabKind::Background {
                TabKind::Background
            } else {
                TabKind::Normal
            };
            if tab_kind == TabKind::Background {
                model
                    .background_tabs
                    .insert(*id, crate::background_tabs::BackgroundTabOwner::User);
                model.pinned_background_tabs.insert(*id);
                if kind.is_blank() {
                    model.tab_windows.insert(*id, win_id);
                }
            } else {
                model.tab_windows.insert(*id, win_id);
            }
            if let Some(snapshot) = &record.history_snapshot
                && !snapshot.is_empty()
            {
                model
                    .tab_session_history
                    .insert(*id, SessionHistoryBlob::from_hex(snapshot));
            }
            // All normal windows share the folders, so a tab of this one can be in one of them.
            let folder_id = record
                .folder
                .filter(|_| tab_kind == TabKind::Normal && !kind.is_blank())
                .and_then(|i| folder_ids.get(i).copied());
            if let Some(folder) = model.folders.iter_mut().find(|folder| Some(folder.id) == folder_id) {
                folder.tab_ids.push(*id);
            }
            model.tabs.push(Tab {
                id: *id,
                view_id: None,
                space_id: if tab_kind == TabKind::Background {
                    None
                } else {
                    win_space_at(record.space).or_else(|| local_space_ids.first().copied())
                },
                folder_id,
                split_group_id: if tab_kind == TabKind::Background {
                    None
                } else {
                    record.split.and_then(|i| win_split_ids.get(i).copied())
                },
                kind: tab_kind,
                title: record.title.clone(),
                custom_title: record.custom_title.clone(),
                url: record.url.clone(),
                favicon: if tab_kind == TabKind::Background {
                    crate::onboarding::mark_of_site(&record.url)
                } else {
                    None
                },
                favicon_image: record.favicon.as_deref().and_then(decode_favicon),
                is_loading: false,
                can_navigate_back: false,
                can_navigate_forward: false,
                can_undo: false,
                can_redo: false,
                is_node_picker_active: false,
                is_audible: false,
                is_muted: record.muted,
                closing: false,
            });
        }

        for (index, (record, id)) in win_record.splits.iter().zip(&win_split_ids).enumerate() {
            let members: Vec<TabId> = win_record
                .tabs
                .iter()
                .zip(&win_tab_ids)
                .filter(|(tab, _)| tab.split == Some(index))
                .map(|(_, id)| *id)
                .collect();
            if members.len() >= 2 {
                model.split_groups.push(SplitGroup {
                    id: *id,
                    space_id: local_space_ids.get(record.space).copied().unwrap_or(local_space_ids[0]),
                    direction: direction_of(&record.direction),
                    ratios: if record.ratios.len() == members.len() {
                        record.ratios.clone()
                    } else {
                        vec![1.0 / members.len() as f32; members.len()]
                    },
                    tab_ids: members,
                    tree: None,
                    zoomed_tab: None,
                });
            }
        }

        let win_active_space = win_space_at(win_record.active_space).or_else(|| local_space_ids.first().copied());
        let win_active_tab = win_record
            .active_tab
            .and_then(|i| win_tab_ids.get(i).copied())
            .filter(|id| model.tab(*id).is_some_and(|t| t.kind != TabKind::Background))
            .or_else(|| win_record.active_shared_tab.and_then(|i| first_tab_ids.get(i).copied()))
            .or_else(|| {
                win_tab_ids
                    .iter()
                    .copied()
                    .find(|id| model.tab(*id).is_some_and(|t| t.kind != TabKind::Background))
            });

        if let Some(active) = win_active_tab {
            active_tabs_to_load.insert(active);
        }
        let win = if kind.is_blank() {
            Window::new_blank(win_id, win_active_space, win_active_tab)
        } else {
            Window::new_normal(win_id, win_active_space, win_active_tab)
        };
        restored_windows.push(win);
        restored_window_summaries.push((win_id, win_active_tab));
    }

    // NB: A split that lost a member is gone; its tabs stand alone.
    let live_splits: Vec<SplitGroupId> = model.split_groups.iter().map(|g| g.id).collect();
    for tab in &mut model.tabs {
        if tab.split_group_id.is_some_and(|id| !live_splits.contains(&id)) {
            tab.split_group_id = None;
        }
    }

    model.windows = restored_windows;
    model.focused_window = Some(primary_window_id);
    model.active_space = primary_active_space;
    model.active_tab = primary_active_tab;
    model.unloaded_tabs = model
        .tabs
        .iter()
        .map(|tab| tab.id)
        .filter(|id| !active_tabs_to_load.contains(id))
        .collect();
    model.unloaded_tabs.extend(model.pinned_background_tabs.iter().copied());
    model.closed_tabs = file
        .closed_tabs
        .iter()
        .enumerate()
        .map(|(i, record)| HistoryEntry {
            id: HistoryEntryId(100_000 + i as u64),
            url: record.url.clone(),
            title: record.title.clone(),
            visited_at_unix: record.closed_at,
            visit_count: 1,
        })
        .collect();
    model.closed_windows = file
        .closed_windows
        .iter()
        .enumerate()
        .map(|(i, record)| ClosedWindowEntry {
            id: (i as u64) + 1,
            title: record.title.clone(),
            tab_count: record.tab_count,
            closed_at_unix: record.closed_at,
            record: record.window.clone(),
        })
        .collect();

    (
        RestoredSession {
            primary_active_tab,
            windows: restored_window_summaries,
        },
        next_tab,
        next_folder,
        next_split,
    )
}

/// Whether a saved tab is one of the open tabs, which only "Continue where you left off" brings back. Essentials, pinned
/// tabs, tabs in folders and pinned background tabs are there at every start.
fn is_open_tab(record: &TabRecord) -> bool {
    kind_of(&record.kind) == TabKind::Normal && record.folder.is_none()
}

/// Whether a tab saved with a window after the first is shared by all windows, so it is there at every start as well.
fn is_shared_tab(window_kind: WindowKind, record: &TabRecord) -> bool {
    match kind_of(&record.kind) {
        TabKind::Background => is_saveable_url(&record.url),
        TabKind::Normal => record.folder.is_some() && !window_kind.is_blank(),
        TabKind::Pinned | TabKind::Essential => false,
    }
}

/// Keeps the tabs of `window` that `keep` picks, and the positions that name them.
fn retain_tabs(window: &mut WindowRecord, keep: impl Fn(&TabRecord) -> bool) {
    let mut kept = 0;
    let moved: Vec<Option<usize>> = window
        .tabs
        .iter()
        .map(|tab| {
            keep(tab).then(|| {
                kept += 1;
                kept - 1
            })
        })
        .collect();
    window.tabs.retain(keep);
    let new_index = |index: usize| moved.get(index).copied().flatten();
    window.active_tab = window.active_tab.and_then(new_index);
    for space in &mut window.spaces {
        space.last_active_tab = space.last_active_tab.and_then(new_index);
    }
}

/// The part of `file` that is there at every start, whether or not it continues where the user left off: the spaces,
/// essentials, pinned tabs, folders with their tabs and pinned background tabs, all in one window.
pub fn lasting_part(file: &SessionFile) -> SessionFile {
    let mut lasting = file.clone();
    let mut later = lasting.windows.split_off(lasting.windows.len().min(1));
    if let Some(first) = lasting.windows.first_mut() {
        retain_tabs(first, |tab| {
            !is_open_tab(tab) && (kind_of(&tab.kind) != TabKind::Background || is_saveable_url(&tab.url))
        });
        for window in &mut later {
            let kind = window_kind_of(&window.kind);
            let split_offset = first.splits.len();
            first.splits.append(&mut window.splits);
            let shared = window.tabs.drain(..).filter(|tab| is_shared_tab(kind, tab));
            first.tabs.extend(shared.map(|tab| TabRecord {
                split: tab.split.map(|index| index + split_offset),
                ..tab
            }));
        }
    }
    lasting
}

/// What [`lasting_part`] leaves out of `file`: the open tabs, and the windows that had any.
fn open_part(file: &SessionFile) -> SessionFile {
    let mut open = file.clone();
    let mut windows = open.windows.iter_mut();
    if let Some(first) = windows.next() {
        retain_tabs(first, is_open_tab);
        first.folders.clear();
        for window in windows {
            let kind = window_kind_of(&window.kind);
            retain_tabs(window, |tab| {
                kind_of(&tab.kind) != TabKind::Background && !is_shared_tab(kind, tab)
            });
            // It names a tab of the first window that was there at the start already.
            window.active_shared_tab = None;
        }
    }
    // The first window stays, for its spaces.
    let mut is_first = true;
    open.windows
        .retain(|window| std::mem::take(&mut is_first) || !window.tabs.is_empty());
    open
}

/// What [`reopen_tabs`] added to the model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReopenedTabs {
    pub tab_ids: Vec<TabId>,
    /// The windows that were opened for them.
    pub windows: Vec<Window>,
    /// The tabs to switch to, the one that ends up in front last.
    pub active_tabs: Vec<TabId>,
}

/// Adds the open tabs of `file` to `model`, which was started with its [`lasting_part`] and may have changed since:
/// nothing that is there now goes away. `spaces` are the spaces that start made of those in `file`, in their order, with
/// `None` for one that was deleted since.
///
/// Returns `None` if `file` has no open tabs, or else what was added and the updated tab and split id counters.
pub fn reopen_tabs(
    model: &mut BrowserModel,
    file: &SessionFile,
    spaces: &[Option<SpaceId>],
    next_tab: u64,
    next_split: u64,
) -> Option<(ReopenedTabs, u64, u64)> {
    let open = open_part(file);
    let first = open.windows.first().filter(|window| !window.spaces.is_empty())?;
    if open.windows.iter().all(|window| window.tabs.is_empty()) {
        return None;
    }
    let is_shared = |id: &SpaceId| model.space(*id).is_some() && !model.space_owners.contains_key(id);
    let fallback_space = model
        .active_space
        .filter(is_shared)
        .or_else(|| model.spaces.iter().map(|space| space.id).find(is_shared))?;

    // Restored on the side, with ids `model` doesn't have, and then moved over.
    let mut restored = model.clone();
    let (summary, next_tab, _, next_split) = restore(&mut restored, &open, next_tab, 0, next_split);

    // The spaces are there already. The tabs of one that was deleted since go to the space in front.
    let space_ids: BTreeMap<SpaceId, SpaceId> = restored
        .spaces
        .iter()
        .take(first.spaces.len())
        .enumerate()
        .map(|(index, space)| {
            let existing = spaces.get(index).copied().flatten().filter(is_shared);
            (space.id, existing.unwrap_or(fallback_space))
        })
        .collect();
    let space_id_of = |id: SpaceId| space_ids.get(&id).copied().unwrap_or(id);

    // The tabs of the first window go to the normal window in front, and the other windows open again.
    let home = model
        .focused_window()
        .filter(|id| model.window(*id).is_some_and(|window| window.kind.is_synced()))
        .or_else(|| {
            model
                .windows
                .iter()
                .find(|window| window.kind.is_synced())
                .map(|window| window.id)
        });
    let mut next_window = model.windows.iter().map(|window| window.id.0).max().unwrap_or(0) + 1;
    let mut window_ids: BTreeMap<WindowId, WindowId> = BTreeMap::new();
    let mut opened = Vec::new();
    for (index, window) in restored.windows.iter().enumerate() {
        if index == 0 {
            if first.tabs.is_empty() {
                continue;
            }
            if let Some(home) = home {
                window_ids.insert(window.id, home);
                continue;
            }
        }
        let id = WindowId(next_window);
        next_window += 1;
        window_ids.insert(window.id, id);
        opened.push(Window {
            id,
            active_space: window.active_space.map(space_id_of),
            ..window.clone()
        });
    }

    for space in &restored.spaces {
        let Some(owner) = restored.space_owners.get(&space.id).and_then(|id| window_ids.get(id)) else {
            continue;
        };
        model.spaces.push(space.clone());
        model.space_owners.insert(space.id, *owner);
        if let Some(appearance) = restored.space_appearances.get(&space.id) {
            model.space_appearances.insert(space.id, appearance.clone());
        }
    }
    let tab_ids: Vec<TabId> = restored.tabs.iter().map(|tab| tab.id).collect();
    for (tab_id, window_id) in &restored.tab_windows {
        if let Some(window_id) = window_ids.get(window_id) {
            model.tab_windows.insert(*tab_id, *window_id);
        }
    }
    model.tab_session_history.append(&mut restored.tab_session_history);
    model.unloaded_tabs.append(&mut restored.unloaded_tabs);
    model.tabs.extend(restored.tabs.into_iter().map(|tab| Tab {
        space_id: tab.space_id.map(space_id_of),
        ..tab
    }));
    model
        .split_groups
        .extend(restored.split_groups.into_iter().map(|group| SplitGroup {
            space_id: space_id_of(group.space_id),
            ..group
        }));
    model.windows.extend(opened.iter().cloned());

    let active_tabs = summary.windows.iter().rev().filter_map(|(_, active)| *active).collect();
    Some((
        ReopenedTabs {
            tab_ids,
            windows: opened,
            active_tabs,
        },
        next_tab,
        next_split,
    ))
}

/// Restores a single [`ClosedWindowEntry`] as a new synced normal window inside `model`.
pub fn restore_closed_window(
    model: &mut BrowserModel,
    entry: &ClosedWindowEntry,
    window_id: WindowId,
    mut next_tab: u64,
    mut next_split: u64,
) -> (Window, Option<TabId>, u64, u64) {
    let synced_space_ids: Vec<SpaceId> = model
        .spaces
        .iter()
        .filter(|space| !model.space_owners.contains_key(&space.id))
        .map(|s| s.id)
        .collect();
    let space_at = |index: Option<usize>| index.and_then(|i| synced_space_ids.get(i).copied());

    let record = &entry.record;
    let tab_ids: Vec<TabId> = record
        .tabs
        .iter()
        .map(|_| {
            let id = TabId(next_tab);
            next_tab += 1;
            id
        })
        .collect();
    let split_ids: Vec<SplitGroupId> = record
        .splits
        .iter()
        .map(|_| {
            let id = SplitGroupId(next_split);
            next_split += 1;
            id
        })
        .collect();

    for (tab_rec, id) in record.tabs.iter().zip(&tab_ids) {
        model.tab_windows.insert(*id, window_id);
        if let Some(snapshot) = &tab_rec.history_snapshot
            && !snapshot.is_empty()
        {
            model
                .tab_session_history
                .insert(*id, SessionHistoryBlob::from_hex(snapshot));
        }
        model.tabs.push(Tab {
            id: *id,
            view_id: None,
            space_id: space_at(tab_rec.space).or_else(|| synced_space_ids.first().copied()),
            folder_id: None,
            split_group_id: tab_rec.split.and_then(|i| split_ids.get(i).copied()),
            kind: TabKind::Normal,
            title: tab_rec.title.clone(),
            custom_title: tab_rec.custom_title.clone(),
            url: tab_rec.url.clone(),
            favicon: None,
            favicon_image: tab_rec.favicon.as_deref().and_then(decode_favicon),
            is_loading: false,
            can_navigate_back: false,
            can_navigate_forward: false,
            can_undo: false,
            can_redo: false,
            is_node_picker_active: false,
            is_audible: false,
            is_muted: tab_rec.muted,
            closing: false,
        });
    }

    for (index, (split_rec, id)) in record.splits.iter().zip(&split_ids).enumerate() {
        let members: Vec<TabId> = record
            .tabs
            .iter()
            .zip(&tab_ids)
            .filter(|(tab, _)| tab.split == Some(index))
            .map(|(_, id)| *id)
            .collect();
        if members.len() >= 2 {
            model.split_groups.push(SplitGroup {
                id: *id,
                space_id: synced_space_ids
                    .get(split_rec.space)
                    .copied()
                    .or_else(|| synced_space_ids.first().copied())
                    .unwrap_or(SpaceId(1)),
                direction: direction_of(&split_rec.direction),
                ratios: if split_rec.ratios.len() == members.len() {
                    split_rec.ratios.clone()
                } else {
                    vec![1.0 / members.len() as f32; members.len()]
                },
                tab_ids: members,
                tree: None,
                zoomed_tab: None,
            });
        }
    }

    let active_space = space_at(record.active_space).or_else(|| synced_space_ids.first().copied());
    let active_tab = record
        .active_tab
        .and_then(|i| tab_ids.get(i).copied())
        .or_else(|| tab_ids.first().copied());

    for id in &tab_ids {
        if Some(*id) != active_tab {
            model.unloaded_tabs.insert(*id);
        }
    }

    let window = Window::new_normal(window_id, active_space, active_tab);
    model.windows.push(window.clone());
    (window, active_tab, next_tab, next_split)
}

pub fn session_profile_path() -> Option<PathBuf> {
    crate::autofill::profile_file(SESSION_FILE)
}

pub fn load(path: &std::path::Path) -> Option<SessionFile> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut file = serde_json::from_str::<SessionFile>(&text)
        .ok()
        .filter(|file| file.version == 2 || file.version == SESSION_VERSION)?;
    // NB: Files from before `snapshot` did so may not have a normal window first.
    file.windows
        .sort_by_key(|window| window_kind_of(&window.kind).is_blank());
    Some(file)
}

pub fn save(path: &std::path::Path, file: &SessionFile) -> Result<(), String> {
    let text = serde_json::to_string(file).map_err(|error| error.to_string())?;
    crate::passwords::write_private(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favicons_round_trip_and_large_ones_shrink() {
        let small = FaviconImage::new(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 128]).unwrap();
        let text = encode_favicon(&small).unwrap();
        assert!(text.starts_with("2x1:"));
        assert_eq!(decode_favicon(&text), Some(small.clone()));

        let big = FaviconImage::new(256, 128, [10u8, 20, 30, 255].repeat(256 * 128)).unwrap();
        let back = decode_favicon(&encode_favicon(&big).unwrap()).unwrap();
        assert_eq!((back.width, back.height), (64, 32));
        let back_rgba = back.decode_rgba().unwrap();
        assert_eq!(&back_rgba[..4], &[10, 20, 30, 255]);

        // Identical favicons share one interned payload allocation across tabs.
        let dup_a = decode_favicon(&encode_favicon(&small).unwrap()).unwrap();
        let dup_b = decode_favicon(&encode_favicon(&small).unwrap()).unwrap();
        assert!(std::sync::Arc::ptr_eq(dup_a.compressed_arc(), dup_b.compressed_arc()));

        assert_eq!(decode_favicon("65x1:AA=="), None);
        assert_eq!(decode_favicon("garbage"), None);
    }

    #[test]
    fn session_history_blob_compresses_and_round_trips() {
        let large_hex = "0123456789abcdef".repeat(1024);
        let blob = SessionHistoryBlob::from_hex(&large_hex);
        assert!(
            blob.compressed_len() < large_hex.len() / 8,
            "expected strong compression, got {}B for {}B hex",
            blob.compressed_len(),
            large_hex.len()
        );
        assert_eq!(blob.to_hex(), large_hex);

        let mixed = "DeadBEEF-non-hex-payload-".repeat(64);
        let mixed_blob = SessionHistoryBlob::from_hex(&mixed);
        assert_eq!(mixed_blob.to_hex(), mixed);
    }

    #[test]
    fn a_session_round_trips_spaces_pins_folders_and_splits() {
        let model = crate::stub::sample_model(true);
        let file = snapshot(&model, 42);
        let text = serde_json::to_string(&file).unwrap();
        let back: SessionFile = serde_json::from_str(&text).unwrap();
        assert_eq!(back, file);
        let mut restored = crate::stub::sample_model(false);
        let (summary, ..) = restore(&mut restored, &back, 1000, 500, 300);
        let active = summary.primary_active_tab;
        assert_eq!(restored.spaces.len(), model.spaces.len());
        assert_eq!(
            restored
                .spaces
                .iter()
                .map(|s| (&s.name, &s.gradient))
                .collect::<Vec<_>>(),
            model.spaces.iter().map(|s| (&s.name, &s.gradient)).collect::<Vec<_>>()
        );
        assert_eq!(
            restored.pinned_tabs.len(),
            model
                .pinned_tabs
                .iter()
                .filter(|p| model.tab(p.tab_id).is_some())
                .count()
        );
        assert_eq!(restored.essentials.len(), model.essentials.len());
        assert_eq!(restored.folders.len(), model.folders.len());
        for folder in &restored.folders {
            for tab in &folder.tab_ids {
                assert_eq!(restored.tab(*tab).unwrap().folder_id, Some(folder.id));
            }
        }
        assert!(restored.tabs.iter().all(|t| t.view_id.is_none()));
        if let Some(active) = active {
            assert!(!restored.unloaded_tabs.contains(&active), "the tab in front loads");
        }
        assert_eq!(
            restored.unloaded_tabs.len(),
            restored.tabs.len() - usize::from(active.is_some())
        );
    }

    #[test]
    fn a_space_looks_the_same_after_a_restart() {
        let mut model = crate::stub::sample_model(true);
        let mut look = SpaceAppearance::from_preset(0, 1).unwrap();
        look.scheme = crate::space_appearance::SpaceColorScheme::Dark;
        look.profile = "Work".to_string();
        model.space_appearances.clear();
        model.space_appearances.insert(model.spaces[0].id, look.clone());

        let text = serde_json::to_string(&snapshot(&model, 42)).unwrap();
        let back: SessionFile = serde_json::from_str(&text).unwrap();
        let mut restored = crate::stub::sample_model(false);
        restored.space_appearances.clear();
        restore(&mut restored, &back, 1000, 500, 300);
        assert_eq!(restored.space_appearance(restored.spaces[0].id), look);
        assert_eq!(restored.space_appearances.len(), 1);
    }

    #[test]
    fn multi_window_session_saves_all_normal_windows_and_skips_private() {
        let mut model = crate::stub::sample_model(true);
        let win1 = model.windows[0].id;
        let space2 = model.spaces[1].id;
        let win2 = WindowId(2);
        let win2_tab = TabId(901);
        model.tabs.push(Tab {
            id: win2_tab,
            view_id: None,
            space_id: Some(space2),
            folder_id: None,
            split_group_id: None,
            kind: TabKind::Normal,
            title: "Second Window Page".into(),
            custom_title: None,
            url: "https://example.org/second".into(),
            favicon: None,
            favicon_image: None,
            is_loading: false,
            can_navigate_back: true,
            can_navigate_forward: false,
            can_undo: false,
            can_redo: false,
            is_node_picker_active: false,
            is_audible: false,
            is_muted: false,
            closing: false,
        });
        model.tab_windows.insert(win2_tab, win2);
        model
            .tab_session_history
            .insert(win2_tab, SessionHistoryBlob::from_hex("deadbeef"));
        model
            .windows
            .push(Window::new_normal(win2, Some(space2), Some(win2_tab)));

        // Private window must never be persisted.
        let win_priv = WindowId(3);
        let priv_space = SpaceId(99);
        model.spaces.push(Space {
            id: priv_space,
            name: "Incognito".into(),
            icon: "private-window".into(),
            gradient: SpaceGradient {
                stops: vec![(20, 24, 38)],
                angle_deg: 135.0,
                opacity: 0.0,
            },
            last_active_tab: None,
        });
        model.space_owners.insert(priv_space, win_priv);
        let priv_tab = TabId(902);
        model.tabs.push(Tab {
            id: priv_tab,
            view_id: None,
            space_id: Some(priv_space),
            folder_id: None,
            split_group_id: None,
            kind: TabKind::Normal,
            title: "Secret".into(),
            custom_title: None,
            url: "https://secret.example/".into(),
            favicon: None,
            favicon_image: None,
            is_loading: false,
            can_navigate_back: false,
            can_navigate_forward: false,
            can_undo: false,
            can_redo: false,
            is_node_picker_active: false,
            is_audible: false,
            is_muted: false,
            closing: false,
        });
        model.tab_windows.insert(priv_tab, win_priv);
        model.private_tabs.insert(priv_tab);
        model
            .windows
            .push(Window::new_private(win_priv, Some(priv_space), Some(priv_tab)));

        let file = snapshot(&model, 1234);
        assert_eq!(file.windows.len(), 2, "only the two normal windows are saved");
        assert_eq!(file.windows[1].tabs.len(), 1);
        assert_eq!(file.windows[1].tabs[0].url, "https://example.org/second");
        assert_eq!(file.windows[1].tabs[0].history_snapshot.as_deref(), Some("deadbeef"));
        assert!(
            file.windows
                .iter()
                .flat_map(|w| &w.tabs)
                .all(|t| !t.url.contains("secret.example"))
        );

        let mut restored = crate::stub::sample_model(false);
        let (summary, ..) = restore(&mut restored, &file, 2000, 500, 300);
        assert_eq!(summary.windows.len(), 2);
        assert_eq!(restored.windows.len(), 2);
        assert_eq!(restored.windows[0].id, win1);
        assert_eq!(restored.windows[1].active_space, Some(restored.spaces[1].id));
        let restored_win2_tab = summary.windows[1].1.expect("win2 active tab");
        assert_eq!(
            restored.tab(restored_win2_tab).unwrap().url,
            "https://example.org/second"
        );
        assert_eq!(
            restored
                .tab_session_history
                .get(&restored_win2_tab)
                .map(SessionHistoryBlob::to_hex)
                .as_deref(),
            Some("deadbeef")
        );
        assert!(!restored.unloaded_tabs.contains(&restored_win2_tab));
    }

    #[test]
    fn private_and_empty_tabs_are_not_kept() {
        let mut model = crate::stub::sample_model(true);
        let before = snapshot(&model, 0).windows[0].tabs.len();
        let first = model.tabs.iter().find(|t| keeps(&model, t)).unwrap().id;
        model.private_tabs.insert(first);
        assert_eq!(snapshot(&model, 0).windows[0].tabs.len(), before - 1);
        let blank = model
            .tabs
            .iter()
            .position(|t| t.kind == TabKind::Normal && t.id != first)
            .unwrap();
        model.tabs[blank].url = "about:blank".into();
        assert_eq!(snapshot(&model, 0).windows[0].tabs.len(), before - 2);
    }

    #[test]
    fn empty_secondary_normal_windows_are_not_saved_or_restored() {
        let mut model = crate::stub::sample_model(true);
        let space1 = model.spaces[0].id;
        model.windows.push(Window::new_normal(WindowId(2), Some(space1), None));

        let file = snapshot(&model, 1234);
        assert_eq!(file.windows.len(), 1, "empty secondary normal window must not be saved");

        // Also ensure pre-existing session.json files containing an empty secondary normal window skip it on restore.
        let mut legacy = file;
        legacy.windows.push(WindowRecord {
            kind: "normal".to_string(),
            ..WindowRecord::default()
        });
        let mut restored = crate::stub::sample_model(false);
        let (summary, ..) = restore(&mut restored, &legacy, 2000, 500, 300);
        assert_eq!(summary.windows.len(), 1);
        assert_eq!(restored.windows.len(), 1);
    }

    #[test]
    fn only_pinned_background_tabs_are_saved_and_restore_as_sleeping_pinned_tabs() {
        use crate::background_tabs::BackgroundTabOwner;
        use crate::model::{AgentId, ConversationId};

        let mut model = crate::stub::sample_model(true);
        let mk_bg = |id: u64, title: &str, url: &str| Tab {
            id: TabId(id),
            view_id: Some(id),
            space_id: None,
            folder_id: None,
            split_group_id: None,
            kind: TabKind::Background,
            title: title.into(),
            custom_title: None,
            url: url.into(),
            favicon: None,
            favicon_image: None,
            is_loading: false,
            can_navigate_back: false,
            can_navigate_forward: false,
            can_undo: false,
            can_redo: false,
            is_node_picker_active: false,
            is_audible: false,
            is_muted: false,
            closing: false,
        };

        // Unpinned user tab, unpinned agent tab, pinned blank URL, and pinned saveable user tab.
        model
            .tabs
            .push(mk_bg(910, "Unpinned User", "https://ephemeral-user.example/"));
        model.background_tabs.insert(TabId(910), BackgroundTabOwner::User);

        model
            .tabs
            .push(mk_bg(911, "Unpinned Agent", "https://ephemeral-agent.example/"));
        model.background_tabs.insert(
            TabId(911),
            BackgroundTabOwner::agent(AgentId::new("claude-code"), ConversationId(1), "Run"),
        );

        model.tabs.push(mk_bg(912, "Pinned Blank", "about:blank"));
        model.background_tabs.insert(TabId(912), BackgroundTabOwner::User);
        model.pinned_background_tabs.insert(TabId(912));

        model.tabs.push(mk_bg(913, "Pinned Music", "https://music.example/"));
        model.background_tabs.insert(TabId(913), BackgroundTabOwner::User);
        model.pinned_background_tabs.insert(TabId(913));

        let file = snapshot(&model, 999);
        let saved_bg: Vec<&str> = file
            .windows
            .iter()
            .flat_map(|w| &w.tabs)
            .filter(|t| t.kind == "background")
            .map(|t| t.url.as_str())
            .collect();
        assert_eq!(saved_bg, vec!["https://music.example/"]);

        // Full `restore()` restores it as pinned, unloaded, and `User`-owned.
        let mut full_restored = crate::stub::sample_model(false);
        let (summary, ..) = restore(&mut full_restored, &file, 3000, 500, 300);
        let bg_tabs = full_restored.background_tabs_ordered();
        assert_eq!(bg_tabs.len(), 1);
        assert_eq!(bg_tabs[0].url, "https://music.example/");
        assert!(full_restored.is_background_tab_pinned(bg_tabs[0].id));
        assert!(full_restored.is_tab_unloaded(bg_tabs[0].id));
        assert_eq!(
            full_restored.background_tab_owner(bg_tabs[0].id),
            Some(&BackgroundTabOwner::User)
        );
        assert_ne!(summary.primary_active_tab, Some(bg_tabs[0].id));

        // A start that doesn't continue the session has it as well.
        let mut fresh = crate::stub::sample_model(false);
        restore(&mut fresh, &lasting_part(&file), 4000, 500, 300);
        let bg_tabs = fresh.background_tabs_ordered();
        assert_eq!(bg_tabs.len(), 1);
        assert_eq!(bg_tabs[0].url, "https://music.example/");
        assert!(fresh.is_background_tab_pinned(bg_tabs[0].id));
        assert!(fresh.is_tab_unloaded(bg_tabs[0].id));
        assert!(!fresh.tab_windows.contains_key(&bg_tabs[0].id));
    }

    #[test]
    fn a_folder_tab_of_a_second_window_stays_in_its_folder() {
        let mut model = crate::stub::sample_model(true);
        let folder = model.folders[0].clone();
        let tab = folder.tab_ids[0];
        let url = "https://in-a-folder.example/".to_string();
        model.tabs.iter_mut().find(|t| t.id == tab).unwrap().url = url.clone();
        let win2 = WindowId(2);
        model
            .windows
            .push(Window::new_normal(win2, Some(folder.space_id), Some(tab)));
        model.tab_windows.insert(tab, win2);
        let file = snapshot(&model, 1);
        assert_eq!(file.windows[1].tabs.len(), 1);

        for saved in [file.clone(), lasting_part(&file)] {
            let mut restored = crate::stub::sample_model(false);
            restore(&mut restored, &saved, 1000, 500, 300);
            let back = restored.folders.iter().find(|f| f.name == folder.name).unwrap();
            assert_eq!(back.tab_ids.len(), folder.tab_ids.len());
            let tab = restored.tabs.iter().find(|tab| tab.url == url).unwrap();
            assert_eq!(tab.folder_id, Some(back.id));
            assert!(back.tab_ids.contains(&tab.id));
        }
        assert!(
            open_part(&file)
                .windows
                .iter()
                .skip(1)
                .all(|window| window.tabs.is_empty())
        );
    }

    #[test]
    fn a_blank_window_opened_first_does_not_take_the_place_of_the_shared_tabs() {
        let mut model = crate::stub::sample_model(true);
        let space = Space {
            id: SpaceId(99),
            name: "Default".to_string(),
            ..model.spaces[0].clone()
        };
        let blank = WindowId(99);
        model.space_owners.insert(space.id, blank);
        model.windows.insert(0, Window::new_blank(blank, Some(space.id), None));
        model.spaces.push(space);
        let file = snapshot(&model, 1);
        assert_eq!(file.windows[0].kind, "normal");

        // A file that was saved the other way around.
        let mut old = file.clone();
        old.windows.reverse();
        assert_eq!(old.windows[0].kind, "blank");
        let path = std::env::temp_dir().join(format!("zendia-blank-first-{}.json", std::process::id()));
        save(&path, &old).unwrap();
        let loaded = load(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded, Some(file));
    }
}
