/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Liquid Glass Profile Picker (startup `-P` / `--ProfileManager` / multi-profile selection) and in-browser
//! Profile Manager (`about:profiles`, Settings → General → Manage Profiles…).

use crate::ui::core_view::use_core;
use crate::ui::kit::Pressable;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::text_field::TextField;
use crate::ui::kit::use_interactive_feedback;
use crate::ui::kit::{
    Icon, IconButton, IconSize, KitCheckbox, KitTooltip, Pill, PopupPresence, surface_glass, use_provide_text_focus,
};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ResolvedScheme, ResolvedTheme, Rgba, ThemeRole, use_provide_theme_state, use_theme};
use freya::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::ThemeSettings;
use zendia_browser_core::profiles::{
    ProfileEntry, ProfileManagerState, ProfileSummary, ProfilesRegistry, validate_profile_summary_name,
};
use zendia_module_api::ui::UiTone;

const PICKER_CARD_WIDTH: f32 = 560.0;

/// Whether [`ProfilePickerCard`] is shown before launch (`-P` / multi-profile startup) or inside the running browser
/// (`about:profiles` / Settings → General).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfilePickerMode {
    StartupPicker,
    InBrowserManager,
}

/// Active sub-panel inside [`ProfilePickerCard`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ProfileDialogSubmode {
    #[default]
    List,
    Create,
    Rename {
        profile_id: String,
        original_name: String,
    },
    DeleteConfirm {
        profile_id: String,
        name: String,
        path: String,
    },
}

/// Actions emitted by [`ProfilePickerCard`] so the same Liquid Glass UI powers the standalone startup window, the
/// in-browser overlay, and `zendia-gallery`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileCardAction {
    Start { profile_id: String, start_with_last: bool },
    Launch { profile_id: String },
    Create { name: String, directory: Option<String> },
    Rename { profile_id: String, name: String },
    Delete { profile_id: String, delete_files: bool },
    SetDefault { profile_id: String },
    SetStartWithLast { enabled: bool },
    Close,
}

// =====================================================================================================================
// Window-root in-browser overlay (`about:profiles` / `profiles.open`)
// =====================================================================================================================

/// Window-root overlay rendering [`ProfilePickerCard`] in [`ProfilePickerMode::InBrowserManager`] when
/// `model.profile_manager.open` is true in the focused browser window.
#[derive(Clone, PartialEq)]
pub struct ProfileManagerOverlay;

impl Component for ProfileManagerOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let (state, focused) = {
            let model = core.model().read();
            (model.profile_manager.clone(), model.focused_window())
        };
        let is_open = state.open && core.window_id().is_none_or(|window| focused == Some(window));

        let scrim_bg = match theme.scheme {
            ResolvedScheme::Dark => Rgba::from_rgb_alpha(0, 0, 0, 0.36).to_color(),
            ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.16).to_color(),
        };

        let esc_core = core.clone();
        let scrim_core = core.clone();
        let act_core = core.clone();

        PopupPresence::centered(is_open)
            .backdrop_color(scrim_bg)
            .on_escape(move |_| {
                esc_core.invoke_or_log(Command::ProfileManagerClose);
            })
            .on_backdrop_mouse_down(move |_| {
                scrim_core.invoke_or_log(Command::ProfileManagerClose);
            })
            .child(
                ProfilePickerCard::new(state, ProfilePickerMode::InBrowserManager)
                    .on_action(move |action| match action {
                        ProfileCardAction::Create { name, directory } => {
                            act_core.invoke_or_log(Command::ProfileCreate { name, directory });
                        }
                        ProfileCardAction::Rename { profile_id, name } => {
                            act_core.invoke_or_log(Command::ProfileRename { profile_id, name });
                        }
                        ProfileCardAction::Delete {
                            profile_id,
                            delete_files,
                        } => {
                            act_core.invoke_or_log(Command::ProfileDelete {
                                profile_id,
                                delete_files,
                            });
                        }
                        ProfileCardAction::SetDefault { profile_id } => {
                            act_core.invoke_or_log(Command::ProfileSetDefault { profile_id });
                        }
                        ProfileCardAction::SetStartWithLast { enabled } => {
                            act_core.invoke_or_log(Command::ProfileSetStartWithLast { enabled });
                        }
                        ProfileCardAction::Launch { profile_id } | ProfileCardAction::Start { profile_id, .. } => {
                            act_core.invoke_or_log(Command::ProfileLaunch { profile_id });
                        }
                        ProfileCardAction::Close => {
                            act_core.invoke_or_log(Command::ProfileManagerClose);
                        }
                    })
                    .key("profile-manager-overlay-card"),
            )
    }
}

// =====================================================================================================================
// Standalone startup Profile Picker OS window (`-P` / `--ProfileManager` / 2+ profiles)
// =====================================================================================================================

/// Runs the standalone Liquid Glass Profile Picker before connecting to the Hub.
///
/// Returns `Some(ProfileEntry)` when the user clicks **Start Zendia** (or presses Enter), or `None` when the user
/// clicks **Exit** or closes the window.
pub fn run_startup_profile_picker(config_root: PathBuf, data_root: PathBuf) -> Option<ProfileEntry> {
    let chosen: Arc<Mutex<Option<ProfileEntry>>> = Arc::new(Mutex::new(None));
    let chosen_app = Arc::clone(&chosen);

    let window = crate::ui::identity::window_config(StartupProfilePickerApp {
        config_root,
        data_root,
        chosen: chosen_app,
    })
    .with_title("Zendia — Choose User Profile")
    .with_size(608.0, 520.0)
    .with_resizable(false)
    .with_transparency(false)
    .with_background(Color::from_rgb(0x1e, 0x20, 0x30))
    .with_on_close(|_, _| CloseDecision::Close);

    launch(LaunchConfig::new().with_window(window));

    chosen.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

struct StartupProfilePickerApp {
    config_root: PathBuf,
    data_root: PathBuf,
    chosen: Arc<Mutex<Option<ProfileEntry>>>,
}

impl App for StartupProfilePickerApp {
    fn render(&self) -> impl IntoElement {
        let preferred = Platform::get().current_window().preferred_theme;
        let theme = use_state(|| {
            let system_is_dark = matches!(*preferred.peek(), PreferredTheme::Dark);
            ResolvedTheme::resolve(&ThemeSettings::default(), system_is_dark)
        });
        use_provide_theme_state(theme);
        let resolved_theme = theme.read().clone();
        crate::ui::liquid_glass::use_provide_glass_tokens(if resolved_theme.scheme.is_dark() {
            crate::ui::liquid_glass::GlassTokens::DARK
        } else {
            crate::ui::liquid_glass::GlassTokens::LIGHT
        });
        let _text_focus = use_provide_text_focus();

        let cfg = self.config_root.clone();
        let data = self.data_root.clone();
        let chosen = Arc::clone(&self.chosen);

        let mut manager_state = use_state(move || load_registry_state(&cfg, &data, None));

        let cfg_act = self.config_root.clone();
        let data_act = self.data_root.clone();

        let state_snapshot = manager_state.read().clone();
        let window_bg = resolved_theme.color(ThemeRole::Surface);
        let glow_a = resolved_theme
            .rgba(ThemeRole::Accent)
            .with_alpha(if resolved_theme.scheme.is_dark() { 0.14 } else { 0.12 })
            .to_color();
        let glow_b = resolved_theme
            .palette
            .purple
            .with_alpha(if resolved_theme.scheme.is_dark() { 0.14 } else { 0.10 })
            .to_color();

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .background(window_bg)
            .child(
                rect()
                    .position(Position::new_absolute().left(-80.0).top(-80.0))
                    .width(Size::px(320.0))
                    .height(Size::px(320.0))
                    .corner_radius(CornerRadius::new_all(160.0))
                    .background(glow_a),
            )
            .child(
                rect()
                    .position(Position::new_absolute().right(-70.0).bottom(-90.0))
                    .width(Size::px(340.0))
                    .height(Size::px(340.0))
                    .corner_radius(CornerRadius::new_all(170.0))
                    .background(glow_b),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .padding(Gaps::new(20.0, 20.0, 20.0, 20.0))
                    .main_align(Alignment::center())
                    .cross_align(Alignment::center())
                    .child(
                        ProfilePickerCard::new(state_snapshot, ProfilePickerMode::StartupPicker)
                            .on_action(move |action| {
                                let mut reg = ProfilesRegistry::load_or_init(&cfg_act, &data_act);
                                match action {
                                    ProfileCardAction::Start {
                                        profile_id,
                                        start_with_last,
                                    } => {
                                        let _ = reg.set_start_with_last_profile(&cfg_act, start_with_last);
                                        let _ = reg.set_default(&cfg_act, &profile_id);
                                        if let Some(entry) = reg.find_by_id(&profile_id).cloned() {
                                            *chosen.lock().unwrap_or_else(|e| e.into_inner()) = Some(entry);
                                            Platform::get().exit();
                                        } else {
                                            manager_state.set(load_registry_state(
                                                &cfg_act,
                                                &data_act,
                                                Some("The selected profile could not be found.".to_string()),
                                            ));
                                        }
                                    }
                                    ProfileCardAction::Create { name, directory } => {
                                        let dir = directory.filter(|d| !d.trim().is_empty()).map(PathBuf::from);
                                        let err = reg.create_profile(&cfg_act, &data_act, &name, dir).err();
                                        manager_state.set(load_registry_state(&cfg_act, &data_act, err));
                                    }
                                    ProfileCardAction::Rename { profile_id, name } => {
                                        let err = reg.rename_profile(&cfg_act, &profile_id, &name).err();
                                        manager_state.set(load_registry_state(&cfg_act, &data_act, err));
                                    }
                                    ProfileCardAction::Delete {
                                        profile_id,
                                        delete_files,
                                    } => {
                                        let err = reg.delete_profile(&cfg_act, &profile_id, delete_files, None).err();
                                        manager_state.set(load_registry_state(&cfg_act, &data_act, err));
                                    }
                                    ProfileCardAction::SetDefault { profile_id } => {
                                        let err = reg.set_default(&cfg_act, &profile_id).err();
                                        manager_state.set(load_registry_state(&cfg_act, &data_act, err));
                                    }
                                    ProfileCardAction::SetStartWithLast { enabled } => {
                                        let err = reg.set_start_with_last_profile(&cfg_act, enabled).err();
                                        manager_state.set(load_registry_state(&cfg_act, &data_act, err));
                                    }
                                    ProfileCardAction::Launch { profile_id } => {
                                        if let Some(entry) = reg.find_by_id(&profile_id).cloned() {
                                            *chosen.lock().unwrap_or_else(|e| e.into_inner()) = Some(entry);
                                            Platform::get().exit();
                                        }
                                    }
                                    ProfileCardAction::Close => {
                                        *chosen.lock().unwrap_or_else(|e| e.into_inner()) = None;
                                        Platform::get().exit();
                                    }
                                }
                            })
                            .key("startup-profile-picker-card"),
                    ),
            )
    }
}

fn load_registry_state(cfg: &Path, data: &Path, error: Option<String>) -> ProfileManagerState {
    let reg = ProfilesRegistry::load_or_init(cfg, data);
    let profiles = reg
        .profiles
        .iter()
        .map(|entry| ProfileSummary::from_entry(entry, None))
        .collect();
    ProfileManagerState {
        open: true,
        active_profile_id: None,
        active_profile_name: String::new(),
        active_profile_dir: String::new(),
        temporary: false,
        start_with_last_profile: reg.start_with_last_profile,
        profiles,
        last_error: error,
    }
}

// =====================================================================================================================
// Reusable Liquid Glass Profile Picker / Manager Card
// =====================================================================================================================

/// Liquid Glass Profile Picker and Manager card used in the startup picker window, the in-browser `about:profiles`
/// overlay, and `zendia-gallery`.
#[derive(Clone, PartialEq)]
pub struct ProfilePickerCard {
    pub state: ProfileManagerState,
    pub mode: ProfilePickerMode,
    pub initial_submode: ProfileDialogSubmode,
    pub on_action: Option<EventHandler<ProfileCardAction>>,
    pub key: DiffKey,
}

impl KeyExt for ProfilePickerCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl ProfilePickerCard {
    pub fn new(state: ProfileManagerState, mode: ProfilePickerMode) -> Self {
        Self {
            state,
            mode,
            initial_submode: ProfileDialogSubmode::List,
            on_action: None,
            key: DiffKey::None,
        }
    }

    pub fn initial_submode(mut self, submode: ProfileDialogSubmode) -> Self {
        self.initial_submode = submode;
        self
    }

    pub fn on_action(mut self, handler: impl Into<EventHandler<ProfileCardAction>>) -> Self {
        self.on_action = Some(handler.into());
        self
    }
}

impl Component for ProfilePickerCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let is_dark = theme.scheme == ResolvedScheme::Dark;

        // Unconditional hooks at top of render.
        let initial_selected = self
            .state
            .profiles
            .iter()
            .find(|p| p.is_default || p.is_active)
            .or_else(|| self.state.profiles.first())
            .map(|p| p.id.clone());

        let mut selected_id = use_state(move || initial_selected);
        let init_submode = self.initial_submode.clone();
        let mut submode = use_state(move || init_submode);
        let init_name = match &self.initial_submode {
            ProfileDialogSubmode::Create => String::new(),
            ProfileDialogSubmode::Rename { original_name, .. } => original_name.clone(),
            _ => String::new(),
        };
        let mut name_input = use_state(move || init_name);
        let mut custom_dir_input = use_state(String::new);
        let mut local_error = use_state(|| None::<String>);

        // Keep selection valid if the list changes (e.g. after delete or create).
        let current_selected_id = {
            let cur = selected_id.read().clone();
            if cur
                .as_deref()
                .is_some_and(|id| self.state.profiles.iter().any(|p| p.id == id))
            {
                cur
            } else {
                let fallback = self
                    .state
                    .profiles
                    .iter()
                    .find(|p| p.is_default || p.is_active)
                    .or_else(|| self.state.profiles.first())
                    .map(|p| p.id.clone());
                if *selected_id.peek() != fallback {
                    selected_id.set(fallback.clone());
                }
                fallback
            }
        };

        let selected_profile = current_selected_id
            .as_deref()
            .and_then(|id| self.state.profiles.iter().find(|p| p.id == id))
            .cloned();

        let title_fg = theme.color(ThemeRole::Text);
        let muted_fg = theme.color(ThemeRole::TextMuted);
        let accent = theme.color(ThemeRole::Accent);
        let divider_bg = if is_dark {
            Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color()
        } else {
            Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color()
        };
        let well_bg = if is_dark {
            Rgba::from_rgb_alpha(255, 255, 255, 0.05).to_color()
        } else {
            Rgba::from_rgb_alpha(0, 0, 0, 0.035).to_color()
        };
        let well_border = if is_dark {
            Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color()
        } else {
            Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color()
        };
        let err_fg = if is_dark {
            Color::from_rgb(252, 165, 165)
        } else {
            Color::from_rgb(185, 28, 28)
        };
        let err_bg = if is_dark {
            Rgba::from_rgb_alpha(239, 68, 68, 0.14).to_color()
        } else {
            Rgba::from_rgb_alpha(220, 38, 38, 0.08).to_color()
        };

        let mode = self.mode;
        let on_action = self.on_action.clone();
        let start_with_last = self.state.start_with_last_profile;

        let heading_title = match mode {
            ProfilePickerMode::StartupPicker => "Zendia — Choose User Profile",
            ProfilePickerMode::InBrowserManager => "Profiles",
        };
        let heading_subtitle = match mode {
            ProfilePickerMode::StartupPicker => {
                "Zendia stores information about your settings, preferences, and other user items in your user profile."
            }
            ProfilePickerMode::InBrowserManager => {
                "Each profile keeps its own tabs, spaces, bookmarks, history, passwords, and settings."
            }
        };

        let on_close_header = on_action.clone();
        let header = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::start())
            .spacing(12.0)
            .child(
                rect()
                    .width(Size::px(36.0))
                    .height(Size::px(36.0))
                    .corner_radius(CornerRadius::new_all(10.0))
                    .background(theme.rgba(ThemeRole::Accent).with_alpha(0.16).to_color())
                    .center()
                    .child(Icon::new("account").size(IconSize::Large).color(accent)),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(3.0)
                    .child(
                        label()
                            .text(heading_title)
                            .font_size(16.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(title_fg),
                    )
                    .child(label().text(heading_subtitle).font_size(12.0).color(muted_fg)),
            )
            .maybe_child((mode == ProfilePickerMode::InBrowserManager).then(|| {
                IconButton::new("close", "Close")
                    .tooltip("Close")
                    .on_press(move |_| {
                        if let Some(cb) = &on_close_header {
                            cb.call(ProfileCardAction::Close);
                        }
                    })
                    .key("profile-mgr-close-icon")
            }));

        let current_submode = submode.read().clone();
        let active_error = local_error.read().clone().or_else(|| self.state.last_error.clone());

        let body: Element = match current_submode {
            ProfileDialogSubmode::List => {
                let can_rename = selected_profile.is_some();
                let can_delete = selected_profile.as_ref().is_some_and(|p| !p.is_active && !p.in_use)
                    && self.state.profiles.len() > 1;
                let delete_disabled_hint = if self.state.profiles.len() <= 1 {
                    Some("At least one profile must remain.")
                } else if selected_profile.as_ref().is_some_and(|p| p.is_active || p.in_use) {
                    Some("Cannot delete a profile while it is in use.")
                } else {
                    None
                };

                let sel_for_rename = selected_profile.clone();
                let sel_for_delete = selected_profile.clone();
                let sel_for_default = selected_profile.clone();
                let act_default = on_action.clone();

                let mut action_bar = rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(ProfileButton {
                        label: "Create Profile…".to_string(),
                        icon: Some("add".to_string()),
                        tone: ProfileButtonTone::Secondary,
                        enabled: true,
                        on_press: EventHandler::new(move |_| {
                            local_error.set(None);
                            name_input.set(String::new());
                            custom_dir_input.set(String::new());
                            submode.set(ProfileDialogSubmode::Create);
                        }),
                        key: DiffKey::from(&"profile-create-btn"),
                    })
                    .child(ProfileButton {
                        label: "Rename Profile…".to_string(),
                        icon: Some("edit".to_string()),
                        tone: ProfileButtonTone::Secondary,
                        enabled: can_rename,
                        on_press: EventHandler::new(move |_| {
                            if let Some(sel) = &sel_for_rename {
                                local_error.set(None);
                                name_input.set(sel.name.clone());
                                submode.set(ProfileDialogSubmode::Rename {
                                    profile_id: sel.id.clone(),
                                    original_name: sel.name.clone(),
                                });
                            }
                        }),
                        key: DiffKey::from(&"profile-rename-btn"),
                    });

                let delete_btn = ProfileButton {
                    label: "Delete Profile…".to_string(),
                    icon: Some("delete".to_string()),
                    tone: ProfileButtonTone::Secondary,
                    enabled: can_delete,
                    on_press: EventHandler::new(move |_| {
                        if let Some(sel) = &sel_for_delete {
                            local_error.set(None);
                            submode.set(ProfileDialogSubmode::DeleteConfirm {
                                profile_id: sel.id.clone(),
                                name: sel.name.clone(),
                                path: sel.path.clone(),
                            });
                        }
                    }),
                    key: DiffKey::from(&"profile-delete-btn"),
                };
                if let Some(hint) = delete_disabled_hint {
                    action_bar = action_bar.child(KitTooltip::new(hint).child(delete_btn));
                } else {
                    action_bar = action_bar.child(delete_btn);
                }

                if mode == ProfilePickerMode::InBrowserManager
                    && let Some(sel) = sel_for_default
                    && !sel.is_default
                {
                    let pid = sel.id.clone();
                    action_bar = action_bar.child(ProfileButton {
                        label: "Set as Default".to_string(),
                        icon: Some("check".to_string()),
                        tone: ProfileButtonTone::Secondary,
                        enabled: true,
                        on_press: EventHandler::new(move |_| {
                            if let Some(cb) = &act_default {
                                cb.call(ProfileCardAction::SetDefault {
                                    profile_id: pid.clone(),
                                });
                            }
                        }),
                        key: DiffKey::from(&"profile-set-default-btn"),
                    });
                }

                let rows: Vec<Element> = self
                    .state
                    .profiles
                    .iter()
                    .map(|profile| {
                        let pid = profile.id.clone();
                        let pid_select = pid.clone();
                        let pid_launch = pid.clone();
                        let is_selected = current_selected_id.as_deref() == Some(profile.id.as_str());
                        let on_act_row = on_action.clone();
                        ProfileListRow {
                            profile: profile.clone(),
                            selected: is_selected,
                            mode,
                            on_select: EventHandler::new(move |_| {
                                local_error.set(None);
                                selected_id.set(Some(pid_select.clone()));
                            }),
                            on_launch: EventHandler::new(move |_| {
                                if let Some(cb) = &on_act_row {
                                    match mode {
                                        ProfilePickerMode::StartupPicker => cb.call(ProfileCardAction::Start {
                                            profile_id: pid_launch.clone(),
                                            start_with_last,
                                        }),
                                        ProfilePickerMode::InBrowserManager => cb.call(ProfileCardAction::Launch {
                                            profile_id: pid_launch.clone(),
                                        }),
                                    }
                                }
                            }),
                            key: DiffKey::from(&format!("profile-row-{}", profile.id)),
                        }
                        .into_element()
                    })
                    .collect();

                let list_box = rect()
                    .width(Size::fill())
                    .height(Size::px(208.0))
                    .padding(Gaps::new(6.0, 6.0, 6.0, 6.0))
                    .corner_radius(CornerRadius::new_all(12.0))
                    .background(well_bg)
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(well_border),
                    )
                    .child(
                        ScrollView::new()
                            .width(Size::fill())
                            .height(Size::fill())
                            .show_scrollbar(true)
                            .child(rect().width(Size::fill()).spacing(4.0).children(rows)),
                    );

                let act_checkbox = on_action.clone();
                let startup_checkbox = Pressable::new(6.0).width(Size::fill()).child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .padding(Gaps::new(4.0, 4.0, 4.0, 4.0))
                        .cursor(CursorIcon::Pointer)
                        .on_press({
                            let cb = act_checkbox.clone();
                            move |_| {
                                if let Some(cb) = &cb {
                                    cb.call(ProfileCardAction::SetStartWithLast {
                                        enabled: !start_with_last,
                                    });
                                }
                            }
                        })
                        .child(KitCheckbox::new(start_with_last).on_toggle(move |next| {
                            if let Some(cb) = &act_checkbox {
                                cb.call(ProfileCardAction::SetStartWithLast { enabled: next });
                            }
                        }))
                        .child(
                            label()
                                .text("Use the selected profile without asking at startup")
                                .font_size(12.5)
                                .color(title_fg),
                        ),
                );

                let sel_footer = selected_profile.clone();
                let act_primary = on_action.clone();
                let act_secondary = on_action.clone();
                let footer = match mode {
                    ProfilePickerMode::StartupPicker => rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::End)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(ProfileButton {
                            label: "Exit".to_string(),
                            icon: None,
                            tone: ProfileButtonTone::Secondary,
                            enabled: true,
                            on_press: EventHandler::new(move |_| {
                                if let Some(cb) = &act_secondary {
                                    cb.call(ProfileCardAction::Close);
                                }
                            }),
                            key: DiffKey::from(&"profile-exit-btn"),
                        })
                        .child(ProfileButton {
                            label: "Start Zendia".to_string(),
                            icon: Some("open-app".to_string()),
                            tone: ProfileButtonTone::Primary,
                            enabled: sel_footer.is_some(),
                            on_press: EventHandler::new(move |_| {
                                if let Some(sel) = &sel_footer
                                    && let Some(cb) = &act_primary
                                {
                                    cb.call(ProfileCardAction::Start {
                                        profile_id: sel.id.clone(),
                                        start_with_last,
                                    });
                                }
                            }),
                            key: DiffKey::from(&"profile-start-btn"),
                        }),
                    ProfilePickerMode::InBrowserManager => rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::End)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(ProfileButton {
                            label: "Launch Profile in New Browser".to_string(),
                            icon: Some("open-app".to_string()),
                            tone: ProfileButtonTone::Secondary,
                            enabled: sel_footer.is_some(),
                            on_press: EventHandler::new(move |_| {
                                if let Some(sel) = &sel_footer
                                    && let Some(cb) = &act_secondary
                                {
                                    cb.call(ProfileCardAction::Launch {
                                        profile_id: sel.id.clone(),
                                    });
                                }
                            }),
                            key: DiffKey::from(&"profile-launch-btn"),
                        })
                        .child(ProfileButton {
                            label: "Done".to_string(),
                            icon: None,
                            tone: ProfileButtonTone::Primary,
                            enabled: true,
                            on_press: EventHandler::new(move |_| {
                                if let Some(cb) = &act_primary {
                                    cb.call(ProfileCardAction::Close);
                                }
                            }),
                            key: DiffKey::from(&"profile-done-btn"),
                        }),
                };

                rect()
                    .width(Size::fill())
                    .spacing(12.0)
                    .child(action_bar)
                    .child(list_box)
                    .child(startup_checkbox)
                    .child(rect().width(Size::fill()).height(Size::px(1.0)).background(divider_bg))
                    .child(footer)
                    .into_element()
            }
            ProfileDialogSubmode::Create => {
                let candidate = name_input.read().clone();
                let validation_err = if candidate.trim().is_empty() {
                    None
                } else {
                    validate_profile_summary_name(&candidate, &self.state.profiles, None).err()
                };
                let can_submit = !candidate.trim().is_empty() && validation_err.is_none();
                let act_create = on_action.clone();
                let act_submit_key = on_action.clone();
                let summaries_submit = self.state.profiles.clone();
                let summaries_btn = self.state.profiles.clone();

                let pick_folder_cb = move |_: ()| {
                    let (tx, rx) = async_channel::bounded(1);
                    let _ = std::thread::Builder::new()
                        .name("zendia-profile-folder-picker".to_string())
                        .spawn(move || {
                            let picked = rfd::FileDialog::new().set_title("Choose Profile Folder").pick_folder();
                            let _ = tx.send_blocking(picked);
                        });
                    spawn(async move {
                        if let Ok(Some(path)) = rx.recv().await {
                            custom_dir_input.set(path.to_string_lossy().into_owned());
                        }
                    });
                };

                let dir_preview = {
                    let raw = custom_dir_input.read().clone();
                    if raw.trim().is_empty() {
                        "Default profile location (inside Zendia's data directory)".to_string()
                    } else {
                        raw
                    }
                };

                rect()
                    .width(Size::fill())
                    .spacing(12.0)
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(14.0, 14.0, 14.0, 14.0))
                            .spacing(10.0)
                            .corner_radius(CornerRadius::new_all(12.0))
                            .background(well_bg)
                            .border(
                                Border::new()
                                    .width(1.0)
                                    .alignment(BorderAlignment::Inner)
                                    .fill(well_border),
                            )
                            .child(
                                label()
                                    .text("Create Profile")
                                    .font_size(14.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(title_fg),
                            )
                            .child(label().text("Enter new profile name:").font_size(12.5).color(muted_fg))
                            .child(
                                TextField::new(name_input)
                                    .placeholder("e.g. Work, Personal, Testing")
                                    .width(Size::fill())
                                    .auto_focus(true)
                                    .background(if is_dark {
                                        Rgba::from_rgb_alpha(255, 255, 255, 0.08).to_color()
                                    } else {
                                        Rgba::from_rgb_alpha(255, 255, 255, 0.85).to_color()
                                    })
                                    .focus_background(if is_dark {
                                        Rgba::from_rgb_alpha(255, 255, 255, 0.11).to_color()
                                    } else {
                                        Color::WHITE
                                    })
                                    .border(well_border, 1.0)
                                    .focus_border(accent, 1.5)
                                    .corner_radius(CornerRadius::new_all(8.0))
                                    .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                                    .on_submit(move |val: String| {
                                        let trimmed = val.trim().to_string();
                                        if let Err(err) =
                                            validate_profile_summary_name(&trimmed, &summaries_submit, None)
                                        {
                                            local_error.set(Some(err));
                                            return;
                                        }
                                        let custom = custom_dir_input.peek().trim().to_string();
                                        let dir = (!custom.is_empty()).then_some(custom);
                                        if let Some(cb) = &act_submit_key {
                                            cb.call(ProfileCardAction::Create {
                                                name: trimmed,
                                                directory: dir,
                                            });
                                        }
                                        local_error.set(None);
                                        submode.set(ProfileDialogSubmode::List);
                                    }),
                            )
                            .maybe_child(validation_err.map(|msg| label().text(msg).font_size(11.5).color(err_fg)))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .cross_align(Alignment::center())
                                    .spacing(10.0)
                                    .child(
                                        rect()
                                            .width(Size::flex(1.0))
                                            .spacing(2.0)
                                            .child(
                                                label()
                                                    .text("Profile folder")
                                                    .font_size(12.0)
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .color(title_fg),
                                            )
                                            .child(
                                                label()
                                                    .text(dir_preview)
                                                    .font_size(11.5)
                                                    .color(muted_fg)
                                                    .max_lines(1)
                                                    .text_overflow(TextOverflow::Ellipsis),
                                            ),
                                    )
                                    .child(ProfileButton {
                                        label: "Choose Folder…".to_string(),
                                        icon: Some("folder".to_string()),
                                        tone: ProfileButtonTone::Secondary,
                                        enabled: true,
                                        on_press: EventHandler::new(pick_folder_cb),
                                        key: DiffKey::from(&"profile-choose-folder-btn"),
                                    }),
                            ),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .main_align(Alignment::End)
                            .spacing(8.0)
                            .child(ProfileButton {
                                label: "Cancel".to_string(),
                                icon: None,
                                tone: ProfileButtonTone::Secondary,
                                enabled: true,
                                on_press: EventHandler::new(move |_| {
                                    local_error.set(None);
                                    submode.set(ProfileDialogSubmode::List);
                                }),
                                key: DiffKey::from(&"profile-create-cancel"),
                            })
                            .child(ProfileButton {
                                label: "Finish".to_string(),
                                icon: Some("check".to_string()),
                                tone: ProfileButtonTone::Primary,
                                enabled: can_submit,
                                on_press: EventHandler::new(move |_| {
                                    let trimmed = name_input.peek().trim().to_string();
                                    if let Err(err) = validate_profile_summary_name(&trimmed, &summaries_btn, None) {
                                        local_error.set(Some(err));
                                        return;
                                    }
                                    let custom = custom_dir_input.peek().trim().to_string();
                                    let dir = (!custom.is_empty()).then_some(custom);
                                    if let Some(cb) = &act_create {
                                        cb.call(ProfileCardAction::Create {
                                            name: trimmed,
                                            directory: dir,
                                        });
                                    }
                                    local_error.set(None);
                                    submode.set(ProfileDialogSubmode::List);
                                }),
                                key: DiffKey::from(&"profile-create-finish"),
                            }),
                    )
                    .into_element()
            }
            ProfileDialogSubmode::Rename {
                profile_id,
                original_name,
            } => {
                let candidate = name_input.read().clone();
                let validation_err = if candidate.trim().is_empty() {
                    None
                } else {
                    validate_profile_summary_name(&candidate, &self.state.profiles, Some(&profile_id)).err()
                };
                let can_submit = !candidate.trim().is_empty() && validation_err.is_none();
                let act_rename = on_action.clone();
                let act_rename_key = on_action.clone();
                let pid_btn = profile_id.clone();
                let pid_key = profile_id;
                let summaries_rename_key = self.state.profiles.clone();
                let summaries_rename_btn = self.state.profiles.clone();

                rect()
                    .width(Size::fill())
                    .spacing(12.0)
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(14.0, 14.0, 14.0, 14.0))
                            .spacing(10.0)
                            .corner_radius(CornerRadius::new_all(12.0))
                            .background(well_bg)
                            .border(
                                Border::new()
                                    .width(1.0)
                                    .alignment(BorderAlignment::Inner)
                                    .fill(well_border),
                            )
                            .child(
                                label()
                                    .text("Rename Profile")
                                    .font_size(14.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(title_fg),
                            )
                            .child(
                                label()
                                    .text(format!("Rename the profile \"{original_name}\" to:"))
                                    .font_size(12.5)
                                    .color(muted_fg),
                            )
                            .child(
                                TextField::new(name_input)
                                    .placeholder("New profile name")
                                    .width(Size::fill())
                                    .auto_focus(true)
                                    .background(if is_dark {
                                        Rgba::from_rgb_alpha(255, 255, 255, 0.08).to_color()
                                    } else {
                                        Rgba::from_rgb_alpha(255, 255, 255, 0.85).to_color()
                                    })
                                    .focus_background(if is_dark {
                                        Rgba::from_rgb_alpha(255, 255, 255, 0.11).to_color()
                                    } else {
                                        Color::WHITE
                                    })
                                    .border(well_border, 1.0)
                                    .focus_border(accent, 1.5)
                                    .corner_radius(CornerRadius::new_all(8.0))
                                    .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                                    .on_submit(move |val: String| {
                                        let trimmed = val.trim().to_string();
                                        if let Err(err) = validate_profile_summary_name(
                                            &trimmed,
                                            &summaries_rename_key,
                                            Some(&pid_key),
                                        ) {
                                            local_error.set(Some(err));
                                            return;
                                        }
                                        if let Some(cb) = &act_rename_key {
                                            cb.call(ProfileCardAction::Rename {
                                                profile_id: pid_key.clone(),
                                                name: trimmed,
                                            });
                                        }
                                        local_error.set(None);
                                        submode.set(ProfileDialogSubmode::List);
                                    }),
                            )
                            .maybe_child(validation_err.map(|msg| label().text(msg).font_size(11.5).color(err_fg))),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .main_align(Alignment::End)
                            .spacing(8.0)
                            .child(ProfileButton {
                                label: "Cancel".to_string(),
                                icon: None,
                                tone: ProfileButtonTone::Secondary,
                                enabled: true,
                                on_press: EventHandler::new(move |_| {
                                    local_error.set(None);
                                    submode.set(ProfileDialogSubmode::List);
                                }),
                                key: DiffKey::from(&"profile-rename-cancel"),
                            })
                            .child(ProfileButton {
                                label: "Rename".to_string(),
                                icon: Some("check".to_string()),
                                tone: ProfileButtonTone::Primary,
                                enabled: can_submit,
                                on_press: EventHandler::new(move |_| {
                                    let trimmed = name_input.peek().trim().to_string();
                                    if let Err(err) =
                                        validate_profile_summary_name(&trimmed, &summaries_rename_btn, Some(&pid_btn))
                                    {
                                        local_error.set(Some(err));
                                        return;
                                    }
                                    if let Some(cb) = &act_rename {
                                        cb.call(ProfileCardAction::Rename {
                                            profile_id: pid_btn.clone(),
                                            name: trimmed,
                                        });
                                    }
                                    local_error.set(None);
                                    submode.set(ProfileDialogSubmode::List);
                                }),
                                key: DiffKey::from(&"profile-rename-ok"),
                            }),
                    )
                    .into_element()
            }
            ProfileDialogSubmode::DeleteConfirm { profile_id, name, path } => {
                let act_keep = on_action.clone();
                let act_delete = on_action.clone();
                let pid_keep = profile_id.clone();
                let pid_del = profile_id;

                rect()
                    .width(Size::fill())
                    .spacing(12.0)
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(14.0, 14.0, 14.0, 14.0))
                            .spacing(8.0)
                            .corner_radius(CornerRadius::new_all(12.0))
                            .background(err_bg)
                            .border(
                                Border::new()
                                    .width(1.0)
                                    .alignment(BorderAlignment::Inner)
                                    .fill(Rgba::from_rgb_alpha(239, 68, 68, 0.30).to_color()),
                            )
                            .child(
                                rect()
                                    .direction(Direction::Horizontal)
                                    .cross_align(Alignment::center())
                                    .spacing(8.0)
                                    .child(Icon::new("warning").size(IconSize::Regular).color(err_fg))
                                    .child(
                                        label()
                                            .text(format!("Delete profile \"{name}\"?"))
                                            .font_size(14.0)
                                            .font_weight(FontWeight::SEMI_BOLD)
                                            .color(title_fg),
                                    ),
                            )
                            .child(
                                label()
                                    .text(
                                        "Deleting a profile will remove it from the list of available profiles and cannot be undone.",
                                    )
                                    .font_size(12.5)
                                    .color(title_fg),
                            )
                            .child(
                                label()
                                    .text(format!(
                                        "You may also choose to delete the profile data files, including settings, history, bookmarks, and saved passwords. This will permanently remove:\n{path}"
                                    ))
                                    .font_size(12.0)
                                    .color(muted_fg),
                            ),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .main_align(Alignment::End)
                            .spacing(8.0)
                            .child(ProfileButton {
                                label: "Cancel".to_string(),
                                icon: None,
                                tone: ProfileButtonTone::Secondary,
                                enabled: true,
                                on_press: EventHandler::new(move |_| {
                                    local_error.set(None);
                                    submode.set(ProfileDialogSubmode::List);
                                }),
                                key: DiffKey::from(&"profile-delete-cancel"),
                            })
                            .child(ProfileButton {
                                label: "Don't Delete Files".to_string(),
                                icon: None,
                                tone: ProfileButtonTone::Secondary,
                                enabled: true,
                                on_press: EventHandler::new(move |_| {
                                    if let Some(cb) = &act_keep {
                                        cb.call(ProfileCardAction::Delete {
                                            profile_id: pid_keep.clone(),
                                            delete_files: false,
                                        });
                                    }
                                    submode.set(ProfileDialogSubmode::List);
                                }),
                                key: DiffKey::from(&"profile-delete-keep-files"),
                            })
                            .child(ProfileButton {
                                label: "Delete Files".to_string(),
                                icon: Some("delete".to_string()),
                                tone: ProfileButtonTone::Danger,
                                enabled: true,
                                on_press: EventHandler::new(move |_| {
                                    if let Some(cb) = &act_delete {
                                        cb.call(ProfileCardAction::Delete {
                                            profile_id: pid_del.clone(),
                                            delete_files: true,
                                        });
                                    }
                                    submode.set(ProfileDialogSubmode::List);
                                }),
                                key: DiffKey::from(&"profile-delete-files"),
                            }),
                    )
                    .into_element()
            }
        };

        let profiles_for_keys = self.state.profiles.clone();
        let on_action_keys = on_action.clone();
        let selected_for_keys = current_selected_id.clone();

        surface_glass(16.0).child(
            rect()
                .a11y_role(AccessibilityRole::Dialog)
                .a11y_alt(heading_title)
                .width(Size::px(PICKER_CARD_WIDTH))
                .padding(Gaps::new(18.0, 20.0, 18.0, 20.0))
                .spacing(14.0)
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .on_global_key_down(move |e: Event<KeyboardEventData>| {
                    if !matches!(*submode.peek(), ProfileDialogSubmode::List) {
                        if matches!(e.key, Key::Named(NamedKey::Escape)) {
                            e.stop_propagation();
                            local_error.set(None);
                            submode.set(ProfileDialogSubmode::List);
                        }
                        return;
                    }
                    match e.key {
                        Key::Named(NamedKey::ArrowDown) => {
                            if !profiles_for_keys.is_empty() {
                                e.stop_propagation();
                                let cur_idx = selected_for_keys
                                    .as_deref()
                                    .and_then(|id| profiles_for_keys.iter().position(|p| p.id == id))
                                    .unwrap_or(0);
                                let next = (cur_idx + 1) % profiles_for_keys.len();
                                selected_id.set(Some(profiles_for_keys[next].id.clone()));
                            }
                        }
                        Key::Named(NamedKey::ArrowUp) => {
                            if !profiles_for_keys.is_empty() {
                                e.stop_propagation();
                                let cur_idx = selected_for_keys
                                    .as_deref()
                                    .and_then(|id| profiles_for_keys.iter().position(|p| p.id == id))
                                    .unwrap_or(0);
                                let prev = if cur_idx == 0 {
                                    profiles_for_keys.len() - 1
                                } else {
                                    cur_idx - 1
                                };
                                selected_id.set(Some(profiles_for_keys[prev].id.clone()));
                            }
                        }
                        Key::Named(NamedKey::Enter) if mode == ProfilePickerMode::StartupPicker => {
                            if let Some(pid) = &selected_for_keys
                                && let Some(cb) = &on_action_keys
                            {
                                e.stop_propagation();
                                cb.call(ProfileCardAction::Start {
                                    profile_id: pid.clone(),
                                    start_with_last,
                                });
                            }
                        }
                        Key::Named(NamedKey::Escape) if mode == ProfilePickerMode::StartupPicker => {
                            if let Some(cb) = &on_action_keys {
                                e.stop_propagation();
                                cb.call(ProfileCardAction::Close);
                            }
                        }
                        _ => {}
                    }
                })
                .child(header)
                .maybe_child(active_error.map(|err| {
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                        .corner_radius(CornerRadius::new_all(8.0))
                        .background(err_bg)
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(Icon::new("error").size(IconSize::Regular).color(err_fg))
                        .child(label().text(err).font_size(12.0).color(err_fg))
                }))
                .child(body),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct ProfileListRow {
    profile: ProfileSummary,
    selected: bool,
    mode: ProfilePickerMode,
    on_select: EventHandler<()>,
    on_launch: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for ProfileListRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ProfileListRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let hovered = feedback.is_hovered();
        let mut last_press = use_state(|| None::<std::time::Instant>);
        let press = use_liquid_press(true);
        let is_dark = theme.scheme == ResolvedScheme::Dark;

        let bg = if self.selected {
            theme
                .rgba(ThemeRole::Accent)
                .with_alpha(if is_dark { 0.22 } else { 0.14 })
                .to_color()
        } else if hovered {
            if is_dark {
                Rgba::from_rgb_alpha(255, 255, 255, 0.07).to_color()
            } else {
                Rgba::from_rgb_alpha(0, 0, 0, 0.045).to_color()
            }
        } else {
            Color::TRANSPARENT
        };
        let border = if self.selected {
            theme.rgba(ThemeRole::Accent).with_alpha(0.55).to_color()
        } else {
            Color::TRANSPARENT
        };

        let on_select = self.on_select.clone();
        let on_launch = self.on_launch.clone();
        let pad = Gaps::new(8.0, 10.0, 8.0, 10.0);

        let mut badges = rect()
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(6.0);
        if self.profile.is_active {
            badges = badges.child(Pill::new("Active").tone(UiTone::Accent));
        } else if self.profile.in_use {
            badges = badges.child(Pill::new("Running").tone(UiTone::Neutral));
        }
        if self.profile.is_default {
            badges = badges.child(Pill::new("Default").tone(UiTone::Neutral));
        }

        press.attach(
            liquid.attach(
                rect()
                    .child(liquid.lift(Corners::Fixed(9.0)))
                    .child(press.lift_in(Corners::Fixed(9.0), pad))
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .padding(pad)
                    .corner_radius(CornerRadius::new_all(9.0))
                    .background(bg)
                    .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border))
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(feedback.on_pointer_over())
                    .on_pointer_out(feedback.on_pointer_out())
                    .on_press(move |_| {
                        let now = std::time::Instant::now();
                        let is_double = last_press
                            .peek()
                            .is_some_and(|prev| now.duration_since(prev) <= std::time::Duration::from_millis(400));
                        last_press.set(Some(now));
                        on_select.call(());
                        if is_double {
                            on_launch.call(());
                        }
                    })
                    .child(
                        rect()
                            .width(Size::px(30.0))
                            .height(Size::px(30.0))
                            .corner_radius(CornerRadius::new_all(8.0))
                            .background(if self.selected {
                                theme.rgba(ThemeRole::Accent).with_alpha(0.24).to_color()
                            } else if is_dark {
                                Rgba::from_rgb_alpha(255, 255, 255, 0.08).to_color()
                            } else {
                                Rgba::from_rgb_alpha(0, 0, 0, 0.06).to_color()
                            })
                            .center()
                            .child(Icon::new("account").size(IconSize::Regular).color(if self.selected {
                                theme.color(ThemeRole::Accent)
                            } else {
                                theme.color(ThemeRole::TextMuted)
                            })),
                    )
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .spacing(2.0)
                            .child(
                                label()
                                    .text(self.profile.name.clone())
                                    .font_size(13.0)
                                    .font_weight(if self.selected {
                                        FontWeight::SEMI_BOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .color(theme.color(ThemeRole::Text))
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            )
                            .child(
                                label()
                                    .text(self.profile.path.clone())
                                    .font_size(11.0)
                                    .color(theme.color(ThemeRole::TextMuted))
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            ),
                    )
                    .child(badges),
                Some(feedback),
            ),
            None,
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProfileButtonTone {
    Primary,
    Secondary,
    Danger,
}

#[derive(Clone, PartialEq)]
struct ProfileButton {
    label: String,
    icon: Option<String>,
    tone: ProfileButtonTone,
    enabled: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for ProfileButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ProfileButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let hovered = feedback.is_hovered();
        let press = use_liquid_press(self.enabled);
        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let is_hovered = hovered && self.enabled;

        let (bg, fg, border) = match self.tone {
            ProfileButtonTone::Primary => {
                let bg = if !self.enabled {
                    theme.rgba(ThemeRole::Accent).with_alpha(0.35).to_color()
                } else if is_hovered {
                    theme.rgba(ThemeRole::Accent).with_alpha(0.88).to_color()
                } else {
                    theme.color(ThemeRole::Accent)
                };
                (bg, theme.color(ThemeRole::TextOnAccent), Color::TRANSPARENT)
            }
            ProfileButtonTone::Danger => {
                let bg = if !self.enabled {
                    Rgba::from_rgb_alpha(220, 38, 38, 0.35).to_color()
                } else if is_hovered {
                    Color::from_rgb(185, 28, 28)
                } else {
                    Color::from_rgb(220, 38, 38)
                };
                (bg, Color::WHITE, Color::TRANSPARENT)
            }
            ProfileButtonTone::Secondary => {
                let bg = if is_hovered {
                    if is_dark {
                        Rgba::from_rgb_alpha(255, 255, 255, 0.14).to_color()
                    } else {
                        Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color()
                    }
                } else if is_dark {
                    Rgba::from_rgb_alpha(255, 255, 255, 0.08).to_color()
                } else {
                    Rgba::from_rgb_alpha(0, 0, 0, 0.045).to_color()
                };
                let border = if is_dark {
                    Rgba::from_rgb_alpha(255, 255, 255, 0.12).to_color()
                } else {
                    Rgba::from_rgb_alpha(0, 0, 0, 0.10).to_color()
                };
                let fg = if self.enabled {
                    theme.color(ThemeRole::Text)
                } else {
                    theme.color(ThemeRole::TextMuted)
                };
                (bg, fg, border)
            }
        };

        let enabled = self.enabled;
        let on_press = self.on_press.clone();
        let pad = Gaps::new(7.0, 12.0, 7.0, 12.0);
        press.attach(
            liquid.attach(
                rect()
                    .child(liquid.lift(Corners::Fixed(9.0)))
                    .child(press.lift_in(Corners::Fixed(9.0), pad))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .padding(pad)
                    .corner_radius(CornerRadius::new_all(9.0))
                    .background(bg)
                    .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border))
                    .cursor(if enabled {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    })
                    .on_pointer_over(feedback.on_pointer_over())
                    .on_pointer_out(feedback.on_pointer_out())
                    .on_press(move |_| {
                        if enabled {
                            on_press.call(());
                        }
                    })
                    .maybe_child(
                        self.icon
                            .clone()
                            .map(|ic| Icon::new(ic).size(IconSize::Regular).color(fg)),
                    )
                    .child(
                        label()
                            .text(self.label.clone())
                            .font_size(12.5)
                            .font_weight(FontWeight::MEDIUM)
                            .color(fg),
                    ),
                Some(feedback),
            ),
            None,
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
