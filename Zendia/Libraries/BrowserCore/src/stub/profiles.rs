/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Handles the commands for profiles (`Documentation/Profiles.md`).

use super::StubBackend;
use crate::BrowserCore;
use crate::commands::{CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::import::ImportPayload;
use crate::model::SpaceId;
use crate::profiles::copy::{CopySource, CopyStep, NewProfileStart, ProfileItem};
use crate::profiles::look::{ProfileColour, ProfileSymbol};
use crate::profiles::{
    NewProfile, ProfileEntry, ProfileManagerState, ProfileSummary, ProfilesRegistry, active_profile,
    default_registry_roots,
};
use std::path::PathBuf;

/// How strongly, at least, a space is in the profile's colour when that is picked: about as much as vim mode colours the glass
/// by its mode. A paler one vanishes under the glass's wash.
const PROFILE_COLOUR_OPACITY: f32 = 0.65;

impl StubBackend {
    /// Overrides the `(config_root, data_root)` roots used for profile registry operations (for isolated unit tests).
    pub fn set_profile_registry_roots(&self, config_root: PathBuf, data_root: PathBuf) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.profile_registry_roots = Some((config_root, data_root));
    }

    fn profile_roots(&self) -> Option<(PathBuf, PathBuf)> {
        let override_roots = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .profile_registry_roots
            .clone();
        override_roots.or_else(default_registry_roots)
    }

    fn change_profiles(&self, change: impl FnOnce(&mut ProfileManagerState)) {
        let changed = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let before = state.model.profile_manager.clone();
            let mut profiles = before.clone();
            change(&mut profiles);
            (profiles != before).then(|| {
                state.model.set_profiles(profiles.clone());
                profiles
            })
        };
        if let Some(state) = changed {
            self.bus.publish(Event::ProfileManagerChanged { state });
        }
    }

    /// Reads the profiles again. Other browsers change them too, each being a process of its own.
    pub fn refresh_profile_manager_state(&self) {
        let registry = self
            .profile_roots()
            .map(|(config, data)| ProfilesRegistry::load_or_init(&config, &data))
            .unwrap_or_default();
        let mut active = active_profile();
        if let Some(active) = &mut active
            && let Some(entry) = registry.find_by_id(&active.id)
            && active.name != entry.name
        {
            active.name = entry.name.clone();
            crate::profiles::set_active_profile(active.clone());
        }
        let active_id = active.as_ref().map(|active| active.id.as_str());
        let profiles = registry
            .profiles
            .iter()
            .map(|entry| ProfileSummary::from_entry(entry, active_id))
            .collect();
        let loose = active
            .as_ref()
            .and_then(|active| active.loose_entry())
            .map(|entry| ProfileSummary::from_entry(&entry, active_id));
        let directory = active
            .as_ref()
            .map(|active| active.root_dir.clone())
            .or_else(crate::profiles::active_profile_dir)
            .unwrap_or_default();
        self.change_profiles(|state| {
            state.active_profile_id = active.as_ref().map(|active| active.id.clone());
            state.active_profile_name = active.as_ref().map_or_else(
                || crate::profiles::FIRST_PROFILE_NAME.to_string(),
                |active| active.name.clone(),
            );
            state.active_profile_dir = directory.to_string_lossy().into_owned();
            state.temporary = active.as_ref().is_some_and(|active| active.temporary);
            state.ask_at_startup = registry.ask_at_startup;
            state.profiles = profiles;
            state.loose = loose;
        });
    }

    /// A window of this browser came to the front: it's the one links go to now, and others may have changed the
    /// profiles meanwhile. Returns whether somebody arrives at this profile: the browser just opened, or the window
    /// before this one was another profile's.
    pub fn note_window_used(&self) -> bool {
        let is_first = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            !std::mem::replace(&mut state.was_window_used, true)
        };
        let arrives = self
            .profile_roots()
            .zip(active_profile())
            .is_some_and(|((config, data), active)| {
                let registry = ProfilesRegistry::load_or_init(&config, &data);
                registry.profiles.len() > 1
                    && (is_first
                        || registry
                            .last_used_open_profile()
                            .is_some_and(|last_used| last_used.id != active.id))
            });
        crate::profiles::note_used();
        self.refresh_profile_manager_state();
        if let Some(active) = active_profile() {
            self.take_picked_colour(&active.zendia_dir);
        }
        arrives
    }

    /// Before the first window: a profile that was just made starts in its own colour, without the onboarding, with the
    /// search engine of the profile it was made from, and with the offer to copy things from there.
    pub fn apply_new_profile_start(&self) {
        let Some(active) = active_profile() else {
            return;
        };
        let Some(from) = crate::profiles::made_from(&active.zendia_dir) else {
            return;
        };
        let Some((config, data)) = self.profile_roots() else {
            return;
        };
        let registry = ProfilesRegistry::load_or_init(&config, &data);
        let start = registry.find_by_id(&from).map(NewProfileStart::from_giver);
        let colour = registry.find_by_id(&active.id).map(|entry| entry.look().colour);
        let first_space = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.onboarding = crate::onboarding::OnboardingState::default_seen();
            state.model.spaces.first().map(|space| space.id)
        };
        if let (Some(colour), Some(space)) = (colour, first_space) {
            self.colour_space(space, colour);
        }
        let onboarding = crate::onboarding::OnboardingState::default_seen();
        // NB: Whoever saves this on its event isn't listening yet.
        let record = active.zendia_dir.join("onboarding.conf");
        if let Err(error) = crate::onboarding::save_profile_record_to(&record, &onboarding.to_profile_record()) {
            eprintln!("zendia: could not write {}: {error}", record.display());
        }
        self.bus.publish(Event::OnboardingChanged { state: onboarding });
        self.bus.publish(Event::ModelReplaced);
        if let Some(start) = &start {
            self.start_with_search_engine_of(&CopySource::new(&start.from_dir), &CopySource::new(&active.root_dir));
        }
        self.change_profiles(|state| state.new_start = start);
    }

    /// Colours a space as if somebody had picked the profile's colour for it there.
    fn colour_space(&self, space: SpaceId, colour: ProfileColour) {
        let mut appearance = self.model().space_appearance(space);
        appearance.set_colour(colour.rgb(), PROFILE_COLOUR_OPACITY);
        self.apply_space_appearance(space, appearance);
    }

    /// The spaces are the ones this browser goes on with, so a colour that was picked while it was closed can come.
    pub fn note_spaces_are_here(&self) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).has_its_spaces = true;
        if let Some(active) = active_profile() {
            self.take_picked_colour(&active.zendia_dir);
        }
    }

    /// Puts the space somebody is in into the colour that was picked for the profile, here or in another browser. The
    /// colour picked last is the one that shows, for the profile or for the space.
    fn take_picked_colour(&self, zendia_dir: &std::path::Path) {
        let space = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !state.has_its_spaces {
                return;
            }
            let model = &state.model;
            // A private window has a colour of its own.
            let here = model.active_space.filter(|_| !model.is_private_window());
            let shared = |id: &SpaceId| !model.space_owners.contains_key(id);
            here.or_else(|| model.spaces.iter().map(|space| space.id).find(shared))
        };
        if let Some(space) = space
            && let Some(colour) = crate::profiles::take_picked_colour(zendia_dir)
        {
            self.colour_space(space, colour);
        }
    }

    /// Makes the search engine of the profile `giver` the one of the new profile `own`. The onboarding asks for it, and a
    /// new profile doesn't show that. One that was chosen here already stays.
    fn start_with_search_engine_of(&self, giver: &CopySource, own: &CopySource) {
        let Some(engine) = giver.search_engine().filter(|_| own.search_engine().is_none()) else {
            return;
        };
        // Settings has to know an engine that somebody added, or it wouldn't be among those to choose from.
        let mut settings = self.model().settings;
        let added = crate::settings::load_browser_settings(&giver.file("settings.json"))
            .into_iter()
            .flat_map(|settings| settings.custom_search_engines)
            .find(|added| added.name == engine.name);
        if let Some(added) = added
            && !settings.custom_search_engines.iter().any(|own| own.name == added.name)
        {
            settings.custom_search_engines.push(added);
            // NB: Whoever saves these on their event isn't listening yet either.
            let file = own.file("settings.json");
            if let Err(error) = crate::settings::save_browser_settings(&file, &settings) {
                eprintln!("zendia: could not write {}: {error}", file.display());
            }
            self.apply_browser_settings(settings);
        }
        if let Err(error) = self.choose_search_engine(engine) {
            eprintln!("zendia: could not save the search engine: {error}");
        }
    }

    /// Some tab changed. Once a page is open in one, the profile is in use, and no longer new.
    pub fn note_tabs_of_new_profile(&self) {
        let is_first_page = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let model = &state.model;
            model.profile_manager.new_start.is_some()
                && model.tabs.iter().any(|tab| {
                    !tab.url.is_empty() && !tab.url.starts_with("about:") && !model.private_tabs.contains(&tab.id)
                })
        };
        if !is_first_page {
            return;
        }
        if let Some(active) = active_profile() {
            crate::profiles::note_no_longer_new(&active.zendia_dir);
        }
        self.change_profiles(|state| state.new_start = None);
    }

    pub(super) fn handle_profile_manager_open(&self) -> CommandResult {
        self.refresh_profile_manager_state();
        self.change_profiles(|state| state.last_error = None);
        self.request_view(ViewRequest::ProfileManagerOpen);
        Ok(())
    }

    pub(super) fn handle_profile_manager_close(&self) -> CommandResult {
        self.request_view(ViewRequest::ProfileManagerClose);
        Ok(())
    }

    pub(super) fn handle_profile_name_new(&self) -> CommandResult {
        self.refresh_profile_manager_state();
        self.change_profiles(|state| state.last_error = None);
        self.request_view(ViewRequest::ProfileNameNew);
        Ok(())
    }

    /// Changes the list of profiles on disk, and shows what came of it.
    fn change_registry<T>(
        &self,
        command: &str,
        change: impl FnOnce(&mut ProfilesRegistry, &std::path::Path, &std::path::Path) -> Result<T, String>,
    ) -> Result<T, CommandError> {
        let Some((config, data)) = self.profile_roots() else {
            return Err(CommandError::BackendUnavailable(
                "profile directory is unavailable".to_string(),
            ));
        };
        let result = ProfilesRegistry::update(&config, &data, |registry| change(registry, &config, &data));
        self.refresh_profile_manager_state();
        self.change_profiles(|state| state.last_error = result.as_ref().err().cloned());
        result.map_err(|message| CommandError::InvalidArgument {
            command: command.to_string(),
            message,
        })
    }

    pub(super) fn handle_profile_create(
        &self,
        name: &str,
        symbol: Option<ProfileSymbol>,
        colour: Option<ProfileColour>,
        directory: Option<String>,
    ) -> CommandResult {
        let from = active_profile().map(|active| active.id);
        let entry = self.change_registry("profiles.create", |registry, config, data| {
            if let Some(twin) = registry.named(name) {
                return Ok(twin.clone());
            }
            registry.create_profile(
                config,
                data,
                NewProfile {
                    name,
                    symbol,
                    colour,
                    directory: directory.map(PathBuf::from),
                    from: from.as_deref(),
                },
            )
        })?;
        self.request_profile_window(&entry);
        Ok(())
    }

    pub(super) fn handle_profile_edit(
        &self,
        profile_id: &str,
        name: Option<&str>,
        symbol: Option<ProfileSymbol>,
        colour: Option<ProfileColour>,
    ) -> CommandResult {
        let loose = active_profile()
            .filter(|active| active.id == profile_id)
            .and_then(|active| active.loose_entry());
        self.change_registry("profiles.edit", |registry, config, _| {
            if let Some(entry) = loose {
                return match name {
                    Some(_) => Err("It has the name of its folder.".to_string()),
                    None => crate::profiles::edit_loose_look(entry, symbol, colour),
                };
            }
            registry
                .edit_profile(config, profile_id, name, symbol, colour)
                .map(|_| ())
        })?;
        if let Some(active) = active_profile().filter(|active| active.id == profile_id) {
            self.take_picked_colour(&active.zendia_dir);
        }
        Ok(())
    }

    /// Deletes a profile, for which a browser that has it closes first (`Event::ProfileCloseRequested`).
    pub(super) fn handle_profile_delete(&self, profile_id: &str, delete_files: bool) -> CommandResult {
        let active_id = active_profile().map(|active| active.id);
        let entry = self.change_registry("profiles.delete", |registry, _, _| {
            match registry.reason_to_keep(profile_id, active_id.as_deref()) {
                Some(reason) => Err(reason),
                None => Ok(registry.find_by_id(profile_id).cloned()),
            }
        })?;
        match entry.filter(ProfileEntry::is_open) {
            Some(entry) => {
                self.change_profiles(|state| state.deleting = Some(entry.id.clone()));
                self.bus.publish(Event::ProfileCloseRequested {
                    zendia_dir: entry.zendia_dir(),
                    profile_id: entry.id,
                    delete_files,
                });
                Ok(())
            }
            None => self.finish_profile_delete(profile_id, delete_files),
        }
    }

    /// Deletes a profile that no browser has any more.
    pub fn finish_profile_delete(&self, profile_id: &str, delete_files: bool) -> CommandResult {
        let active_id = active_profile().map(|active| active.id);
        let result = self.change_registry("profiles.delete", |registry, config, _| {
            registry.delete_profile(config, profile_id, delete_files, active_id.as_deref())
        });
        self.change_profiles(|state| state.deleting = None);
        result
    }

    pub(super) fn handle_profile_set_default(&self, profile_id: &str) -> CommandResult {
        self.change_registry("profiles.set_default", |registry, config, _| {
            registry.set_default(config, profile_id)
        })
    }

    pub(super) fn handle_profile_set_ask_at_startup(&self, enabled: bool) -> CommandResult {
        self.change_registry("profiles.set_ask_at_startup", |registry, config, _| {
            registry.set_ask_at_startup(config, enabled)
        })
    }

    pub(super) fn handle_profile_launch(&self, profile_id: &str) -> CommandResult {
        let entry = self.change_registry("profiles.launch", |registry, _, _| {
            registry
                .find_by_id(profile_id)
                .cloned()
                .ok_or_else(|| format!("There is no profile `{profile_id}`."))
        })?;
        self.request_profile_window(&entry);
        Ok(())
    }

    fn request_profile_window(&self, entry: &ProfileEntry) {
        self.request_view(ViewRequest::ProfileLaunchRequested {
            profile_id: entry.id.clone(),
            root_dir: entry.path.to_string_lossy().into_owned(),
        });
    }

    /// Asks for something to be copied, off the UI thread (`Event::ProfileCopyRequested`).
    pub(super) fn handle_profile_copy(&self, item: ProfileItem) -> CommandResult {
        let mut starts = false;
        self.change_profiles(|state| {
            if let Some(offer) = state.new_start.as_mut().and_then(|start| start.offer_mut(item))
                && !matches!(offer.step, CopyStep::Copying | CopyStep::Copied(_))
            {
                offer.step = CopyStep::Copying;
                starts = true;
            }
        });
        if starts {
            self.bus.publish(Event::ProfileCopyRequested { item });
        }
        Ok(())
    }

    /// Copies `item` from the profile this new one was made from. This reads files, may wait for the keychain and
    /// installs extensions, so it isn't for the UI thread.
    pub fn run_profile_copy(&self, item: ProfileItem) {
        let from = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .model
                .profile_manager
                .new_start
                .as_ref()
                .map(|start| start.from_dir.clone())
        };
        let Some(from) = from else {
            return;
        };
        let source = CopySource::new(&from);
        let result = match item {
            ProfileItem::Settings => {
                self.copy_settings(&source);
                Ok(1)
            }
            ProfileItem::Extensions => self.copy_extensions(&source),
            ProfileItem::Bookmarks => Ok(self
                .apply_import_payload(ImportPayload {
                    bookmarks: source.bookmark_tree(),
                    ..ImportPayload::default()
                })
                .bookmarks_imported),
            ProfileItem::Passwords => source
                .passwords()
                .and_then(|logins| self.import_browser_logins(logins))
                .map(|(added, updated)| added + updated),
        };
        self.change_profiles(|state| {
            if let Some(offer) = state.new_start.as_mut().and_then(|start| start.offer_mut(item)) {
                offer.step = match result {
                    Ok(count) => CopyStep::Copied(count),
                    Err(why) => CopyStep::Failed(why),
                };
            }
        });
    }

    fn copy_extensions(&self, source: &CopySource) -> Result<usize, String> {
        let installer = self
            .extension_source
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or("Couldn’t be copied")?;
        let packages = source.extension_packages();
        let copied = packages
            .iter()
            .filter(|(id, path)| match installer.install_quietly(path) {
                Ok(_) => true,
                Err(error) => {
                    eprintln!("zendia: could not copy the extension {id}: {error}");
                    false
                }
            })
            .count();
        match copied {
            0 => Err("Couldn’t be copied".to_string()),
            some if some < packages.len() => Err(format!("{some} of {} copied", packages.len())),
            all => Ok(all),
        }
    }

    /// Takes over how the other browser looks and behaves. What it's signed in to and what it was used for stays there.
    fn copy_settings(&self, source: &CopySource) {
        let own = self.model();
        if let Some(mut settings) = crate::settings::load_browser_settings(&source.file("settings.json")) {
            settings.webchat_accounts = own.settings.webchat_accounts;
            settings.webchat_active_account_id = own.settings.webchat_active_account_id;
            settings.default_browser_check_count = own.settings.default_browser_check_count;
            settings.did_skip_default_browser_check_on_first_run =
                own.settings.did_skip_default_browser_check_on_first_run;
            self.apply_browser_settings(settings);
        }
        let keymap = ["zendia/zendia.json", "zendia.json"]
            .into_iter()
            .find_map(|name| std::fs::read_to_string(source.file(name)).ok());
        if let Some(keymap) = keymap {
            if let Some(path) = crate::settings::user_keymap_profile_paths().last() {
                let _ = std::fs::write(path, &keymap);
            }
            self.set_user_keymap_json(Some(keymap));
        }
        // NB: The vim settings come after the keymap, which they're read with.
        self.apply_vim_config_profile(crate::settings::load_vim_config_from(&source.file("vim.conf")));
        let shortcuts = crate::shortcuts::load_shortcut_overrides_from(&source.file("shortcuts.json"));
        self.apply_shortcut_overrides(shortcuts.clone());
        self.bus.publish(Event::ShortcutsChanged { overrides: shortcuts });
        self.apply_shell_layout_profile(crate::shell_layout::load_shell_layout_from(&source.file("layout.conf")));
        self.copy_download_settings(source);

        const ENGINE_SETTINGS: [&str; 14] = [
            "appearance",
            "autoplay",
            "browsingBehavior",
            "camera",
            "content",
            "contentBlockers",
            "dnsSettings",
            "geolocation",
            "globalPrivacyControl",
            "languages",
            "microphone",
            "notifications",
            "searchEngine",
            "tabs",
        ];
        let engine: serde_json::Map<_, _> = ENGINE_SETTINGS
            .into_iter()
            .filter_map(|name| Some((name.to_string(), source.engine_setting(name)?)))
            .collect();
        if let Some(tabs) = self.current_tab_source()
            && !engine.is_empty()
        {
            let _ = tabs.change_engine_settings(engine.into());
        }
    }

    fn copy_download_settings(&self, source: &CopySource) {
        let file = source.file("downloads/download-prefs.json");
        if !file.is_file() {
            return;
        }
        let Ok(mut prefs) = crate::download_prefs::load_download_prefs(&file) else {
            return;
        };
        let own = self.model().download_prefs;
        // NB: These are logins, whose passwords are in the other profile's keychain.
        prefs.site_logins = own.site_logins;
        prefs.accounts = own.accounts;
        prefs.next_id = prefs.next_id.max(own.next_id);
        let path = crate::download_prefs::download_prefs_profile_path();
        if let Some(path) = &path
            && let Err(error) = crate::download_prefs::save_download_prefs(path, &prefs)
        {
            eprintln!("zendia: failed to save download-prefs.json: {error}");
        }
        self.apply_download_prefs(path, prefs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Command;
    use crate::events::Subscription;

    fn core_with_roots(tag: &str) -> (StubBackend, PathBuf) {
        let base = std::env::temp_dir().join(format!(
            "zendia-stub-profiles-{tag}-{}-{}",
            std::process::id(),
            crate::profiles::generate_salt()
        ));
        let core = StubBackend::new();
        core.set_profile_registry_roots(base.join("cfg"), base.join("data"));
        (core, base)
    }

    fn create(name: &str) -> Command {
        Command::ProfileCreate {
            name: name.to_string(),
            symbol: None,
            colour: None,
            directory: None,
        }
    }

    fn launches(events: &Subscription) -> Vec<String> {
        std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event {
                Event::ViewRequested {
                    request: ViewRequest::ProfileLaunchRequested { profile_id, .. },
                    ..
                } => Some(profile_id),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn making_a_profile_opens_it_and_a_name_that_is_taken_opens_its_profile() {
        let (core, base) = core_with_roots("make");
        core.invoke(Command::ProfileManagerOpen).unwrap();
        assert!(!core.model().profile_manager.are_several());
        let mark_shows = |core: &StubBackend| {
            let items = core.model().toolbar_items_here();
            items
                .iter()
                .any(|item| item.id.as_str() == crate::profiles::MARK_ITEM_ID && item.visible)
        };
        assert!(!mark_shows(&core));
        assert_eq!(
            core.model().profile_manager.suggested_names(),
            ["Work", "School", "Family"]
        );

        let events = core.subscribe();
        core.invoke(create("Work")).unwrap();
        let profiles = core.model().profile_manager;
        assert!(profiles.are_several());
        assert!(mark_shows(&core));
        let work = profiles.named("work").unwrap().clone();
        assert_eq!(launches(&events), [work.id.clone()]);
        assert!(!work.is_default);
        assert!(!profiles.ask_at_startup);
        assert_eq!(profiles.suggested_names(), ["School", "Family", "Testing"]);

        core.invoke(create(" WORK ")).unwrap();
        assert_eq!(core.model().profile_manager.profiles.len(), 2);
        assert_eq!(launches(&events), [work.id]);

        core.invoke(create("")).unwrap();
        assert_eq!(core.model().profile_manager.profiles[2].name, "Profile 3");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_profile_is_changed_made_the_default_and_deleted() {
        let (core, base) = core_with_roots("change");
        core.invoke(create("Work")).unwrap();
        let work = core.model().profile_manager.profiles[1].id.clone();
        core.invoke(Command::ProfileEdit {
            profile_id: work.clone(),
            name: Some("Office".to_string()),
            symbol: Some(ProfileSymbol::Coin),
            colour: None,
        })
        .unwrap();
        let office = core.model().profile_manager.profiles[1].clone();
        assert_eq!(
            (office.name.as_str(), office.look.symbol),
            ("Office", ProfileSymbol::Coin)
        );

        let taken = Command::ProfileEdit {
            profile_id: work.clone(),
            name: Some("personal".to_string()),
            symbol: None,
            colour: None,
        };
        assert!(core.invoke(taken).is_err());
        assert_eq!(
            core.model().profile_manager.last_error.as_deref(),
            Some("You already have Personal.")
        );

        core.invoke(Command::ProfileSetDefault {
            profile_id: work.clone(),
        })
        .unwrap();
        core.invoke(Command::ProfileSetAskAtStartup { enabled: true }).unwrap();
        let profiles = core.model().profile_manager;
        assert_eq!(profiles.default_profile().unwrap().id, work);
        assert!(profiles.ask_at_startup);
        assert_eq!(profiles.last_error, None);

        core.invoke(Command::ProfileDelete {
            profile_id: work,
            delete_files: true,
        })
        .unwrap();
        let profiles = core.model().profile_manager;
        assert_eq!(profiles.profiles.len(), 1);
        assert!(profiles.profiles[0].is_default);
        assert!(!profiles.ask_at_startup);
        assert!(
            core.invoke(Command::ProfileDelete {
                profile_id: profiles.profiles[0].id.clone(),
                delete_files: true,
            })
            .is_err()
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn an_open_profile_closes_before_it_is_deleted() {
        let (core, base) = core_with_roots("open");
        core.invoke(create("Work")).unwrap();
        let work = core.model().profile_manager.profiles[1].clone();
        let runtime = PathBuf::from(&work.path).join("runtime");
        std::fs::create_dir_all(&runtime).unwrap();
        std::fs::write(runtime.join("Hub.pid"), std::process::id().to_string()).unwrap();

        let events = core.subscribe();
        core.invoke(Command::ProfileDelete {
            profile_id: work.id.clone(),
            delete_files: true,
        })
        .unwrap();
        assert_eq!(core.model().profile_manager.deleting.as_deref(), Some(work.id.as_str()));
        let asked = std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| matches!(event, Event::ProfileCloseRequested { profile_id, .. } if profile_id == work.id));
        assert!(asked);
        assert_eq!(core.model().profile_manager.profiles.len(), 2);

        std::fs::remove_dir_all(&runtime).unwrap();
        core.finish_profile_delete(&work.id, true).unwrap();
        assert_eq!(core.model().profile_manager.deleting, None);
        assert_eq!(core.model().profile_manager.profiles.len(), 1);
        assert!(!PathBuf::from(&work.path).exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The colour used to be so pale that the window looked like any other's.
    #[test]
    fn a_new_profile_starts_in_a_colour_that_shows() {
        let (core, base) = core_with_roots("colour");
        let space = core.model().spaces[0].id;
        for colour in ProfileColour::ALL {
            core.colour_space(space, colour);
            let model = core.model();
            let look = model.space_appearance(space);
            assert_eq!(look.dots[0].rgb, colour.rgb());
            for is_dark in [false, true] {
                let (r, g, b) = crate::space_appearance::compute_gradient(&look, is_dark).stops[0];
                let spread = r.max(g).max(b) - r.min(g).min(b);
                assert!(spread >= 50, "{colour:?} is almost grey: {r}, {g}, {b}");
            }
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_colour_picked_last_is_the_windows() {
        let (core, base) = core_with_roots("picked");
        core.invoke(create("Work")).unwrap();
        let registry = ProfilesRegistry::load_or_init(&base.join("cfg"), &base.join("data"));
        let work = registry.named("Work").unwrap();
        let pick = |colour| Command::ProfileEdit {
            profile_id: work.id.clone(),
            name: None,
            symbol: None,
            colour: Some(colour),
        };
        let space = core.model().active_space.unwrap();
        let shown = || core.model().space_appearance(space).dots.first().map(|dot| dot.rgb);

        core.invoke(pick(ProfileColour::Violet)).unwrap();
        core.take_picked_colour(&work.zendia_dir());
        assert_eq!(shown(), None, "the last session would take its place");
        core.note_spaces_are_here();
        core.take_picked_colour(&work.zendia_dir());
        assert_eq!(shown(), Some(ProfileColour::Violet.rgb()));

        let mut green = core.model().space_appearance(space);
        green.set_colour((40, 200, 90), 0.5);
        core.apply_space_appearance(space, green);
        core.take_picked_colour(&work.zendia_dir());
        assert_eq!(shown(), Some((40, 200, 90)), "a colour is taken once");

        // The same one again is a pick as well.
        core.invoke(pick(ProfileColour::Violet)).unwrap();
        core.take_picked_colour(&work.zendia_dir());
        assert_eq!(shown(), Some(ProfileColour::Violet.rgb()));

        let others = core.model().spaces.iter().filter(|other| other.id != space).count();
        let coloured = core.model().space_appearances.len();
        assert_eq!((others, coloured), (1, 1), "only this space");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_new_profile_searches_with_what_the_one_it_was_made_from_does() {
        let (core, base) = core_with_roots("search");
        let folder = |name: &str, search: &str| {
            let root = base.join(name);
            std::fs::create_dir_all(root.join("zendia")).unwrap();
            let engine = root
                .join("engine/config/Ladybird/Profiles")
                .join(crate::profiles::hub_profile_id(&root));
            std::fs::create_dir_all(&engine).unwrap();
            std::fs::write(engine.join("Settings.json"), format!(r#"{{"searchEngine":{search}}}"#)).unwrap();
            CopySource::new(&root)
        };
        let none = folder("none", r#"{"engine":null,"suggestions":false}"#);
        let kagi = folder("kagi", r#"{"engine":"Kagi"}"#);
        let docs = folder(
            "docs",
            r#"{"engine":"Docs","custom":[{"name":"Docs","url":"https://docs.example/?q=%s"}]}"#,
        );
        let mut settings = crate::settings::BrowserSettings {
            home_page: "https://example.com/".to_string(),
            ..Default::default()
        };
        settings.custom_search_engines = ["Docs", "Other"]
            .map(|name| crate::search_engines::CustomSearchEngine {
                name: name.to_string(),
                search_url: "https://docs.example/?q=%s".to_string(),
                keyword: name.to_lowercase(),
            })
            .to_vec();
        crate::settings::save_browser_settings(&docs.file("settings.json"), &settings).unwrap();

        let searches_with = || core.model().search_engine.name;
        core.start_with_search_engine_of(&none, &none);
        assert_eq!(searches_with(), "Google", "nobody chose one yet");
        core.start_with_search_engine_of(&kagi, &none);
        assert_eq!(searches_with(), "Kagi");
        core.start_with_search_engine_of(&docs, &kagi);
        assert_eq!(searches_with(), "Kagi", "the one that was chosen here stays");

        core.start_with_search_engine_of(&docs, &none);
        let model = core.model();
        assert_eq!(model.search_engine.search_url, "https://docs.example/?q=%s");
        let added = |settings: &crate::settings::BrowserSettings| {
            let names = settings.custom_search_engines.iter().map(|engine| engine.name.clone());
            names.collect::<Vec<_>>()
        };
        assert_eq!(
            added(&model.settings),
            ["Docs"],
            "only the one it searches with comes along"
        );
        let saved = crate::settings::load_browser_settings(&none.file("settings.json")).unwrap();
        assert_eq!(added(&saved), ["Docs"]);
        assert_ne!(saved.home_page, "https://example.com/");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_new_profile_copies_what_it_is_asked_to_and_nothing_else() {
        use crate::passwords::{Logins, LoginsKey};
        let (core, base) = core_with_roots("copy");
        core.refresh_profile_manager_state();
        let giver = PathBuf::from(&core.model().profile_manager.profiles[0].path);
        let files = giver.join("zendia");
        let mut settings = crate::settings::BrowserSettings {
            home_page: "https://example.com/".to_string(),
            ..Default::default()
        };
        settings.webchat_active_account_id = "somebody".to_string();
        crate::settings::save_browser_settings(&files.join("settings.json"), &settings).unwrap();
        std::fs::write(files.join("vim.conf"), "vim_enabled=true\n").unwrap();
        std::fs::write(
            files.join("bookmarks.json"),
            r#"{"version":1,"folders":[{"id":9,"title":"Trips","parent":1}],"bookmarks":[
                {"id":1,"url":"https://a.example/","title":"A","folder_id":9,"spaces":[4]},
                {"id":2,"url":"https://b.example/","title":"B","folder_id":3}]}"#,
        )
        .unwrap();
        let key = LoginsKey::generate().unwrap();
        let mut logins = Logins::default();
        logins.logins.push(super::super::passwords::new_login(
            "https://a.example".to_string(),
            "zoe".to_string(),
            "secret".to_string(),
            5,
        ));
        logins.save(&files.join("logins.json"), &key).unwrap();
        std::fs::create_dir_all(files.join("downloads")).unwrap();
        std::fs::write(
            files.join("downloads").join("secrets.json"),
            format!(r#"{{"{}":"{}"}}"#, crate::passwords::LOGINS_KEY, key.to_base64()),
        )
        .unwrap();

        let entry = ProfilesRegistry::load_or_init(&base.join("cfg"), &base.join("data")).profiles[0].clone();
        core.change_profiles(|state| state.new_start = Some(NewProfileStart::from_giver(&entry)));
        let offered = |core: &StubBackend| {
            let start = core.model().profile_manager.new_start.unwrap();
            let texts = start.offers.iter().map(|offer| offer.state_text(start.with_vim));
            texts.collect::<Vec<_>>()
        };
        assert_eq!(offered(&core), ["With Vim mode", "2 to copy", "1 to copy"]);
        assert!(!core.model().vim_mode_enabled);

        core.invoke(Command::ProfileCopy {
            item: ProfileItem::Settings,
        })
        .unwrap();
        assert_eq!(offered(&core)[0], "Copying");
        core.run_profile_copy(ProfileItem::Settings);
        assert!(core.model().vim_mode_enabled);
        assert_eq!(core.model().settings.home_page, "https://example.com/");
        assert_ne!(core.model().settings.webchat_active_account_id, "somebody");

        core.run_profile_copy(ProfileItem::Bookmarks);
        let model = core.model();
        let trip = model.bookmarks.iter().find(|b| b.url == "https://a.example/").unwrap();
        assert_eq!(trip.folder.as_deref(), Some("Trips"));
        assert!(trip.spaces.is_empty());

        // SAFETY: No other test reads this variable.
        unsafe { std::env::set_var("ZENDIA_SECRETS_FILE_ONLY", "1") };
        core.run_profile_copy(ProfileItem::Passwords);
        assert_eq!(offered(&core), ["Copied", "2 copied", "1 copied"]);
        let _ = std::fs::remove_dir_all(&base);
    }
}
