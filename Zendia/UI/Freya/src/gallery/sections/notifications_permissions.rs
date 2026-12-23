/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Gallery section for Notifications, Permission Prompts, Geolocation, Sharing Card / In-Use Indicators, and
//! Settings → Privacy & Permissions.

use crate::gallery::registry::GalleryCore;
use crate::ui::chrome::WindowShell;
use crate::ui::chrome::address_bar::try_use_address_bar_state;
use crate::ui::core_view::use_core;
use crate::ui::page::{PageArea, PaneMode};
use crate::ui::settings::SettingsView;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::model::{
    BrowserModel, FaviconImage, SIDEBAR_DEFAULT_WIDTH, SidebarSide, TabId, ToolbarLayout,
};
use zendia_browser_core::notifications::{NotificationDelivery, NotificationDirection, WebNotification};
use zendia_browser_core::permissions::{
    MediaDeviceChoice, PermissionDefaults, PermissionPrompt, PermissionPromptKind, PermissionPromptStyle,
    TabSharingState,
};
use zendia_browser_core::settings::SettingsGroupId;
use zendia_browser_core::site_info::{PermissionState, SiteInfo, SitePermissionKind};

#[derive(Clone)]
pub struct NotificationsPermissionsSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for NotificationsPermissionsSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for NotificationsPermissionsSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl NotificationsPermissionsSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

/// Generates a crisp 24×24 RGBA badge icon for fallback web notification fixtures.
fn sample_notification_icon(r: u8, g: u8, b: u8) -> Option<FaviconImage> {
    let size = 24u32;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    let center = (size as f32 - 1.0) * 0.5;
    let radius = size as f32 * 0.45;
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= radius {
                let inner = dist <= radius * 0.45;
                if inner {
                    rgba.extend_from_slice(&[255, 255, 255, 255]);
                } else {
                    rgba.extend_from_slice(&[r, g, b, 255]);
                }
            } else {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    FaviconImage::new(size, size, rgba)
}

fn base_prompt(tab_id: TabId, host: &str, kind: PermissionPromptKind) -> PermissionPrompt {
    PermissionPrompt {
        answer_id: 1,
        view_id: tab_id.0,
        tab_id: Some(tab_id),
        origin: format!("https://{host}"),
        host_label: host.to_string(),
        kind,
        style: PermissionPromptStyle::Question,
        is_file: false,
        is_private: false,
        show_os_hint: false,
        is_dictation: false,
        open: true,
        quiet_post_prompt: false,
        remember: false,
        audio_devices: Vec::new(),
        selected_audio_device: None,
        video_devices: Vec::new(),
        selected_video_device: None,
        screen_sources: Vec::new(),
        selected_screen_source: None,
        shown_reported: true,
        detail: None,
    }
}

/// The passkey prompt's step each passkey state shows.
fn passkey_fixture_step(state_id: &str) -> Option<zendia_browser_core::passkeys::PasskeyStep> {
    use zendia_browser_core::passkeys::*;
    let accounts = |kind| PasskeyStep::Choice {
        answer_id: 1,
        kind,
        options: vec![
            "ana.lima@example.org".to_string(),
            "ana (work)".to_string(),
            "Security key".to_string(),
        ],
    };
    // A QR code's corner finders and a scatter of modules: enough to look like one.
    let qr = {
        let size = 25;
        let mut modules = vec![0u8; size * size];
        for y in 0..size {
            for x in 0..size {
                let finder = |fx: usize, fy: usize| {
                    let (dx, dy) = (x.wrapping_sub(fx), y.wrapping_sub(fy));
                    dx < 7
                        && dy < 7
                        && (dx == 0 || dx == 6 || dy == 0 || dy == 6 || (2..=4).contains(&dx) && (2..=4).contains(&dy))
                };
                let in_finder_zone = (x < 8 && y < 8) || (x >= size - 8 && y < 8) || (x < 8 && y >= size - 8);
                let dark = if in_finder_zone {
                    finder(0, 0) || finder(size - 7, 0) || finder(0, size - 7)
                } else {
                    (x * 7 + y * 13 + x * y) % 5 < 2
                };
                modules[y * size + x] = u8::from(dark);
            }
        }
        QrCode::from_modules(modules)
    };
    Some(match state_id {
        "passkey-accounts" | "passkey-folded" | "passkey-waiting" => accounts(PasskeyChoiceKind::AccountOrSecurityKey),
        "passkey-create" => PasskeyStep::Choice {
            answer_id: 1,
            kind: PasskeyChoiceKind::Authenticator,
            options: vec!["Zendia on this device".to_string(), "Security key or phone".to_string()],
        },
        "passkey-none" => PasskeyStep::Choice {
            answer_id: 1,
            kind: PasskeyChoiceKind::Account,
            options: Vec::new(),
        },
        "passkey-security-key" => PasskeyStep::SecurityKey {
            answer_id: 1,
            kind: SecurityKeyPromptKind::SignIn,
            qr_code: None,
            phone: PhonePromptState::ShowsQrCode,
        },
        "passkey-qr" => PasskeyStep::SecurityKey {
            answer_id: 1,
            kind: SecurityKeyPromptKind::CreatePasskey,
            qr_code: qr,
            phone: PhonePromptState::ShowsQrCode,
        },
        "passkey-new-pin" => PasskeyStep::Pin {
            answer_id: 1,
            reason: PinPromptReason::NewBrowserPin,
        },
        "passkey-wrong-pin" => PasskeyStep::Pin {
            answer_id: 1,
            reason: PinPromptReason::BrowserPinWrong,
        },
        "passkey-message" => PasskeyStep::Message {
            message: PasskeyMessage::SecurityKeyHasNoPasskey,
        },
        _ => return None,
    })
}

fn build_fixture_model(state_id: &str) -> BrowserModel {
    let mut model = super::gallery_sample_model();
    model.layout.toolbar_layout = ToolbarLayout::Single;
    model.layout.sidebar_side = SidebarSide::Left;
    model.layout.sidebar_expanded = true;
    model.layout.sidebar_width = SIDEBAR_DEFAULT_WIDTH;

    let active_tab = model.active_tab.unwrap_or(TabId(9));

    let set_active_site = |model: &mut BrowserModel, title: &str, url: &str| {
        if let Some(tab) = model.tabs.iter_mut().find(|t| t.id == active_tab) {
            tab.title = title.to_string();
            tab.url = url.to_string();
        }
    };

    if let Some(step) = passkey_fixture_step(state_id) {
        set_active_site(&mut model, "Example Mail — Sign in", "https://mail.example.org/login");
        let waiting = state_id == "passkey-waiting";
        model.passkey_prompts.insert(
            active_tab,
            zendia_browser_core::passkeys::PasskeyPrompt {
                tab_id: active_tab,
                view_id: active_tab.0,
                rp_id: "mail.example.org".to_string(),
                step,
                seq: 1,
                open: state_id != "passkey-folded",
                waiting,
            },
        );
        return model;
    }

    match state_id {
        "notif-prompt-open" => {
            set_active_site(&mut model, "Team Chat — Messages", "https://chat.example.org/channels");
            model.permission_prompts.push(base_prompt(
                active_tab,
                "chat.example.org",
                PermissionPromptKind::Notifications,
            ));
        }
        "notif-prompt-waiting" => {
            set_active_site(&mut model, "Daily News — Front Page", "https://news.example.org/");
            let mut prompt = base_prompt(active_tab, "news.example.org", PermissionPromptKind::Notifications);
            prompt.open = false;
            prompt.quiet_post_prompt = true;
            model.permission_prompts.push(prompt);
        }
        "geo-prompt" => {
            set_active_site(&mut model, "City Transit — Live Map", "https://maps.example.org/");
            let mut prompt = base_prompt(active_tab, "maps.example.org", PermissionPromptKind::Geolocation);
            prompt.remember = true;
            model.permission_prompts.push(prompt);
        }
        "geo-prompt-private" => {
            set_active_site(&mut model, "Weather Forecast", "https://weather.example.org/");
            model.private_tabs.insert(active_tab);
            let mut prompt = base_prompt(active_tab, "weather.example.org", PermissionPromptKind::Geolocation);
            prompt.is_private = true;
            model.permission_prompts.push(prompt);
        }
        "mic-camera-prompt" => {
            set_active_site(&mut model, "Design Review — Meet", "https://meet.example.org/room/eng");
            let mut prompt = base_prompt(
                active_tab,
                "meet.example.org",
                PermissionPromptKind::CameraAndMicrophone,
            );
            prompt.video_devices = vec![
                MediaDeviceChoice {
                    id: "cam-0".to_string(),
                    label: "Integrated HD Webcam".to_string(),
                },
                MediaDeviceChoice {
                    id: "cam-1".to_string(),
                    label: "Studio USB Camera (4K)".to_string(),
                },
            ];
            prompt.selected_video_device = Some("cam-0".to_string());
            prompt.audio_devices = vec![
                MediaDeviceChoice {
                    id: "mic-0".to_string(),
                    label: "USB Condenser Microphone".to_string(),
                },
                MediaDeviceChoice {
                    id: "mic-1".to_string(),
                    label: "Built-in Array Microphone".to_string(),
                },
            ];
            prompt.selected_audio_device = Some("mic-0".to_string());
            model.permission_prompts.push(prompt);
        }
        "screen-share-prompt" => {
            set_active_site(&mut model, "Design Review — Meet", "https://meet.example.org/room/eng");
            let mut prompt = base_prompt(active_tab, "meet.example.org", PermissionPromptKind::ScreenShare);
            prompt.screen_sources = vec![
                MediaDeviceChoice {
                    id: "screen-0".to_string(),
                    label: "Entire screen — Display 1 (2560×1440)".to_string(),
                },
                MediaDeviceChoice {
                    id: "win-1".to_string(),
                    label: "Window — Architecture Notes".to_string(),
                },
            ];
            prompt.selected_screen_source = Some("screen-0".to_string());
            model.permission_prompts.push(prompt);
        }
        "protocol-handler-prompt" => {
            set_active_site(&mut model, "Inbox — Mail", "https://mail.example.org/inbox");
            let mut prompt = base_prompt(active_tab, "mail.example.org", PermissionPromptKind::ProtocolHandler);
            prompt.detail = Some("mailto".to_string());
            model.permission_prompts.push(prompt);
        }
        "storage-access-prompt" => {
            set_active_site(&mut model, "Daily News", "https://news.example.org/today");
            let mut prompt = base_prompt(active_tab, "news.example.org", PermissionPromptKind::StorageAccess);
            prompt.detail = Some("comments.example.com".to_string());
            model.permission_prompts.push(prompt);
        }
        "system-denied" => {
            set_active_site(&mut model, "Voice Studio", "https://studio.example.org/record");
            let mut prompt = base_prompt(active_tab, "studio.example.org", PermissionPromptKind::Microphone);
            prompt.style = PermissionPromptStyle::SystemDeniedNotice;
            model.permission_prompts.push(prompt);
        }
        "notif-toasts" => {
            set_active_site(&mut model, "Zendia Workspace", "https://zendia.local/docs");
            model.web_notifications = vec![
                WebNotification {
                    id: 101,
                    page_id: 1,
                    tab_id: Some(TabId(1)),
                    replaces: None,
                    attribution: "mail.example.org".to_string(),
                    title: "Release 1.4 build succeeded".to_string(),
                    body: "All Linux, macOS, and Windows artifacts passed verification and are ready to sign."
                        .to_string(),
                    tag: "build-status".to_string(),
                    language: "en".to_string(),
                    direction: NotificationDirection::Auto,
                    silent: Some(false),
                    require_interaction: false,
                    renotify: false,
                    icon: sample_notification_icon(99, 152, 245),
                    buttons: Vec::new(),
                    delivery: NotificationDelivery::FallbackToast,
                },
                WebNotification {
                    id: 102,
                    page_id: 2,
                    tab_id: Some(TabId(9)),
                    replaces: None,
                    attribution: "calendar.example.org".to_string(),
                    title: "Design critique starts in 5 minutes".to_string(),
                    body: "Join Room B or click to switch directly to the meeting tab.".to_string(),
                    tag: "meeting-reminder".to_string(),
                    language: "en".to_string(),
                    direction: NotificationDirection::Auto,
                    silent: Some(false),
                    require_interaction: true,
                    renotify: false,
                    icon: None,
                    buttons: vec!["Join".to_string(), "Snooze".to_string()],
                    delivery: NotificationDelivery::FallbackToast,
                },
            ];
        }
        "sharing-card-active" => {
            set_active_site(&mut model, "Design Review — Meet", "https://meet.example.org/room/eng");
            model.tab_sharing.insert(
                active_tab,
                TabSharingState {
                    tab_id: active_tab,
                    camera: true,
                    camera_muted: false,
                    microphone: true,
                    microphone_muted: false,
                    screen: false,
                    location: false,
                },
            );
            model.tab_microphone_in_use.insert(active_tab);
            if let Some(other) = model
                .tabs
                .iter()
                .find(|t| t.id != active_tab && t.space_id == model.active_space)
            {
                let other_id = other.id;
                model.tab_sharing.insert(
                    other_id,
                    TabSharingState {
                        tab_id: other_id,
                        camera: false,
                        camera_muted: false,
                        microphone: false,
                        microphone_muted: false,
                        screen: false,
                        location: true,
                    },
                );
            }
        }
        "sharing-card-muted" => {
            set_active_site(&mut model, "Design Review — Meet", "https://meet.example.org/room/eng");
            model.tab_sharing.insert(
                active_tab,
                TabSharingState {
                    tab_id: active_tab,
                    camera: true,
                    camera_muted: true,
                    microphone: true,
                    microphone_muted: true,
                    screen: false,
                    location: false,
                },
            );
            model.tab_microphone_in_use.insert(active_tab);
        }
        "settings-permissions" => {
            model.settings.notifications_hold_in_fullscreen = true;
            model.settings.notifications_do_not_disturb = true;
            model.settings.notifications_require_user_interaction = true;
            model.held_web_notifications_count = 2;
            model.permission_defaults = PermissionDefaults {
                block_new_notifications: false,
                block_new_location: true,
                block_new_microphone: false,
                block_new_camera: false,
                block_new_autoplay: false,
            };

            let mut chat = SiteInfo::for_url("https://chat.example.org/channels");
            chat.set_permission(SitePermissionKind::Notifications, PermissionState::Allow);
            chat.set_permission(SitePermissionKind::Microphone, PermissionState::Allow);
            model.site_info.insert(chat.origin.clone(), chat);

            let mut mail = SiteInfo::for_url("https://mail.example.org/");
            mail.set_permission(SitePermissionKind::Notifications, PermissionState::Allow);
            model.site_info.insert(mail.origin.clone(), mail);

            let mut ads = SiteInfo::for_url("https://promos.example.net/");
            ads.set_permission(SitePermissionKind::Notifications, PermissionState::Block);
            model.site_info.insert(ads.origin.clone(), ads);

            let mut maps = SiteInfo::for_url("https://maps.example.org/");
            maps.set_permission(SitePermissionKind::Location, PermissionState::Allow);
            model.site_info.insert(maps.origin.clone(), maps);

            let mut meet = SiteInfo::for_url("https://meet.example.org/");
            meet.set_permission(SitePermissionKind::Camera, PermissionState::Allow);
            meet.set_permission(SitePermissionKind::Microphone, PermissionState::Block);
            model.site_info.insert(meet.origin.clone(), meet);
        }
        _ => {}
    }

    model
}

impl Component for NotificationsPermissionsSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let addr_state = try_use_address_bar_state();
        let active_group = use_state(|| SettingsGroupId::Permissions);
        let search_query = use_state(String::new);
        let location = use_state(|| "https://chat.example.org/channels".to_string());
        let location_a11y_id = use_hook(AccessibilityId::new_unique);
        let mut applied_state = use_state(String::new);

        if *applied_state.peek() != self.state_id {
            applied_state.set(self.state_id.clone());
            if let Some(state) = addr_state {
                state.close();
                state.close_site_panel();
                if self.state_id == "sharing-card-muted" {
                    let mut open = state.sharing_popover_open;
                    open.set(true);
                }
            }
            let model = build_fixture_model(&self.state_id);
            let url = model
                .active_tab()
                .map(|t| t.url.clone())
                .unwrap_or_else(|| "https://chat.example.org/channels".to_string());
            let mut loc = location;
            loc.set(url);
            self.gallery_core.stub().replace_model(model);
        }

        // Keep `location` in sync if the user clicks tabs inside the gallery shell.
        let active_url = {
            let model = core.model().read();
            model.active_tab().map(|t| t.url.clone()).unwrap_or_default()
        };
        if !active_url.is_empty() && *location.peek() != active_url {
            let mut loc = location;
            loc.set(active_url);
        }

        if self.state_id == "settings-permissions" {
            return rect()
                .width(Size::fill())
                .height(Size::fill())
                .child(SettingsView::new(active_group, search_query))
                .into_element();
        }

        let stage = rect()
            .width(Size::fill())
            .height(Size::fill())
            .child(PageArea::new(PaneMode::Placeholder));

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .padding(Gaps::new_all(12.0))
            .background(theme.color(ThemeRole::Surface))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .corner_radius(CornerRadius::new_all(12.0))
                    .overflow(Overflow::Clip)
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(theme.color(ThemeRole::BorderSubtle)),
                    )
                    .child(WindowShell::new(location, location_a11y_id, stage).interactive_window_controls(false)),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
