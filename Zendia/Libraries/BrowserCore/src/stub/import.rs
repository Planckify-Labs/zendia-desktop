/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core handlers for browser data import: discovery, dialog state, profile/file execution, and real store persistence.

use super::{MAX_ESSENTIALS, StubBackend};
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::import::crypto::ChromiumPasswordDecryptor;
use crate::import::{
    ImportEnvironment, ImportFileKind, ImportJobPhase, ImportPayload, ImportResourceKind, ImportSummary,
    ImportedBookmarkNode, ImportedSidebarItem, ImportedSpaceTheme, discover_import_sources, run_file_import,
    run_profile_import,
};
use crate::model::{
    BOOKMARKS_MENU, BOOKMARKS_TOOLBAR, Bookmark, BookmarkFolder, BookmarkId, Essential, Folder, FolderId, HistoryEntry,
    HistoryEntryId, MAX_FOLDER_DEPTH, OTHER_BOOKMARKS, PinnedTab, Space, SpaceGradient, SpaceId, Tab, TabId, TabKind,
};
use crate::space_appearance::{
    ColorHarmony, DotColorMode, GradientDot, SpaceAppearance, SpaceColorScheme, TextureKind,
};
use std::path::Path;

impl StubBackend {
    /// Attaches a filesystem [`ImportEnvironment`]. Other browsers' profiles are scanned only when something shows
    /// them (the import dialog, onboarding's Move-in), as Firefox's migration wizard does.
    pub fn attach_import_environment(&self, env: ImportEnvironment) {
        *self
            .import_environment
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(env);
    }

    /// Rescans the attached [`ImportEnvironment`] for browsers and updates both the import dialog and onboarding.
    pub fn refresh_import_sources(&self) {
        let env = self
            .import_environment
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let Some(env) = env else {
            return;
        };
        let sources = discover_import_sources(&env);
        let onboarding_sources: Vec<_> = sources.iter().map(|s| s.to_onboarding_source()).collect();

        let (dialog_state, onboarding_state) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.import_dialog.sources = sources;
            state.model.import_dialog.bookmarks_as_pinned_folders =
                state.model.settings.migration_bookmarks_as_pinned_folders;
            state.model.import_dialog.sync_selection_after_discovery();
            state.model.onboarding.import_sources = onboarding_sources;
            (state.model.import_dialog.clone(), state.model.onboarding.clone())
        };
        self.bus.publish(Event::ImportDialogChanged { state: dialog_state });
        self.publish_onboarding(onboarding_state);
    }

    /// Executes a profile import against the attached [`ImportEnvironment`] and writes all imported items into
    /// Zendia's real stores (bookmarks, history, encrypted logins, spaces, pinned folders, essentials).
    pub fn execute_profile_import(
        &self,
        source_key: &str,
        profile_id: Option<&str>,
        selected_resources: Option<&[ImportResourceKind]>,
        decryptor_override: Option<&dyn ChromiumPasswordDecryptor>,
    ) -> Result<ImportSummary, String> {
        let env = self
            .import_environment
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
            .ok_or_else(|| "no import environment attached".to_string())?;

        let (resources, as_pinned_folders, source_display) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let resources = match selected_resources {
                Some(r) => r.to_vec(),
                None => {
                    if state.model.import_dialog.selected_resources.is_empty() {
                        ImportResourceKind::ALL.to_vec()
                    } else {
                        state.model.import_dialog.selected_resources.clone()
                    }
                }
            };
            let display = state
                .model
                .import_dialog
                .sources
                .iter()
                .find(|s| s.key == source_key)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| source_key.to_string());
            state.model.import_dialog.phase = ImportJobPhase::Running {
                source_name: display.clone(),
            };
            let dialog = state.model.import_dialog.clone();
            let pinned_pref = state.model.settings.migration_bookmarks_as_pinned_folders;
            drop(state);
            self.bus.publish(Event::ImportDialogChanged { state: dialog });
            (resources, pinned_pref, display)
        };

        let payload = match run_profile_import(
            &env,
            source_key,
            profile_id,
            &resources,
            as_pinned_folders,
            decryptor_override,
        ) {
            Ok(p) => p,
            Err(err) => {
                let dialog = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.import_dialog.phase = ImportJobPhase::Error(err.clone());
                    state.model.import_dialog.clone()
                };
                self.bus.publish(Event::ImportDialogChanged { state: dialog });
                return Err(format!("Import from {source_display} failed: {err}"));
            }
        };

        Ok(self.apply_import_payload(payload))
    }

    /// Executes a standalone bookmark HTML/JSON or password CSV file import into Zendia's real stores.
    pub fn execute_file_import(&self, kind: ImportFileKind, path: &Path) -> Result<ImportSummary, String> {
        let as_pinned_folders = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let label = match kind {
                ImportFileKind::BookmarksHtml => "Bookmarks File",
                ImportFileKind::PasswordsCsv => "Passwords CSV",
            };
            state.model.import_dialog.phase = ImportJobPhase::Running {
                source_name: label.to_string(),
            };
            let dialog = state.model.import_dialog.clone();
            let pref = state.model.settings.migration_bookmarks_as_pinned_folders;
            drop(state);
            self.bus.publish(Event::ImportDialogChanged { state: dialog });
            pref
        };

        let payload = match run_file_import(kind, path, as_pinned_folders) {
            Ok(p) => p,
            Err(err) => {
                let dialog = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.import_dialog.phase = ImportJobPhase::Error(err.clone());
                    state.model.import_dialog.clone()
                };
                self.bus.publish(Event::ImportDialogChanged { state: dialog });
                return Err(err);
            }
        };

        Ok(self.apply_import_payload(payload))
    }

    /// Applies an [`ImportPayload`] to Zendia's real bookmark, history, encrypted password, and space/tab stores.
    pub fn apply_import_payload(&self, payload: ImportPayload) -> ImportSummary {
        let mut summary = ImportSummary {
            source_key: payload.source_key.clone(),
            source_name: payload.source_name.clone(),
            profile_name: payload.profile_name.clone(),
            warnings: payload.warnings.clone(),
            ..Default::default()
        };

        // 1. Bookmarks -> real bookmark model + `bookmarks.json`.
        let mut bookmarked_urls: Vec<String> = Vec::new();
        let mut folders_changed = false;
        if !payload.bookmarks.is_empty() {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.bookmark_folders.is_empty() {
                state.model.bookmark_folders = crate::model::root_bookmark_folders();
                folders_changed = true;
            }
            let now_unix = now_unix_secs();
            let mut next_folder_id = state
                .model
                .bookmark_folders
                .iter()
                .map(|f| f.id)
                .max()
                .unwrap_or(OTHER_BOOKMARKS)
                + 1;
            let mut next_bookmark_id = state.model.bookmarks.iter().map(|b| b.id.0).max().unwrap_or(0) + 1;

            #[allow(clippy::too_many_arguments)]
            fn insert_nodes(
                nodes: &[ImportedBookmarkNode],
                parent_id: u64,
                parent_title: &str,
                folders: &mut Vec<BookmarkFolder>,
                bookmarks: &mut Vec<Bookmark>,
                next_folder_id: &mut u64,
                next_bookmark_id: &mut u64,
                now_unix: u64,
                added_urls: &mut Vec<String>,
                folders_changed: &mut bool,
            ) -> usize {
                let mut count = 0;
                for node in nodes {
                    match node {
                        ImportedBookmarkNode::Bookmark {
                            title,
                            url,
                            created_at_unix,
                        } => {
                            let norm = url.trim().trim_end_matches('/').to_ascii_lowercase();
                            let exists = bookmarks.iter().any(|b| {
                                b.folder_id == parent_id
                                    && b.url.trim().trim_end_matches('/').to_ascii_lowercase() == norm
                            });
                            if exists {
                                continue;
                            }
                            let id = BookmarkId(*next_bookmark_id);
                            *next_bookmark_id += 1;
                            bookmarks.push(Bookmark {
                                id,
                                url: url.clone(),
                                title: if title.trim().is_empty() {
                                    url.clone()
                                } else {
                                    title.clone()
                                },
                                favicon: None,
                                folder: Some(parent_title.to_string()),
                                created_at_unix: if *created_at_unix > 0 {
                                    *created_at_unix
                                } else {
                                    now_unix
                                },
                                folder_id: parent_id,
                                spaces: Vec::new(),
                            });
                            added_urls.push(url.clone());
                            count += 1;
                        }
                        ImportedBookmarkNode::Folder { title, children } => {
                            let clean_title = if title.trim().is_empty() {
                                "Imported Folder"
                            } else {
                                title.trim()
                            };
                            let fid = if let Some(existing) = folders
                                .iter()
                                .find(|f| f.parent == Some(parent_id) && f.title == clean_title)
                            {
                                existing.id
                            } else {
                                let fid = *next_folder_id;
                                *next_folder_id += 1;
                                folders.push(BookmarkFolder {
                                    id: fid,
                                    title: clean_title.to_string(),
                                    parent: Some(parent_id),
                                });
                                *folders_changed = true;
                                fid
                            };
                            count += insert_nodes(
                                children,
                                fid,
                                clean_title,
                                folders,
                                bookmarks,
                                next_folder_id,
                                next_bookmark_id,
                                now_unix,
                                added_urls,
                                folders_changed,
                            );
                        }
                    }
                }
                count
            }

            let mut model_folders = std::mem::take(&mut state.model.bookmark_folders);
            let mut model_bookmarks = std::mem::take(&mut state.model.bookmarks);
            summary.bookmarks_imported += insert_nodes(
                &payload.bookmarks.toolbar,
                BOOKMARKS_TOOLBAR,
                "Bookmarks Toolbar",
                &mut model_folders,
                &mut model_bookmarks,
                &mut next_folder_id,
                &mut next_bookmark_id,
                now_unix,
                &mut bookmarked_urls,
                &mut folders_changed,
            );
            summary.bookmarks_imported += insert_nodes(
                &payload.bookmarks.menu,
                BOOKMARKS_MENU,
                "Bookmarks Menu",
                &mut model_folders,
                &mut model_bookmarks,
                &mut next_folder_id,
                &mut next_bookmark_id,
                now_unix,
                &mut bookmarked_urls,
                &mut folders_changed,
            );
            summary.bookmarks_imported += insert_nodes(
                &payload.bookmarks.other,
                OTHER_BOOKMARKS,
                "Other Bookmarks",
                &mut model_folders,
                &mut model_bookmarks,
                &mut next_folder_id,
                &mut next_bookmark_id,
                now_unix,
                &mut bookmarked_urls,
                &mut folders_changed,
            );
            state.model.bookmark_folders = model_folders;
            state.model.bookmarks = model_bookmarks;
            drop(state);

            if summary.bookmarks_imported > 0 || folders_changed {
                self.publish_bookmarks(&bookmarked_urls, folders_changed);
            }
        }

        // 2. History -> real `HistoryStore` (`history.jsonl`) or in-memory model.
        if !payload.history.is_empty() {
            let updated_history = {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                if let Some(store) = state.history_store.as_mut() {
                    for entry in &payload.history {
                        if store.visit(
                            &entry.url,
                            (!entry.title.is_empty()).then_some(entry.title.as_str()),
                            entry.visited_at_unix,
                            false,
                        ) {
                            summary.history_imported += 1;
                        }
                    }
                    state.model.history = store.entries();
                } else {
                    let mut next_id = state.model.history.iter().map(|h| h.id.0).max().unwrap_or(0) + 1;
                    for entry in &payload.history {
                        if !crate::history_store::is_recordable(&entry.url) {
                            continue;
                        }
                        if let Some(existing) = state.model.history.iter_mut().find(|h| h.url == entry.url) {
                            if entry.visited_at_unix > existing.visited_at_unix {
                                existing.visited_at_unix = entry.visited_at_unix;
                            }
                            if existing.title.is_empty() && !entry.title.is_empty() {
                                existing.title = entry.title.clone();
                            }
                            existing.visit_count = existing.visit_count.saturating_add(entry.visit_count);
                        } else {
                            state.model.history.push(HistoryEntry {
                                id: HistoryEntryId(next_id),
                                url: entry.url.clone(),
                                title: entry.title.clone(),
                                visited_at_unix: entry.visited_at_unix,
                                visit_count: entry.visit_count.max(1),
                            });
                            next_id += 1;
                        }
                        summary.history_imported += 1;
                    }
                    state
                        .model
                        .history
                        .sort_by_key(|h| std::cmp::Reverse(h.visited_at_unix));
                }
                state.model.history.clone()
            };
            if summary.history_imported > 0 {
                self.bus.publish(Event::HistoryChanged {
                    history: updated_history,
                });
            }
        }

        // Cookies -> the engine's cookie jar, so the user stays signed in to sites.
        if !payload.cookies.is_empty() {
            match (self.current_tab_source(), serde_json::to_string(&payload.cookies)) {
                (Some(source), Ok(json)) => match source.import_cookies(&json) {
                    Ok(count) => summary.cookies_imported = count,
                    Err(error) => summary.warnings.push(format!("Cookies: {error}")),
                },
                _ => summary
                    .warnings
                    .push("Cookies: the engine is not available".to_string()),
            }
        }

        // 3. Passwords -> real encrypted `logins.json` via `stub/passwords.rs`.
        if !payload.logins.is_empty() {
            let now_ms = crate::passwords::now_millis();
            let converted: Vec<crate::passwords::Login> = payload
                .logins
                .iter()
                .map(|src| {
                    let mut login = super::passwords::new_login(
                        src.origin.clone(),
                        src.username.clone(),
                        src.password.clone(),
                        if src.time_created > 0 { src.time_created } else { now_ms },
                    );
                    login.form_action_origin = src.form_action_origin.clone();
                    login.http_realm = src.http_realm.clone();
                    login.username_field = src.username_field.clone();
                    login.password_field = src.password_field.clone();
                    if src.time_last_used > 0 {
                        login.time_last_used = src.time_last_used;
                    }
                    if src.time_password_changed > 0 {
                        login.time_password_changed = src.time_password_changed;
                    }
                    login.times_used = src.times_used;
                    login
                })
                .collect();
            match self.import_browser_logins(converted) {
                Ok((added, updated)) => {
                    summary.passwords_imported = added + updated;
                }
                Err(err) => {
                    summary.warnings.push(format!("Passwords not imported: {err}"));
                }
            }
        }

        // 4. Spaces, essentials, pinned folders, and pinned tabs in core model.
        let mut structure_changed = false;
        if !payload.essentials.is_empty() || !payload.spaces.is_empty() || !payload.bookmark_pinned_folders.is_empty() {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());

            // 4a. Essentials (up to `MAX_ESSENTIALS`, deduplicated by URL).
            for (title, url) in &payload.essentials {
                if state.model.essentials.len() >= MAX_ESSENTIALS {
                    break;
                }
                let norm = url.trim().trim_end_matches('/').to_ascii_lowercase();
                let already = state.model.essentials.iter().any(|e| {
                    state
                        .model
                        .tab(e.tab_id)
                        .is_some_and(|t| t.url.trim().trim_end_matches('/').to_ascii_lowercase() == norm)
                });
                if already {
                    continue;
                }
                let tab_id = state.alloc_unloaded_tab_id();
                let tab = unloaded_tab(tab_id, None, None, TabKind::Essential, title, url);
                state.model.tabs.push(tab);
                state.model.unloaded_tabs.insert(tab_id);
                state.model.pinned_urls.insert(tab_id, url.clone());
                let order = state.model.essentials.len();
                state.model.essentials.push(Essential { tab_id, order });
                summary.essentials_imported += 1;
                structure_changed = true;
            }

            // Helper to recursively insert sidebar folders & pinned tabs into `space_id`.
            fn insert_sidebar_items(
                state: &mut super::StubState,
                space_id: SpaceId,
                parent_folder_id: Option<FolderId>,
                depth: usize,
                items: &[ImportedSidebarItem],
                folders_added: &mut usize,
                tabs_added: &mut usize,
            ) {
                for item in items {
                    match item {
                        ImportedSidebarItem::Tab { title, url } => {
                            let tab_id = state.alloc_unloaded_tab_id();
                            let tab =
                                unloaded_tab(tab_id, Some(space_id), parent_folder_id, TabKind::Pinned, title, url);
                            state.model.tabs.push(tab);
                            state.model.unloaded_tabs.insert(tab_id);
                            state.model.pinned_urls.insert(tab_id, url.clone());
                            if let Some(fid) = parent_folder_id {
                                if let Some(folder) = state.model.folders.iter_mut().find(|f| f.id == fid) {
                                    folder.tab_ids.push(tab_id);
                                }
                            } else {
                                let order = state
                                    .model
                                    .pinned_tabs
                                    .iter()
                                    .filter(|p| p.space_id == space_id)
                                    .count();
                                state.model.pinned_tabs.push(PinnedTab {
                                    tab_id,
                                    space_id,
                                    order,
                                });
                            }
                            *tabs_added += 1;
                        }
                        ImportedSidebarItem::Folder {
                            title,
                            collapsed,
                            items: children,
                        } => {
                            if depth >= MAX_FOLDER_DEPTH {
                                insert_sidebar_items(
                                    state,
                                    space_id,
                                    parent_folder_id,
                                    depth,
                                    children,
                                    folders_added,
                                    tabs_added,
                                );
                                continue;
                            }
                            let folder_id = FolderId(state.next_folder_id);
                            state.next_folder_id += 1;
                            state.model.folders.push(Folder {
                                id: folder_id,
                                space_id,
                                name: if title.trim().is_empty() {
                                    "Imported Folder".to_string()
                                } else {
                                    title.clone()
                                },
                                icon: "folder".to_string(),
                                collapsed: *collapsed,
                                tab_ids: Vec::new(),
                            });
                            if let Some(pid) = parent_folder_id {
                                state.model.folder_parents.insert(folder_id, pid);
                            }
                            *folders_added += 1;
                            insert_sidebar_items(
                                state,
                                space_id,
                                Some(folder_id),
                                depth + 1,
                                children,
                                folders_added,
                                tabs_added,
                            );
                        }
                    }
                }
            }

            // 4b. Imported Zen / Arc spaces.
            let first_space_id = state.model.spaces.iter().map(|s| s.id.0).max().unwrap_or(0) + 1;
            for (next_space_id, plan) in (first_space_id..).zip(payload.spaces.iter()) {
                let space_id = SpaceId(next_space_id);
                let gradient = plan
                    .theme
                    .as_ref()
                    .map(theme_to_gradient)
                    .unwrap_or_else(|| SpaceGradient {
                        stops: vec![(88, 126, 214), (118, 92, 198)],
                        angle_deg: 135.0,
                        opacity: 0.45,
                    });
                let icon = plan.icon.clone().unwrap_or_else(|| "✦".to_string());
                state.model.spaces.push(Space {
                    id: space_id,
                    name: plan.name.clone(),
                    icon,
                    gradient,
                    last_active_tab: None,
                });
                if let Some(theme) = &plan.theme {
                    state
                        .model
                        .space_appearances
                        .insert(space_id, theme_to_appearance(theme));
                }
                summary.spaces_imported += 1;
                insert_sidebar_items(
                    &mut state,
                    space_id,
                    None,
                    0,
                    &plan.items,
                    &mut summary.pinned_folders_imported,
                    &mut summary.pinned_tabs_imported,
                );
                structure_changed = true;
            }

            // 4c. Bookmark folders -> collapsed pinned folders in active space.
            if !payload.bookmark_pinned_folders.is_empty()
                && let Some(target_space) = state
                    .model
                    .active_space
                    .or_else(|| state.model.spaces.first().map(|s| s.id))
            {
                insert_sidebar_items(
                    &mut state,
                    target_space,
                    None,
                    0,
                    &payload.bookmark_pinned_folders,
                    &mut summary.pinned_folders_imported,
                    &mut summary.pinned_tabs_imported,
                );
                structure_changed = true;
            }
        }

        let dialog_state = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.import_dialog.phase = ImportJobPhase::Done;
            state.model.import_dialog.last_summary = Some(summary.clone());
            state.model.import_dialog.clone()
        };

        if structure_changed {
            self.bus.publish(Event::ModelReplaced);
        }
        self.bus.publish(Event::ImportDialogChanged { state: dialog_state });
        self.bus.publish(Event::ImportFinished {
            summary: summary.clone(),
        });
        summary
    }

    /// Handles `import.start` from either onboarding Move-in or the Import dialog.
    pub(super) fn handle_import_start_real(&self, source_key: String, profile_id: Option<String>) -> CommandResult {
        let key = source_key.trim().to_string();
        if key.is_empty() {
            return Err(CommandError::InvalidArgument {
                command: "import.start".to_string(),
                message: "source_key must not be empty".to_string(),
            });
        }
        let has_env = self
            .import_environment
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some();

        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.last_import = Some((key.clone(), profile_id.clone()));
            state.model.onboarding.clone()
        };
        self.bus.publish(Event::ImportStarted {
            source_key: key.clone(),
            profile_id: profile_id.clone(),
        });
        self.publish_onboarding(onboarding);

        if has_env {
            let summary = self
                .execute_profile_import(&key, profile_id.as_deref(), None, None)
                .map_err(CommandError::Failed)?;
            self.toast(&format!(
                "Imported {} from {}",
                format_import_counts(&summary),
                summary.source_name
            ));
        }
        Ok(())
    }

    pub(super) fn handle_import_command(&self, command: Command) -> CommandResult {
        match command {
            Command::ImportOpen { source_key } => {
                self.refresh_import_sources();
                let dialog = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.import_dialog.open = true;
                    state.model.import_dialog.phase = ImportJobPhase::Idle;
                    state.model.import_dialog.bookmarks_as_pinned_folders =
                        state.model.settings.migration_bookmarks_as_pinned_folders;
                    if let Some(key) = source_key
                        && state.model.import_dialog.sources.iter().any(|s| s.key == key)
                    {
                        state.model.import_dialog.selected_source_key = Some(key);
                        state.model.import_dialog.selected_profile_id = None;
                    }
                    state.model.import_dialog.sync_selection_after_discovery();
                    state.model.import_dialog.clone()
                };
                self.bus.publish(Event::ImportDialogChanged { state: dialog });
                self.request_view(ViewRequest::ImportDialogOpen);
                Ok(())
            }
            Command::ImportClose => {
                let dialog = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.import_dialog.open = false;
                    state.model.import_dialog.clone()
                };
                self.bus.publish(Event::ImportDialogChanged { state: dialog });
                self.request_view(ViewRequest::ImportDialogClose);
                Ok(())
            }
            Command::ImportRefresh => {
                self.refresh_import_sources();
                Ok(())
            }
            Command::ImportSelectSource { source_key, profile_id } => {
                let dialog = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(source) = state
                        .model
                        .import_dialog
                        .sources
                        .iter()
                        .find(|s| s.key == source_key)
                        .cloned()
                    else {
                        return Err(CommandError::TargetNotFound {
                            command: "import.select_source".to_string(),
                            target: source_key,
                        });
                    };
                    let chosen_profile = profile_id
                        .filter(|pid| source.profiles.iter().any(|p| p.id == *pid))
                        .or_else(|| source.profiles.first().map(|p| p.id.clone()));
                    let avail = source
                        .profile(chosen_profile.as_deref())
                        .map(|p| p.available_resources.clone())
                        .unwrap_or_else(|| source.available_resources.clone());
                    state.model.import_dialog.selected_source_key = Some(source.key);
                    state.model.import_dialog.selected_profile_id = chosen_profile;
                    state.model.import_dialog.selected_resources = avail;
                    state.model.import_dialog.phase = ImportJobPhase::Idle;
                    state.model.import_dialog.clone()
                };
                self.bus.publish(Event::ImportDialogChanged { state: dialog });
                Ok(())
            }
            Command::ImportToggleResource { resource, enabled } => {
                let dialog = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let list = &mut state.model.import_dialog.selected_resources;
                    if enabled {
                        if !list.contains(&resource) {
                            list.push(resource);
                        }
                    } else {
                        list.retain(|r| *r != resource);
                    }
                    state.model.import_dialog.clone()
                };
                self.bus.publish(Event::ImportDialogChanged { state: dialog });
                Ok(())
            }
            Command::ImportFile { kind, path } => {
                let summary = self
                    .execute_file_import(kind, Path::new(&path))
                    .map_err(CommandError::Failed)?;
                self.toast(&format!(
                    "Imported {} from {}",
                    format_import_counts(&summary),
                    summary.profile_name
                ));
                Ok(())
            }
            other => Err(CommandError::UnknownCommand(other.name().to_string())),
        }
    }
}

fn unloaded_tab(
    id: TabId,
    space_id: Option<SpaceId>,
    folder_id: Option<FolderId>,
    kind: TabKind,
    title: &str,
    url: &str,
) -> Tab {
    Tab {
        id,
        view_id: None,
        space_id,
        folder_id,
        split_group_id: None,
        kind,
        title: if title.trim().is_empty() {
            url.to_string()
        } else {
            title.to_string()
        },
        custom_title: None,
        url: url.to_string(),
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
    }
}

fn theme_to_gradient(theme: &ImportedSpaceTheme) -> SpaceGradient {
    let stops = theme.colors.iter().map(|[r, g, b]| (*r, *g, *b)).collect();
    SpaceGradient {
        stops,
        angle_deg: 135.0,
        opacity: theme.opacity.clamp(0.15, 0.9),
    }
}

fn theme_to_appearance(theme: &ImportedSpaceTheme) -> SpaceAppearance {
    let dots: Vec<GradientDot> = theme
        .colors
        .iter()
        .enumerate()
        .map(|(idx, [r, g, b])| GradientDot {
            id: idx as u8,
            x: 110.0 + (idx as f32) * 55.0,
            y: 140.0,
            rgb: (*r, *g, *b),
            is_primary: idx == 0,
            mode: DotColorMode::Standard,
            lightness: 50.0,
        })
        .collect();
    SpaceAppearance {
        dots,
        harmony: ColorHarmony::Floating,
        scheme: SpaceColorScheme::Auto,
        preset: None,
        opacity: theme.opacity.clamp(0.15, 0.9),
        texture_kind: TextureKind::Grain,
        texture_amount: theme.texture.clamp(0.0, 1.0),
        lightness: 50.0,
        profile: "Default".to_string(),
    }
}

fn format_import_counts(summary: &ImportSummary) -> String {
    let mut parts = Vec::new();
    if summary.bookmarks_imported > 0 {
        parts.push(format!("{} bookmarks", summary.bookmarks_imported));
    }
    if summary.history_imported > 0 {
        parts.push(format!("{} history items", summary.history_imported));
    }
    if summary.passwords_imported > 0 {
        parts.push(format!("{} passwords", summary.passwords_imported));
    }
    if summary.spaces_imported > 0 {
        parts.push(format!("{} spaces", summary.spaces_imported));
    }
    if summary.pinned_tabs_imported > 0 {
        parts.push(format!("{} pinned tabs", summary.pinned_tabs_imported));
    }
    if summary.essentials_imported > 0 {
        parts.push(format!("{} essentials", summary.essentials_imported));
    }
    if parts.is_empty() {
        "no new items".to_string()
    } else {
        parts.join(", ")
    }
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::default_browser::{DefaultBrowserStatus, NoopDefaultBrowserBackend};
    use crate::import::browsers::compress_mozlz4_literals;
    use crate::import::sqlite::SqliteDb;
    use crate::spellcheck::HunspellBackend;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("zendia-stub-int-{tag}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn stub_import_persists_bookmarks_history_logins_and_zen_spaces() {
        let dir = tmp_dir("import");
        let profile_dir = dir.join("zendia-profile");
        let fake_home = dir.join("fake-home");
        std::fs::create_dir_all(&profile_dir).unwrap();

        // Build a fake Zen profile with bookmarks, history, spaces, folders, pinned tabs, and essentials.
        let zen_base = fake_home.join(".zen");
        let zen_prof = zen_base.join("xyz.Default");
        std::fs::create_dir_all(&zen_prof).unwrap();
        std::fs::write(
            zen_base.join("profiles.ini"),
            "[Profile0]\nName=Default\nIsRelative=1\nPath=xyz.Default\nDefault=1\n",
        )
        .unwrap();
        let now_us = (now_unix_secs() as i64) * 1_000_000;
        SqliteDb::create_for_test(
            &zen_prof.join("places.sqlite"),
            &[
                "CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url LONGVARCHAR, title LONGVARCHAR, visit_count INTEGER, hidden INTEGER, last_visit_date INTEGER)",
                "CREATE TABLE moz_historyvisits (id INTEGER PRIMARY KEY, place_id INTEGER, visit_date INTEGER)",
                "CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, type INTEGER, fk INTEGER, parent INTEGER, position INTEGER, title LONGVARCHAR, guid TEXT, dateAdded INTEGER)",
                &format!("INSERT INTO moz_places VALUES (1, 'https://zen-docs.example.com/', 'Zen Docs', 4, 0, {now_us})"),
                &format!("INSERT INTO moz_historyvisits VALUES (1, 1, {now_us})"),
                "INSERT INTO moz_bookmarks VALUES (1, 2, NULL, 0, 0, '', 'root________', 0)",
                "INSERT INTO moz_bookmarks VALUES (3, 2, NULL, 1, 0, 'toolbar', 'toolbar_____', 0)",
                "INSERT INTO moz_bookmarks VALUES (10, 2, NULL, 3, 0, 'Guides', 'folder10____', 0)",
                &format!("INSERT INTO moz_bookmarks VALUES (11, 1, 1, 10, 0, 'Zen Guide', 'bm11________', {now_us})"),
            ],
        )
        .unwrap();
        let session = r#"{
            "spaces": [{ "uuid": "s1", "name": "Research", "icon": "🔬" }],
            "folders": [{ "id": "f1", "name": "Papers", "workspaceId": "s1", "collapsed": true }],
            "tabs": [
                { "zenEssential": true, "entries": [{ "url": "https://calendar.example.com/", "title": "Calendar" }] },
                { "pinned": true, "zenWorkspace": "s1", "groupId": "f1", "entries": [{ "url": "https://arxiv.org/", "title": "arXiv" }] }
            ]
        }"#;
        std::fs::write(
            zen_prof.join("zen-sessions.jsonlz4"),
            compress_mozlz4_literals(session.as_bytes()),
        )
        .unwrap();

        let csv_path = dir.join("logins.csv");
        std::fs::write(
            &csv_path,
            "url,username,password\nhttps://code.example.com,dev,topsecret\n",
        )
        .unwrap();

        // Attach real stores on StubBackend.
        let core = StubBackend::new();
        let bm_path = profile_dir.join("bookmarks.json");
        let hist_path = profile_dir.join("history.jsonl");
        let logins_path = profile_dir.join("logins.json");
        let secrets_path = profile_dir.join("secrets.json");
        core.apply_bookmark_store(Some(bm_path.clone()), None);
        core.attach_history(Some(hist_path.clone()));
        let secrets: Arc<dyn crate::download_prefs::SecretStore> =
            Arc::from(crate::secrets::open_secret_store(secrets_path));
        core.attach_logins(Some(logins_path.clone()), secrets);
        core.attach_import_environment(ImportEnvironment::from_root(&fake_home));

        // Open dialog, verify discovered Zen source, and import it.
        core.invoke(Command::ImportOpen { source_key: None }).unwrap();
        assert!(core.model().import_dialog.open);
        assert_eq!(core.model().import_dialog.sources.len(), 1);
        assert_eq!(core.model().import_dialog.sources[0].key, "zen");
        assert_eq!(core.model().onboarding.import_sources.len(), 1);

        core.invoke(Command::ImportStart {
            source_key: "zen".to_string(),
            profile_id: None,
        })
        .unwrap();

        let model = core.model();
        assert!(model.bookmarks.iter().any(|b| b.url == "https://zen-docs.example.com/"));
        assert!(model.history.iter().any(|h| h.url == "https://zen-docs.example.com/"));
        assert!(model.spaces.iter().any(|s| s.name == "Research"));
        assert!(model.folders.iter().any(|f| f.name == "Papers" && f.collapsed));
        assert!(model.folders.iter().any(|f| f.name == "Guides" && f.collapsed));
        assert!(
            model
                .tabs
                .iter()
                .any(|t| t.url == "https://calendar.example.com/" && t.kind == TabKind::Essential)
        );
        assert!(bm_path.is_file());
        assert!(hist_path.is_file());

        // Import passwords CSV into encrypted logins.json.
        core.invoke(Command::ImportFile {
            kind: ImportFileKind::PasswordsCsv,
            path: csv_path.to_string_lossy().into_owned(),
        })
        .unwrap();
        assert!(logins_path.is_file());
        assert!(core.model().logins.iter().any(|l| l.username == "dev"));

        core.invoke(Command::ImportClose).unwrap();
        assert!(!core.model().import_dialog.open);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stub_default_browser_startup_prompt_and_spellcheck_commands_work_end_to_end() {
        let dir = tmp_dir("db-spell");
        let core = StubBackend::new();
        core.attach_default_browser_backend(Arc::new(NoopDefaultBrowserBackend::default()));

        // First startup skips prompt per `browser.shell.skipDefaultBrowserCheckOnFirstRun = true`.
        core.evaluate_startup_default_browser_check(DefaultBrowserStatus::NotDefault, false);
        assert!(!core.model().default_browser.prompt_visible);
        assert!(core.model().settings.did_skip_default_browser_check_on_first_run);
        assert_eq!(core.model().settings.default_browser_check_count, 1);

        // Second startup shows the prompt.
        core.evaluate_startup_default_browser_check(DefaultBrowserStatus::NotDefault, false);
        assert!(core.model().default_browser.prompt_visible);
        assert_eq!(core.model().settings.default_browser_check_count, 2);

        // Dismiss with "Don't ask again" turns off `check_default_browser`.
        core.invoke(Command::DefaultBrowserDismissPrompt { dont_ask_again: true })
            .unwrap();
        assert!(!core.model().default_browser.prompt_visible);
        assert!(!core.model().settings.check_default_browser);

        // Third startup does not prompt.
        core.evaluate_startup_default_browser_check(DefaultBrowserStatus::NotDefault, false);
        assert!(!core.model().default_browser.prompt_visible);

        // Spellcheck with real Hunspell dictionary in temp dir.
        let dict_dir = dir.join("dicts");
        std::fs::create_dir_all(&dict_dir).unwrap();
        std::fs::write(dict_dir.join("en_US.aff"), "SET UTF-8\nTRY esianrtolcdugmphbyfvkwz'\n").unwrap();
        std::fs::write(dict_dir.join("en_US.dic"), "2\nhello\nbrowser\n").unwrap();
        std::fs::write(dict_dir.join("es_ES.aff"), "SET UTF-8\nTRY esianrtolcdugmphbyfvkwz'\n").unwrap();
        std::fs::write(dict_dir.join("es_ES.dic"), "1\nhola\n").unwrap();

        let backend = Arc::new(HunspellBackend::with_dirs(
            vec![dict_dir.clone()],
            Some(dir.join("profile/persdict.dat")),
            Some(dict_dir),
            vec!["en-US".to_string()],
        ));
        core.attach_spell_check_backend(backend);
        if core.model().spellcheck.engine_available {
            assert_eq!(core.spell_check_text(1, "hello browsr").len(), 1);
            assert!(core.spell_check_guesses(1, "browsr").contains(&"browser".to_string()));

            // Learn persists to persdict.dat and removes the error.
            core.invoke(Command::SpellCheckLearn {
                word: "browsr".to_string(),
            })
            .unwrap();
            assert!(core.spell_check_text(1, "hello browsr").is_empty());
            assert!(dir.join("profile/persdict.dat").is_file());

            // Unlearn restores the error.
            core.invoke(Command::SpellCheckUnlearn {
                word: "browsr".to_string(),
            })
            .unwrap();
            assert_eq!(core.spell_check_text(1, "hello browsr").len(), 1);

            // Toggle es-ES enables Spanish alongside English.
            assert_eq!(core.spell_check_text(1, "hello hola").len(), 1);
            core.invoke(Command::SpellCheckToggleLanguage {
                language: "es-ES".to_string(),
                enabled: Some(true),
            })
            .unwrap();
            assert!(core.spell_check_text(1, "hello hola").is_empty());

            // Disabling spellcheck suppresses errors immediately.
            core.invoke(Command::SpellCheckSetEnabled { enabled: false }).unwrap();
            assert_eq!(core.model().settings.spellcheck_default, 0);
            assert!(core.spell_check_text(1, "hello browsr").is_empty());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn imported_essentials_and_folder_tabs_never_collide_with_hub_view_ids() {
        use crate::import::{ImportPayload, ImportedSidebarItem, ImportedSpacePlan};
        use crate::model::TabKind;

        let core = StubBackend::new_for_external_tabs();
        let before_ids: std::collections::HashSet<_> = core.model().tabs.iter().map(|t| t.id).collect();
        let payload = ImportPayload {
            essentials: vec![
                ("Mail".to_string(), "https://mail.example.com".to_string()),
                ("Docs".to_string(), "https://docs.example.com".to_string()),
            ],
            spaces: vec![ImportedSpacePlan {
                name: "Work".to_string(),
                icon: Some("briefcase".to_string()),
                theme: None,
                items: vec![ImportedSidebarItem::Folder {
                    title: "Mozilla Firefox".to_string(),
                    collapsed: false,
                    items: vec![
                        ImportedSidebarItem::Tab {
                            title: "MDN".to_string(),
                            url: "https://developer.mozilla.org".to_string(),
                        },
                        ImportedSidebarItem::Tab {
                            title: "Bugzilla".to_string(),
                            url: "https://bugzilla.mozilla.org".to_string(),
                        },
                    ],
                }],
            }],
            ..ImportPayload::default()
        };

        let summary = core.apply_import_payload(payload);
        assert_eq!(summary.essentials_imported, 2);
        assert_eq!(summary.pinned_folders_imported, 1);
        assert_eq!(summary.pinned_tabs_imported, 2);

        // Every imported unloaded tab sits above any sequential Hub view id.
        let imported_tabs: Vec<_> = core
            .model()
            .tabs
            .iter()
            .filter(|t| !before_ids.contains(&t.id))
            .filter(|t| t.kind == TabKind::Essential || t.folder_id.is_some())
            .map(|t| (t.id, t.title.clone(), t.url.clone(), t.kind, t.folder_id))
            .collect();
        assert_eq!(imported_tabs.len(), 4);
        for (id, ..) in &imported_tabs {
            assert!(id.0 >= crate::stub::RESTORED_TAB_IDS, "imported tab id {id:?} too low");
        }

        // Open new tabs mimicking sequential Hub view ids 1..=4 (like <leader>fn / Ctrl+T).
        let wid = core.model().windows[0].id;
        for view_id in 1..=4u64 {
            let tab_id = core.allocate_tab_id_for_view(view_id);
            core.feed_tab_opened_in_window(
                wid,
                crate::model::Tab {
                    id: tab_id,
                    view_id: Some(view_id),
                    space_id: None,
                    folder_id: None,
                    split_group_id: None,
                    kind: TabKind::Normal,
                    title: "New Tab".to_string(),
                    custom_title: None,
                    url: "about:blank".to_string(),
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
                },
                None,
                true,
            );
        }

        // All imported essentials and folder tabs remain completely intact.
        let model = core.model();
        for (id, title, url, kind, folder_id) in &imported_tabs {
            let tab = model.tab(*id).expect("imported tab must still exist");
            assert_eq!(&tab.title, title);
            assert_eq!(&tab.url, url);
            assert_eq!(tab.kind, *kind);
            assert_eq!(tab.folder_id, *folder_id);
        }
        assert_eq!(model.essentials.len(), 2);
        let folder = model.folders.iter().find(|f| f.name == "Mozilla Firefox").unwrap();
        assert_eq!(folder.tab_ids.len(), 2);
    }

    #[test]
    fn allocate_tab_id_for_view_avoids_existing_low_tab_id() {
        let core = StubBackend::new();
        // Existing default model already has low tab ids including TabId(1).
        let existing_id = core.model().tabs[0].id;
        let existing_url = core.model().tabs[0].url.clone();
        let allocated = core.allocate_tab_id_for_view(existing_id.0);
        assert_ne!(allocated, existing_id);
        assert!(allocated.0 >= crate::stub::RESTORED_TAB_IDS);
        assert_eq!(core.model().tab(existing_id).unwrap().url, existing_url);
    }
}
