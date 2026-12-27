/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Liquid Glass surfaces for Firefox Accounts and Sync:
//! - [`AccountToolbarButton`] (sidebar foot, top toolbar, compact top bar) with avatar and status badge
//! - [`AccountMenuPopoverCard`] (toolbar account popover)
//! - [`SyncSignOutCard`], [`SyncDisconnectCard`], [`SyncMergeWarningCard`], [`SyncRemoteSpaceDeleteCard`]
//! - [`SyncOverlayLayer`] (window-root overlay hosting the popover and modal confirmation dialogs)

use crate::ui::chrome::ChromePalette;
use crate::ui::core_view::try_use_core;
use crate::ui::kit::Pressable;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::{
    AnimatedIcon, Icon, IconSize, KitCheckbox, KitTooltip, PopupPresence, mix_color, surface_glass,
    use_interactive_feedback, use_last_some, use_surface_theme,
};
use crate::ui::liquid_glass::motion::tokens as glass_motion;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::liquid_glass::{Corners, Glass, GlassTune, use_glass_appearance};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, ThemeRole, use_theme};
use base64::Engine as _;
use freya::elements::image::{ImageHandle, image};
use freya::engine::prelude::{Image as SkImage, SkData};
use freya::prelude::*;
use std::time::{SystemTime, UNIX_EPOCH};
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::ServiceId;
use zendia_browser_core::settings::SettingsGroupId;
use zendia_browser_core::sync::{PendingRemoteSpaceDelete, SyncAccountStatus, SyncMergeWarning, SyncState};

const POPOVER_WIDTH: f32 = 296.0;
const DIALOG_WIDTH: f32 = 432.0;

/// Which Sync confirmation modal is currently displayed in this window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncDialogKind {
    SignOut,
    Disconnect,
    MergeWarning,
    RemoteSpaceDelete,
}

/// Per-window reactive UI state for the Account popover and Sync confirmation modals.
#[derive(Clone, Copy)]
pub struct SyncUiState {
    pub account_menu_open: State<bool>,
    /// Window coordinates `(left, top, width, height)` of the button that opened the account popover.
    pub anchor_rect: State<Option<(f32, f32, f32, f32)>>,
    pub active_dialog: State<Option<SyncDialogKind>>,
}

impl SyncUiState {
    pub fn toggle_account_menu(&mut self) {
        let next = !*self.account_menu_open.peek();
        self.account_menu_open.set(next);
        if next {
            self.active_dialog.set(None);
        }
    }

    pub fn close_account_menu(&mut self) {
        self.account_menu_open.set_if_modified(false);
    }

    pub fn open_dialog(&mut self, kind: SyncDialogKind) {
        self.account_menu_open.set_if_modified(false);
        self.active_dialog.set(Some(kind));
    }

    pub fn close_dialog(&mut self) {
        self.active_dialog.set_if_modified(None);
    }

    pub fn close_all(&mut self) {
        self.account_menu_open.set_if_modified(false);
        self.active_dialog.set_if_modified(None);
    }

    pub fn has_open_overlay(&self) -> bool {
        *self.account_menu_open.peek() || self.active_dialog.peek().is_some()
    }
}

pub fn use_provide_sync_ui_state() -> SyncUiState {
    let account_menu_open = use_state(|| false);
    let anchor_rect = use_state(|| None);
    let active_dialog = use_state(|| None);
    let state = SyncUiState {
        account_menu_open,
        anchor_rect,
        active_dialog,
    };
    use_provide_context(move || state);
    state
}

pub fn try_use_sync_ui_state() -> Option<SyncUiState> {
    try_consume_context::<SyncUiState>()
}

fn sheet_glass() -> Glass {
    surface_glass(16.0).clarity(1.0).tune(GlassTune {
        blur: Some(22.0),
        saturate: Some(1.6),
        rim_shine: Some(0.5),
        ..Default::default()
    })
}

/// Formats `last_sync_unix` into a concise human label shared by the popover, Settings → Sync, and Synced Tabs.
pub fn format_relative_sync_time(last_sync_unix: Option<u64>) -> String {
    let Some(ts) = last_sync_unix else {
        return "Never synced".to_string();
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(ts);
    let diff = now.saturating_sub(ts);
    if diff < 60 {
        "Just now".to_string()
    } else if diff < 3600 {
        let mins = diff / 60;
        if mins == 1 {
            "1 minute ago".to_string()
        } else {
            format!("{mins} minutes ago")
        }
    } else if diff < 86_400 {
        let hrs = diff / 3600;
        if hrs == 1 {
            "1 hour ago".to_string()
        } else {
            format!("{hrs} hours ago")
        }
    } else {
        let days = diff / 86_400;
        if days == 1 {
            "1 day ago".to_string()
        } else {
            format!("{days} days ago")
        }
    }
}

/// Decodes a `data:image/...;base64,...` avatar payload into a Skia [`ImageHandle`].
pub fn decode_avatar_data_url(data_url: &str) -> Option<ImageHandle> {
    let (_prefix, b64) = data_url.split_once(";base64,")?;
    let raw = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    if raw.is_empty() {
        return None;
    }
    let owned = Bytes::copy_from_slice(&raw);
    // SAFETY: `ImageHandle` keeps `owned` alive for as long as the Skia image exists.
    let data = unsafe { SkData::new_bytes(&owned) };
    let sk_image = SkImage::from_encoded(data)?;
    Some(ImageHandle::new(sk_image, owned))
}

/// Returns whether the Sync account or `SyncServer` has a visible warning/error state.
pub fn sync_has_problem(sync: &SyncState, service_stopped: bool) -> bool {
    sync.status.needs_attention()
        || sync.last_error.is_some()
        || (service_stopped && sync.status == SyncAccountStatus::SignedIn)
}

/// Circular account avatar with optional raster image, signed-in monogram fallback, or `account` icon + status badge.
#[derive(Clone, PartialEq)]
pub struct AccountAvatar {
    pub avatar_data_url: Option<String>,
    pub avatar_default: bool,
    pub label: Option<String>,
    pub status: SyncAccountStatus,
    pub has_error: bool,
    pub size: f32,
}

impl AccountAvatar {
    pub fn from_sync(sync: &SyncState, service_stopped: bool, size: f32) -> Self {
        Self {
            avatar_data_url: sync.avatar_data_url.clone(),
            avatar_default: sync.avatar_default,
            label: sync.account_label().map(str::to_string),
            status: sync.status,
            has_error: sync_has_problem(sync, service_stopped),
            size,
        }
    }
}

impl Component for AccountAvatar {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let accent = theme.color(ThemeRole::Accent);
        let on_accent = theme.color(ThemeRole::TextOnAccent);
        let muted = theme.color(ThemeRole::TextMuted);
        let surface = theme.color(ThemeRole::SurfaceRaised);
        let border = theme.color(ThemeRole::BorderSubtle);
        let danger = theme.color(ThemeRole::Danger);
        let warning = theme.color(ThemeRole::Warning);

        let decoded = (!self.avatar_default)
            .then(|| self.avatar_data_url.as_deref().and_then(decode_avatar_data_url))
            .flatten();

        let badge_color = if self.status == SyncAccountStatus::LoginFailed || self.has_error {
            Some(danger)
        } else if self.status == SyncAccountStatus::NotVerified {
            Some(warning)
        } else {
            None
        };

        let inner: Element = if let Some(handle) = decoded {
            image(handle)
                .width(Size::px(self.size))
                .height(Size::px(self.size))
                .into_element()
        } else if self.status != SyncAccountStatus::NotConfigured
            && self.status != SyncAccountStatus::SignedOut
            && let Some(first) = self
                .label
                .as_deref()
                .and_then(|s| s.trim().chars().next())
                .map(|c| c.to_ascii_uppercase().to_string())
        {
            rect()
                .width(Size::px(self.size))
                .height(Size::px(self.size))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(accent)
                .center()
                .child(
                    label()
                        .text(first)
                        .font_size((self.size * 0.48).clamp(10.0, 18.0))
                        .font_weight(FontWeight::BOLD)
                        .color(on_accent),
                )
                .into_element()
        } else {
            let icon_size = if self.size <= 22.0 {
                IconSize::Regular
            } else {
                IconSize::Large
            };
            rect()
                .width(Size::px(self.size))
                .height(Size::px(self.size))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(if self.size >= 28.0 { surface } else { Color::TRANSPARENT })
                .border(if self.size >= 28.0 {
                    Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border)
                } else {
                    Border::new().width(0.0)
                })
                .center()
                .child(Icon::new("account").size(icon_size).color(muted))
                .into_element()
        };

        let badge_size = if self.size >= 32.0 { 10.0 } else { 7.5 };
        let badge = badge_color.map(|color| {
            rect()
                .position(Position::new_absolute().right(-1.0).bottom(-1.0))
                .width(Size::px(badge_size))
                .height(Size::px(badge_size))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(color)
                .border(Border::new().width(1.5).alignment(BorderAlignment::Outer).fill(surface))
                .interactive(Interactive::No)
        });

        rect()
            .width(Size::px(self.size))
            .height(Size::px(self.size))
            .center()
            .interactive(Interactive::No)
            .child(
                rect()
                    .width(Size::px(self.size))
                    .height(Size::px(self.size))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .overflow(Overflow::Clip)
                    .center()
                    .child(inner),
            )
            .maybe_child(badge)
    }
}

/// Toolbar and sidebar-foot Account button (`fxa-avatar-tooltip`) with avatar, syncing indicator, and error dot.
#[derive(Clone, PartialEq)]
pub struct AccountToolbarButton {
    pub dense: bool,
    pub tight: bool,
    /// Uses a circular `28×28` hit target and capsule press lift so it sits concentrically inside floating glass pills.
    pub circular: bool,
    pub key: DiffKey,
}

impl KeyExt for AccountToolbarButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl AccountToolbarButton {
    pub fn new() -> Self {
        Self {
            dense: false,
            tight: false,
            circular: false,
            key: DiffKey::None,
        }
    }

    pub fn circular(mut self, circular: bool) -> Self {
        self.circular = circular;
        self
    }

    pub fn dense(mut self, dense: bool) -> Self {
        self.dense = dense;
        self
    }

    pub fn tight(mut self, tight: bool) -> Self {
        self.tight = tight;
        self
    }
}

impl Default for AccountToolbarButton {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for AccountToolbarButton {
    fn render(&self) -> impl IntoElement {
        let core = try_use_core();
        let sync_ui = try_use_sync_ui_state();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let mut measured = use_state(|| None::<(f32, f32, f32, f32)>);

        let (sync_state, service_stopped) = core
            .as_ref()
            .map(|c| {
                use crate::ui::core_view::SliceMask;
                let m = c.read_slices(SliceMask::SETTINGS | SliceMask::PANELS);
                let stopped = m
                    .services
                    .iter()
                    .find(|s| s.service == ServiceId::SyncServer)
                    .is_some_and(|s| s.status.is_down());
                (m.sync.clone(), stopped)
            })
            .unwrap_or_default();

        let menu_open = sync_ui.is_some_and(|ui| *ui.account_menu_open.read());
        let problem = sync_has_problem(&sync_state, service_stopped);
        let tooltip = account_button_tooltip(&sync_state, service_stopped);

        let dim = if self.tight {
            22.0
        } else if self.dense {
            24.0
        } else if self.circular {
            28.0
        } else {
            26.0
        };
        let avatar_dim = if self.tight { 18.0 } else { 20.0 };
        let radius = if self.circular { 999.0 } else { 6.0 };
        let lift_corners = if self.circular {
            Corners::Capsule
        } else {
            Corners::Fixed(6.0)
        };

        let rest_bg = if menu_open {
            palette.surface_pill
        } else {
            Color::TRANSPARENT
        };
        let bg = feedback.background(rest_bg, palette.tab_hover_bg, palette.surface_pill_hover);

        let btn = liquid.attach(
            rect()
                .child(liquid.lift(lift_corners))
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(tooltip.clone())
                .width(Size::px(dim))
                .height(Size::px(dim))
                .corner_radius(CornerRadius::new_all(radius))
                .background(bg)
                .center()
                .cursor(CursorIcon::Pointer)
                .on_sized(move |e: Event<SizedEventData>| {
                    let next = Some((e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height()));
                    if *measured.peek() != next {
                        measured.set(next);
                    }
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if let Some(mut ui) = sync_ui {
                        let rect_val = *measured.peek();
                        if rect_val.is_some() {
                            ui.anchor_rect.set(rect_val);
                        }
                    }
                    if let Some(c) = &core {
                        c.invoke_or_log(Command::AccountOpenMenu);
                    }
                })
                .child(if sync_state.syncing && !problem {
                    AnimatedIcon::new("sync")
                        .size(IconSize::Regular)
                        .color(theme.color(ThemeRole::Accent))
                        .active(true)
                        .into_element()
                } else {
                    AccountAvatar::from_sync(&sync_state, service_stopped, avatar_dim).into_element()
                }),
            Some(feedback),
        );

        KitTooltip::new(tooltip).enabled(!menu_open).child(btn)
    }
}

fn account_button_tooltip(sync: &SyncState, service_stopped: bool) -> String {
    if sync.syncing {
        return "Syncing\u{2026}".to_string();
    }
    if service_stopped && sync.status == SyncAccountStatus::SignedIn {
        return "Sync service paused — open Account menu to restart".to_string();
    }
    if let Some(err) = &sync.last_error {
        return format!("Sync issue: {err}");
    }
    match sync.status {
        SyncAccountStatus::NotConfigured | SyncAccountStatus::SignedOut => "Sign in to your account".to_string(),
        SyncAccountStatus::NotVerified => match &sync.email {
            Some(email) => format!("{email} isn\u{2019}t confirmed yet"),
            None => "Finish Account Setup".to_string(),
        },
        SyncAccountStatus::LoginFailed => match &sync.email {
            Some(email) => format!("You\u{2019}re signed out of {email}"),
            None => "You\u{2019}re signed out".to_string(),
        },
        SyncAccountStatus::SignedIn => {
            let who = sync.account_label().unwrap_or("Account");
            if sync.sync_enabled {
                format!("{who} \u{2014} Syncing is ON")
            } else {
                format!("{who} \u{2014} Syncing is OFF")
            }
        }
    }
}

/// Interactive row used inside [`AccountMenuPopoverCard`].
#[derive(Clone, PartialEq)]
struct SyncMenuRow {
    icon: &'static str,
    label: String,
    subtitle: Option<String>,
    badge: Option<String>,
    danger: bool,
    spinning: bool,
    disabled: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for SyncMenuRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SyncMenuRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(!self.disabled);
        let liquid = use_liquid_press(!self.disabled);

        let text_color = if self.disabled {
            theme.color(ThemeRole::TextMuted)
        } else if self.danger {
            theme.color(ThemeRole::Danger)
        } else {
            theme.color(ThemeRole::Text)
        };
        let muted = theme.color(ThemeRole::TextMuted);
        let accent = theme.color(ThemeRole::Accent);
        let hover_bg = mix_color(Color::TRANSPARENT, theme.color(ThemeRole::Hover), 0.72);
        let press_bg = mix_color(Color::TRANSPARENT, theme.color(ThemeRole::Selection), 0.85);
        let bg = feedback.background(Color::TRANSPARENT, hover_bg, press_bg);

        let handler = self.on_press.clone();
        let disabled = self.disabled;

        let icon_el: Element = if self.spinning {
            AnimatedIcon::new(self.icon)
                .size(IconSize::Regular)
                .color(accent)
                .active(true)
                .into_element()
        } else {
            Icon::new(self.icon)
                .size(IconSize::Regular)
                .color(if self.danger { text_color } else { muted })
                .into_element()
        };

        liquid.attach(
            rect()
                .child(liquid.lift_in(Corners::Fixed(8.0), Gaps::new(6.0, 10.0, 6.0, 10.0)))
                .a11y_focusable(!disabled)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.label.clone())
                .width(Size::fill())
                .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(bg)
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(10.0)
                .cursor(if disabled {
                    CursorIcon::Default
                } else {
                    CursorIcon::Pointer
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if !disabled {
                        handler.call(());
                    }
                })
                .child(icon_el)
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .spacing(1.0)
                        .child(
                            label()
                                .width(Size::fill())
                                .text(self.label.clone())
                                .font_size(theme.font_sizes.sm)
                                .font_weight(FontWeight::MEDIUM)
                                .color(text_color)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .maybe_child(self.subtitle.as_ref().map(|sub| {
                            label()
                                .width(Size::fill())
                                .text(sub.clone())
                                .font_size(theme.font_sizes.xs)
                                .color(muted)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                        })),
                )
                .maybe_child(self.badge.as_ref().map(|b| {
                    rect()
                        .padding(Gaps::new(1.5, 6.0, 1.5, 6.0))
                        .corner_radius(CornerRadius::new_all(999.0))
                        .background(theme.color(ThemeRole::Selection))
                        .child(
                            label()
                                .text(b.clone())
                                .font_size(10.5)
                                .font_weight(FontWeight::MEDIUM)
                                .color(muted),
                        )
                })),
            Some(feedback),
        )
    }
}

/// Primary, secondary, or destructive capsule button with glass lift for Sync surfaces.
#[derive(Clone, PartialEq)]
pub struct SyncActionBtn {
    pub label: String,
    pub icon: Option<&'static str>,
    pub tone: SyncBtnTone,
    pub fill_width: bool,
    pub disabled: bool,
    pub on_press: EventHandler<()>,
    pub key: DiffKey,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SyncBtnTone {
    Primary,
    Secondary,
    Danger,
}

impl KeyExt for SyncActionBtn {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SyncActionBtn {
    pub fn new(label: impl Into<String>, tone: SyncBtnTone, on_press: impl Into<EventHandler<()>>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            tone,
            fill_width: false,
            disabled: false,
            on_press: on_press.into(),
            key: DiffKey::None,
        }
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn fill_width(mut self, fill: bool) -> Self {
        self.fill_width = fill;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Component for SyncActionBtn {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(!self.disabled);
        let liquid = use_liquid_press(!self.disabled);

        let (rest_bg, hover_bg, press_bg, fg, border_color) = match self.tone {
            SyncBtnTone::Primary => {
                let base = theme.color(ThemeRole::Accent);
                let hov = mix_color(base, Color::WHITE, 0.10);
                let prs = mix_color(base, Color::BLACK, 0.12);
                (base, hov, prs, theme.color(ThemeRole::TextOnAccent), Color::TRANSPARENT)
            }
            SyncBtnTone::Danger => {
                let base = theme.color(ThemeRole::Danger);
                let hov = mix_color(base, Color::WHITE, 0.10);
                let prs = mix_color(base, Color::BLACK, 0.14);
                (base, hov, prs, Color::WHITE, Color::TRANSPARENT)
            }
            SyncBtnTone::Secondary => {
                let base = theme.color(ThemeRole::SurfaceRaised);
                let hov = theme.color(ThemeRole::Hover);
                let prs = theme.color(ThemeRole::Selection);
                (
                    base,
                    hov,
                    prs,
                    theme.color(ThemeRole::Text),
                    theme.color(ThemeRole::BorderSubtle),
                )
            }
        };

        let bg = feedback.background(rest_bg, hover_bg, press_bg);
        let handler = self.on_press.clone();
        let disabled = self.disabled;

        liquid.attach(
            rect()
                .child(liquid.lift_in(Corners::Fixed(8.0), Gaps::new(7.0, 14.0, 7.0, 14.0)))
                .a11y_focusable(!disabled)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.label.clone())
                .width(if self.fill_width { Size::fill() } else { Size::auto() })
                .padding(Gaps::new(7.0, 14.0, 7.0, 14.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(bg)
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(border_color),
                )
                .direction(Direction::Horizontal)
                .main_align(Alignment::center())
                .cross_align(Alignment::center())
                .spacing(6.0)
                .opacity(if disabled { 0.55 } else { 1.0 })
                .cursor(if disabled {
                    CursorIcon::Default
                } else {
                    CursorIcon::Pointer
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if !disabled {
                        handler.call(());
                    }
                })
                .maybe_child(self.icon.map(|ic| Icon::new(ic).size(IconSize::Regular).color(fg)))
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(theme.font_sizes.sm)
                        .font_weight(FontWeight::MEDIUM)
                        .color(fg)
                        .max_lines(1),
                ),
            Some(feedback),
        )
    }
}

fn menu_separator(theme: &crate::ui::theme::ResolvedTheme) -> Element {
    rect()
        .width(Size::fill())
        .height(Size::px(1.0))
        .margin(Gaps::new(4.0, 0.0, 4.0, 0.0))
        .background(theme.color(ThemeRole::BorderSubtle))
        .into_element()
}

/// Standalone Liquid Glass Firefox Account popover card (rendered in both live windows and `zendia-gallery`).
#[derive(Clone, PartialEq)]
pub struct AccountMenuPopoverCard {
    pub sync: SyncState,
    pub service_stopped: bool,
    pub active_tab_url: Option<String>,
    pub active_tab_title: Option<String>,
    pub on_close: Option<EventHandler<()>>,
    /// `false` while it closes: its glass dematerializes and it takes no input.
    pub shown: bool,
    pub key: DiffKey,
}

impl KeyExt for AccountMenuPopoverCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl AccountMenuPopoverCard {
    pub fn new(sync: SyncState) -> Self {
        Self {
            sync,
            service_stopped: false,
            active_tab_url: None,
            active_tab_title: None,
            on_close: None,
            shown: true,
            key: DiffKey::None,
        }
    }

    pub fn shown(mut self, shown: bool) -> Self {
        self.shown = shown;
        self
    }

    pub fn service_stopped(mut self, stopped: bool) -> Self {
        self.service_stopped = stopped;
        self
    }

    pub fn active_tab(mut self, url: Option<String>, title: Option<String>) -> Self {
        self.active_tab_url = url;
        self.active_tab_title = title;
        self
    }

    pub fn on_close(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_close = Some(handler.into());
        self
    }
}

impl Component for AccountMenuPopoverCard {
    fn render(&self) -> impl IntoElement {
        let core = try_use_core();
        let theme = use_surface_theme();
        let mut send_tab_expanded = use_state(|| false);

        let text_color = theme.color(ThemeRole::Text);
        let muted_color = theme.color(ThemeRole::TextMuted);
        let danger_color = theme.color(ThemeRole::Danger);
        let warning_color = theme.color(ThemeRole::Warning);

        let close_cb = self.on_close.clone();
        let invoke_and_close = move |cmd: Command| {
            if let Some(c) = &core {
                c.invoke_or_log(cmd);
            }
            if let Some(close) = &close_cb {
                close.call(());
            }
        };

        let remote_tab_count: usize = self.sync.synced_tabs.iter().map(|d| d.tabs.len()).sum();
        let send_targets = self.sync.send_tab_targets();
        let can_send_active = self
            .active_tab_url
            .as_deref()
            .is_some_and(|u| u.starts_with("http://") || u.starts_with("https://"));

        let mut body_children: Vec<Element> = Vec::new();

        match self.sync.status {
            SyncAccountStatus::NotConfigured | SyncAccountStatus::SignedOut => {
                let run_signin = invoke_and_close.clone();
                let run_settings = invoke_and_close.clone();
                body_children.push(
                    rect()
                        .key("acct-signed-out-header")
                        .width(Size::fill())
                        .padding(Gaps::new(6.0, 6.0, 10.0, 6.0))
                        .spacing(8.0)
                        .child(
                            rect()
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::center())
                                .spacing(10.0)
                                .child(AccountAvatar::from_sync(&self.sync, self.service_stopped, 34.0))
                                .child(
                                    rect()
                                        .width(Size::flex(1.0))
                                        .spacing(2.0)
                                        .child(
                                            label()
                                                .text("Sign in to sync")
                                                .font_size(theme.font_sizes.md)
                                                .font_weight(FontWeight::SEMI_BOLD)
                                                .color(text_color)
                                                .max_lines(1),
                                        )
                                        .child(
                                            label()
                                                .text("Get your data everywhere")
                                                .font_size(theme.font_sizes.xs)
                                                .color(muted_color)
                                                .max_lines(2),
                                        ),
                                ),
                        )
                        .child(
                            SyncActionBtn::new("Sign in", SyncBtnTone::Primary, move |_| {
                                run_signin(Command::AccountSignIn {
                                    entrypoint: Some("account-menu".to_string()),
                                });
                            })
                            .fill_width(true)
                            .key("acct-btn-signin"),
                        )
                        .into_element(),
                );
                body_children.push(menu_separator(&theme));
                body_children.push(
                    SyncMenuRow {
                        icon: "sync",
                        label: "Sync settings".to_string(),
                        subtitle: None,
                        badge: None,
                        danger: false,
                        spinning: false,
                        disabled: false,
                        on_press: EventHandler::new(move |_| {
                            run_settings(Command::SettingsOpen {
                                group: Some(SettingsGroupId::Sync),
                            });
                        }),
                        key: DiffKey::from(&"acct-row-sync-settings-out"),
                    }
                    .into_element(),
                );
            }
            SyncAccountStatus::LoginFailed | SyncAccountStatus::NotVerified => {
                let is_reauth = self.sync.status == SyncAccountStatus::LoginFailed;
                let banner_accent = if is_reauth { danger_color } else { warning_color };
                let banner_bg = mix_color(Color::TRANSPARENT, banner_accent, 0.16);
                let email = self.sync.email.clone().unwrap_or_else(|| "your account".to_string());
                let heading = if is_reauth {
                    "You\u{2019}re signed out"
                } else {
                    "Finish setup"
                };
                let desc = if is_reauth {
                    format!("Please sign in to reconnect {email}")
                } else {
                    format!("{email} isn\u{2019}t confirmed yet")
                };
                let cta_label = if is_reauth {
                    format!("Reconnect {email}")
                } else {
                    "Verify Account".to_string()
                };
                let run_cta = invoke_and_close.clone();
                let run_settings = invoke_and_close.clone();
                let run_signout = invoke_and_close.clone();

                body_children.push(
                    rect()
                        .key("acct-problem-banner")
                        .width(Size::fill())
                        .padding(Gaps::new(10.0, 10.0, 10.0, 10.0))
                        .corner_radius(CornerRadius::new_all(10.0))
                        .background(banner_bg)
                        .spacing(8.0)
                        .child(
                            rect()
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::center())
                                .spacing(10.0)
                                .child(AccountAvatar::from_sync(&self.sync, self.service_stopped, 34.0))
                                .child(
                                    rect()
                                        .width(Size::flex(1.0))
                                        .spacing(2.0)
                                        .child(
                                            label()
                                                .text(heading)
                                                .font_size(theme.font_sizes.sm)
                                                .font_weight(FontWeight::SEMI_BOLD)
                                                .color(banner_accent)
                                                .max_lines(1),
                                        )
                                        .child(
                                            label()
                                                .text(desc)
                                                .font_size(theme.font_sizes.xs)
                                                .color(text_color)
                                                .max_lines(2),
                                        ),
                                ),
                        )
                        .maybe_child(self.sync.last_error.clone().map(|err| {
                            label()
                                .width(Size::fill())
                                .text(err)
                                .font_size(theme.font_sizes.xs)
                                .color(danger_color)
                                .max_lines(3)
                        }))
                        .child(
                            SyncActionBtn::new(cta_label, SyncBtnTone::Primary, move |_| {
                                // Both LoginFailed and NotVerified must launch an OAuth WebChannel flow so FxA
                                // can complete `fxaccounts:oauth_login` and deliver Sync scoped keys.
                                run_cta(Command::AccountReconnect);
                            })
                            .fill_width(true)
                            .key("acct-btn-fix"),
                        )
                        .into_element(),
                );
                body_children.push(menu_separator(&theme));
                body_children.push(
                    SyncMenuRow {
                        icon: "sync",
                        label: "Sync settings".to_string(),
                        subtitle: None,
                        badge: None,
                        danger: false,
                        spinning: false,
                        disabled: false,
                        on_press: EventHandler::new(move |_| {
                            run_settings(Command::SettingsOpen {
                                group: Some(SettingsGroupId::Sync),
                            });
                        }),
                        key: DiffKey::from(&"acct-row-sync-settings-warn"),
                    }
                    .into_element(),
                );
                body_children.push(
                    SyncMenuRow {
                        icon: "close",
                        label: "Sign Out\u{2026}".to_string(),
                        subtitle: None,
                        badge: None,
                        danger: true,
                        spinning: false,
                        disabled: false,
                        on_press: EventHandler::new(move |_| {
                            run_signout(Command::SyncPromptSignOut);
                        }),
                        key: DiffKey::from(&"acct-row-signout-warn"),
                    }
                    .into_element(),
                );
            }
            SyncAccountStatus::SignedIn => {
                let primary_name = self.sync.account_label().unwrap_or("Firefox Account").to_string();
                let secondary_email = self
                    .sync
                    .email
                    .as_deref()
                    .filter(|e| *e != primary_name)
                    .map(str::to_string)
                    .unwrap_or_else(|| "Manage Account".to_string());
                let run_manage = invoke_and_close.clone();

                body_children.push(
                    Pressable::new(6.0)
                        .width(Size::fill())
                        .key("acct-signed-in-header")
                        .child(
                            rect()
                                .width(Size::fill())
                                .padding(Gaps::new(4.0, 6.0, 6.0, 6.0))
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::center())
                                .spacing(10.0)
                                .cursor(CursorIcon::Pointer)
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    run_manage(Command::AccountManage);
                                })
                                .child(AccountAvatar::from_sync(&self.sync, self.service_stopped, 36.0))
                                .child(
                                    rect()
                                        .width(Size::flex(1.0))
                                        .spacing(1.0)
                                        .child(
                                            label()
                                                .width(Size::fill())
                                                .text(primary_name)
                                                .font_size(theme.font_sizes.sm)
                                                .font_weight(FontWeight::SEMI_BOLD)
                                                .color(text_color)
                                                .max_lines(1)
                                                .text_overflow(TextOverflow::Ellipsis),
                                        )
                                        .child(
                                            label()
                                                .width(Size::fill())
                                                .text(secondary_email)
                                                .font_size(theme.font_sizes.xs)
                                                .color(muted_color)
                                                .max_lines(1)
                                                .text_overflow(TextOverflow::Ellipsis),
                                        ),
                                ),
                        )
                        .into_element(),
                );

                if self.service_stopped || self.sync.last_error.is_some() {
                    let err_text = if self.service_stopped {
                        "SyncServer is paused. Restart it to resume syncing.".to_string()
                    } else {
                        self.sync.last_error.clone().unwrap_or_default()
                    };
                    let show_restart = self.service_stopped;
                    let run_restart = invoke_and_close.clone();
                    body_children.push(
                        rect()
                            .key("acct-error-banner")
                            .width(Size::fill())
                            .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                            .margin(Gaps::new(4.0, 0.0, 4.0, 0.0))
                            .corner_radius(CornerRadius::new_all(8.0))
                            .background(mix_color(Color::TRANSPARENT, danger_color, 0.16))
                            .spacing(6.0)
                            .child(
                                label()
                                    .width(Size::fill())
                                    .text(err_text)
                                    .font_size(theme.font_sizes.xs)
                                    .color(danger_color)
                                    .max_lines(3),
                            )
                            .maybe_child(show_restart.then(|| {
                                SyncActionBtn::new("Restart Sync Service", SyncBtnTone::Secondary, move |_| {
                                    run_restart(Command::SyncRestartService);
                                })
                                .icon("restart")
                                .fill_width(true)
                                .key("acct-btn-restart-svc")
                            }))
                            .into_element(),
                    );
                }

                body_children.push(menu_separator(&theme));

                if self.sync.sync_enabled {
                    let run_sync_now = invoke_and_close.clone();
                    let label_str = if self.sync.syncing {
                        "Syncing\u{2026}".to_string()
                    } else {
                        "Sync Now".to_string()
                    };
                    let sub = format!("Last synced: {}", format_relative_sync_time(self.sync.last_sync_unix));
                    body_children.push(
                        SyncMenuRow {
                            icon: "sync",
                            label: label_str,
                            subtitle: Some(sub),
                            badge: None,
                            danger: false,
                            spinning: self.sync.syncing,
                            disabled: self.sync.syncing || self.service_stopped,
                            on_press: EventHandler::new(move |_| {
                                run_sync_now(Command::SyncNow);
                            }),
                            key: DiffKey::from(&"acct-row-sync-now"),
                        }
                        .into_element(),
                    );
                } else {
                    let run_turn_on = invoke_and_close.clone();
                    body_children.push(
                        SyncMenuRow {
                            icon: "sync-off",
                            label: "Turn on sync".to_string(),
                            subtitle: Some("Syncing is OFF".to_string()),
                            badge: None,
                            danger: false,
                            spinning: false,
                            disabled: false,
                            on_press: EventHandler::new(move |_| {
                                run_turn_on(Command::SyncTurnOn);
                            }),
                            key: DiffKey::from(&"acct-row-turn-on"),
                        }
                        .into_element(),
                    );
                }

                let run_synced_tabs = invoke_and_close.clone();
                body_children.push(
                    SyncMenuRow {
                        icon: "synced-tabs",
                        label: "Synced Tabs".to_string(),
                        subtitle: None,
                        badge: (remote_tab_count > 0).then(|| remote_tab_count.to_string()),
                        danger: false,
                        spinning: false,
                        disabled: false,
                        on_press: EventHandler::new(move |_| {
                            run_synced_tabs(Command::SyncedTabsOpen);
                        }),
                        key: DiffKey::from(&"acct-row-synced-tabs"),
                    }
                    .into_element(),
                );

                // Send current tab to another connected device (expandable inline device list).
                let expanded_now = *send_tab_expanded.read();
                body_children.push(
                    SyncMenuRow {
                        icon: "send-to-device",
                        label: "Send Tab to Device".to_string(),
                        subtitle: if send_targets.is_empty() {
                            Some("Connect a device to send tabs".to_string())
                        } else {
                            None
                        },
                        badge: (!send_targets.is_empty()).then(|| send_targets.len().to_string()),
                        danger: false,
                        spinning: false,
                        disabled: !can_send_active && !send_targets.is_empty(),
                        on_press: EventHandler::new({
                            let run_connect = invoke_and_close.clone();
                            let has_targets = !send_targets.is_empty();
                            move |_| {
                                if has_targets {
                                    let next = !*send_tab_expanded.peek();
                                    send_tab_expanded.set(next);
                                } else {
                                    run_connect(Command::SyncManageDevices);
                                }
                            }
                        }),
                        key: DiffKey::from(&"acct-row-send-tab"),
                    }
                    .into_element(),
                );

                if expanded_now && !send_targets.is_empty() && can_send_active {
                    let tab_url = self.active_tab_url.clone();
                    let tab_title = self.active_tab_title.clone();
                    for dev in &send_targets {
                        let dev_id = dev.id.clone();
                        let url_c = tab_url.clone();
                        let title_c = tab_title.clone();
                        let run_send = invoke_and_close.clone();
                        body_children.push(
                            rect()
                                .key(format!("acct-send-wrap-{}", dev.id))
                                .padding(Gaps::new(0.0, 0.0, 0.0, 14.0))
                                .width(Size::fill())
                                .child(SyncMenuRow {
                                    icon: dev.device_type.icon_name(),
                                    label: dev.name.clone(),
                                    subtitle: None,
                                    badge: None,
                                    danger: false,
                                    spinning: false,
                                    disabled: false,
                                    on_press: EventHandler::new(move |_| {
                                        run_send(Command::TabSendToDevice {
                                            tab_id: None,
                                            url: url_c.clone(),
                                            title: title_c.clone(),
                                            device_id: Some(dev_id.clone()),
                                        });
                                    }),
                                    key: DiffKey::from(&format!("acct-send-dev-{}", dev.id)),
                                })
                                .into_element(),
                        );
                    }
                    if send_targets.len() > 1 {
                        let url_c = tab_url;
                        let title_c = tab_title;
                        let run_send_all = invoke_and_close.clone();
                        body_children.push(
                            rect()
                                .key("acct-send-all-wrap")
                                .padding(Gaps::new(0.0, 0.0, 0.0, 14.0))
                                .width(Size::fill())
                                .child(SyncMenuRow {
                                    icon: "send-to-device",
                                    label: "Send to All Devices".to_string(),
                                    subtitle: None,
                                    badge: None,
                                    danger: false,
                                    spinning: false,
                                    disabled: false,
                                    on_press: EventHandler::new(move |_| {
                                        run_send_all(Command::TabSendToDevice {
                                            tab_id: None,
                                            url: url_c.clone(),
                                            title: title_c.clone(),
                                            device_id: None,
                                        });
                                    }),
                                    key: DiffKey::from(&"acct-send-all"),
                                })
                                .into_element(),
                        );
                    }
                }

                let run_devices = invoke_and_close.clone();
                body_children.push(
                    SyncMenuRow {
                        icon: "device-phone",
                        label: "Connect another device\u{2026}".to_string(),
                        subtitle: None,
                        badge: None,
                        danger: false,
                        spinning: false,
                        disabled: false,
                        on_press: EventHandler::new(move |_| {
                            run_devices(Command::SyncManageDevices);
                        }),
                        key: DiffKey::from(&"acct-row-connect"),
                    }
                    .into_element(),
                );

                let run_settings = invoke_and_close.clone();
                body_children.push(
                    SyncMenuRow {
                        icon: "settings",
                        label: "Sync settings".to_string(),
                        subtitle: None,
                        badge: None,
                        danger: false,
                        spinning: false,
                        disabled: false,
                        on_press: EventHandler::new(move |_| {
                            run_settings(Command::SettingsOpen {
                                group: Some(SettingsGroupId::Sync),
                            });
                        }),
                        key: DiffKey::from(&"acct-row-settings"),
                    }
                    .into_element(),
                );

                body_children.push(menu_separator(&theme));

                let run_signout = invoke_and_close;
                body_children.push(
                    SyncMenuRow {
                        icon: "close",
                        label: "Sign Out\u{2026}".to_string(),
                        subtitle: None,
                        badge: None,
                        danger: true,
                        spinning: false,
                        disabled: false,
                        on_press: EventHandler::new(move |_| {
                            run_signout(Command::SyncPromptSignOut);
                        }),
                        key: DiffKey::from(&"acct-row-signout"),
                    }
                    .into_element(),
                );
            }
        }

        surface_glass(14.0).shown(self.shown).child(
            rect()
                // Presses inside the card stay in it: the backdrop behind closes the popover on mouse down.
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .interactive(if self.shown { Interactive::Yes } else { Interactive::No })
                .a11y_role(AccessibilityRole::Dialog)
                .a11y_alt("Firefox Account")
                .width(Size::px(POPOVER_WIDTH))
                .padding(Gaps::new(10.0, 10.0, 10.0, 10.0))
                .spacing(2.0)
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .children(body_children),
        )
    }
}

/// Sign-out confirmation modal (`fxa-signout-dialog-*` in `sync.ftl`) with optional local data wipe checkbox.
#[derive(Clone, PartialEq)]
pub struct SyncSignOutCard {
    pub email: Option<String>,
    pub on_confirm: Option<EventHandler<bool>>,
    pub on_cancel: Option<EventHandler<()>>,
    pub key: DiffKey,
}

impl KeyExt for SyncSignOutCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SyncSignOutCard {
    pub fn new(email: Option<String>) -> Self {
        Self {
            email,
            on_confirm: None,
            on_cancel: None,
            key: DiffKey::None,
        }
    }

    pub fn on_confirm(mut self, handler: impl Into<EventHandler<bool>>) -> Self {
        self.on_confirm = Some(handler.into());
        self
    }

    pub fn on_cancel(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_cancel = Some(handler.into());
        self
    }
}

impl Component for SyncSignOutCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut delete_local_data = use_state(|| false);

        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let on_confirm = self.on_confirm.clone();
        let on_cancel = self.on_cancel.clone();
        let checked = *delete_local_data.read();

        let body = match self.email.as_deref().filter(|s| !s.is_empty()) {
            Some(email) => format!("Synced data will remain in your account ({email})."),
            None => "Synced data will remain in your account.".to_string(),
        };

        sheet_glass().child(
            rect()
                .a11y_role(AccessibilityRole::Dialog)
                .a11y_alt("Sign out of your account?")
                .width(Size::px(DIALOG_WIDTH))
                .padding(Gaps::new(20.0, 22.0, 18.0, 22.0))
                .spacing(14.0)
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .child(Icon::new("account").size(IconSize::Large).color(text))
                        .child(
                            label()
                                .text("Sign out of your account?")
                                .font_size(theme.font_sizes.lg)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(text),
                        ),
                )
                .child(
                    label()
                        .width(Size::fill())
                        .text(body)
                        .font_size(theme.font_sizes.sm)
                        .line_height(1.4)
                        .color(muted),
                )
                .child(
                    KitCheckbox::new(checked)
                        .label("Delete data from this device (passwords, history, bookmarks, etc.)")
                        .on_toggle(move |next| delete_local_data.set(next)),
                )
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::End)
                        .spacing(8.0)
                        .margin(Gaps::new(4.0, 0.0, 0.0, 0.0))
                        .child(
                            SyncActionBtn::new("Cancel", SyncBtnTone::Secondary, move |_| {
                                if let Some(cb) = &on_cancel {
                                    cb.call(());
                                }
                            })
                            .key("signout-cancel"),
                        )
                        .child(
                            SyncActionBtn::new("Sign out", SyncBtnTone::Danger, move |_| {
                                if let Some(cb) = &on_confirm {
                                    cb.call(*delete_local_data.peek());
                                }
                            })
                            .key("signout-confirm"),
                        ),
                ),
        )
    }
}

/// Disconnect-Sync-only confirmation modal (`sync-disconnect-dialog-*` in `sync.ftl`).
#[derive(Clone, PartialEq)]
pub struct SyncDisconnectCard {
    pub on_confirm: Option<EventHandler<()>>,
    pub on_cancel: Option<EventHandler<()>>,
    pub key: DiffKey,
}

impl KeyExt for SyncDisconnectCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SyncDisconnectCard {
    pub fn new() -> Self {
        Self {
            on_confirm: None,
            on_cancel: None,
            key: DiffKey::None,
        }
    }

    pub fn on_confirm(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_confirm = Some(handler.into());
        self
    }

    pub fn on_cancel(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_cancel = Some(handler.into());
        self
    }
}

impl Default for SyncDisconnectCard {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for SyncDisconnectCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let on_confirm = self.on_confirm.clone();
        let on_cancel = self.on_cancel.clone();

        sheet_glass().child(
            rect()
                .a11y_role(AccessibilityRole::Dialog)
                .a11y_alt("Disconnect?")
                .width(Size::px(DIALOG_WIDTH))
                .padding(Gaps::new(20.0, 22.0, 18.0, 22.0))
                .spacing(14.0)
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .child(Icon::new("sync-off").size(IconSize::Large).color(text))
                        .child(
                            label()
                                .text("Disconnect?")
                                .font_size(theme.font_sizes.lg)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(text),
                        ),
                )
                .child(
                    label()
                        .width(Size::fill())
                        .text("Zendia will stop syncing your account but won\u{2019}t delete any of your browsing data on this device.")
                        .font_size(theme.font_sizes.sm)
                        .line_height(1.4)
                        .color(muted),
                )
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::End)
                        .spacing(8.0)
                        .margin(Gaps::new(4.0, 0.0, 0.0, 0.0))
                        .child(
                            SyncActionBtn::new("Cancel", SyncBtnTone::Secondary, move |_| {
                                if let Some(cb) = &on_cancel {
                                    cb.call(());
                                }
                            })
                            .key("disconnect-cancel"),
                        )
                        .child(
                            SyncActionBtn::new("Disconnect", SyncBtnTone::Danger, move |_| {
                                if let Some(cb) = &on_confirm {
                                    cb.call(());
                                }
                            })
                            .key("disconnect-confirm"),
                        ),
                ),
        )
    }
}

/// Different-account merge warning modal (`sync-setup-verify-*` in `sync.ftl`).
#[derive(Clone, PartialEq)]
pub struct SyncMergeWarningCard {
    pub warning: SyncMergeWarning,
    pub on_answer: Option<EventHandler<bool>>,
    pub key: DiffKey,
}

impl KeyExt for SyncMergeWarningCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SyncMergeWarningCard {
    pub fn new(warning: SyncMergeWarning) -> Self {
        Self {
            warning,
            on_answer: None,
            key: DiffKey::None,
        }
    }

    pub fn on_answer(mut self, handler: impl Into<EventHandler<bool>>) -> Self {
        self.on_answer = Some(handler.into());
        self
    }
}

impl Component for SyncMergeWarningCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let warn_color = theme.color(ThemeRole::Warning);
        let on_cancel = self.on_answer.clone();
        let on_continue = self.on_answer.clone();

        let body = format!(
            "A different user was previously signed in to sync on this computer. Signing in will merge this browser\u{2019}s bookmarks, passwords and other settings with {}",
            self.warning.email
        );

        sheet_glass().child(
            rect()
                .a11y_role(AccessibilityRole::Dialog)
                .a11y_alt("Merge Warning")
                .width(Size::px(DIALOG_WIDTH))
                .padding(Gaps::new(20.0, 22.0, 18.0, 22.0))
                .spacing(12.0)
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .child(Icon::new("warning").size(IconSize::Large).color(warn_color))
                        .child(
                            label()
                                .text("Merge Warning")
                                .font_size(theme.font_sizes.lg)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(text),
                        ),
                )
                .child(
                    label()
                        .width(Size::fill())
                        .text("Are you sure you want to sign in to sync?")
                        .font_size(theme.font_sizes.sm)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(text),
                )
                .child(
                    label()
                        .width(Size::fill())
                        .text(body)
                        .font_size(theme.font_sizes.sm)
                        .line_height(1.4)
                        .color(muted),
                )
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::End)
                        .spacing(8.0)
                        .margin(Gaps::new(4.0, 0.0, 0.0, 0.0))
                        .child(
                            SyncActionBtn::new("Cancel", SyncBtnTone::Secondary, move |_| {
                                if let Some(cb) = &on_cancel {
                                    cb.call(false);
                                }
                            })
                            .key("merge-cancel"),
                        )
                        .child(
                            SyncActionBtn::new("Continue", SyncBtnTone::Primary, move |_| {
                                if let Some(cb) = &on_continue {
                                    cb.call(true);
                                }
                            })
                            .key("merge-continue"),
                        ),
                ),
        )
    }
}

/// Zen Spaces remote-delete confirmation modal (`zen-workspaces-remote-delete-*` in `zen-workspaces.ftl`).
#[derive(Clone, PartialEq)]
pub struct SyncRemoteSpaceDeleteCard {
    pub prompt: PendingRemoteSpaceDelete,
    pub on_answer: Option<EventHandler<bool>>,
    pub key: DiffKey,
}

impl KeyExt for SyncRemoteSpaceDeleteCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SyncRemoteSpaceDeleteCard {
    pub fn new(prompt: PendingRemoteSpaceDelete) -> Self {
        Self {
            prompt,
            on_answer: None,
            key: DiffKey::None,
        }
    }

    pub fn on_answer(mut self, handler: impl Into<EventHandler<bool>>) -> Self {
        self.on_answer = Some(handler.into());
        self
    }
}

impl Component for SyncRemoteSpaceDeleteCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let danger = theme.color(ThemeRole::Danger);
        let on_keep = self.on_answer.clone();
        let on_delete = self.on_answer.clone();

        let body = format!(
            "{} was deleted on another device. Delete it here too? Keeping it will restore it on your other devices.",
            self.prompt.space_name
        );

        sheet_glass().child(
            rect()
                .a11y_role(AccessibilityRole::Dialog)
                .a11y_alt("Delete Synced Space?")
                .width(Size::px(DIALOG_WIDTH))
                .padding(Gaps::new(20.0, 22.0, 18.0, 22.0))
                .spacing(14.0)
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .child(Icon::new("delete").size(IconSize::Large).color(danger))
                        .child(
                            label()
                                .text("Delete Synced Space?")
                                .font_size(theme.font_sizes.lg)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(text),
                        ),
                )
                .child(
                    label()
                        .width(Size::fill())
                        .text(body)
                        .font_size(theme.font_sizes.sm)
                        .line_height(1.4)
                        .color(muted),
                )
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::End)
                        .spacing(8.0)
                        .margin(Gaps::new(4.0, 0.0, 0.0, 0.0))
                        .child(
                            SyncActionBtn::new("Keep Space", SyncBtnTone::Secondary, move |_| {
                                if let Some(cb) = &on_keep {
                                    cb.call(false);
                                }
                            })
                            .key("rspace-keep"),
                        )
                        .child(
                            SyncActionBtn::new("Delete Space", SyncBtnTone::Danger, move |_| {
                                if let Some(cb) = &on_delete {
                                    cb.call(true);
                                }
                            })
                            .key("rspace-delete"),
                        ),
                ),
        )
    }
}

/// Window-root overlay rendering the Account popover and Sync confirmation dialogs at [`POPUP_OVERLAY_LEVEL`].
#[derive(Clone, PartialEq)]
pub struct SyncOverlayLayer;

impl Component for SyncOverlayLayer {
    fn render(&self) -> impl IntoElement {
        let core = try_use_core();
        let sync_ui = try_use_sync_ui_state();
        let theme = use_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let mut viewport = use_state(|| (1400.0_f32, 900.0_f32));

        let popover_open = sync_ui.is_some_and(|ui| *ui.account_menu_open.read());
        // Stays mounted while its glass dematerializes after closing.
        let popover_mounted = crate::ui::kit::liquid::use_glass_linger(popover_open);
        let active_dialog = sync_ui.and_then(|ui| *ui.active_dialog.read());
        let anchor_rect = sync_ui.and_then(|ui| *ui.anchor_rect.read());
        let shown_dialog = use_last_some(&active_dialog);

        let mut dialog_scrim = use_spring_spec(
            if active_dialog.is_some() { 1.0 } else { 0.0 },
            glass_motion::MORPH_OPEN,
        );
        let mut dialog_target = use_state(|| active_dialog.is_some());
        if *dialog_target.peek() != active_dialog.is_some() {
            dialog_target.set(active_dialog.is_some());
            let spec = if active_dialog.is_some() {
                glass_motion::MORPH_OPEN
            } else {
                glass_motion::MORPH_CLOSE
            };
            dialog_scrim.spec(spec.motion(reduce_motion));
            dialog_scrim.set(if active_dialog.is_some() { 1.0 } else { 0.0 }, false, None);
        }
        let scrim_strength = dialog_scrim.value().clamp(0.0, 1.0);

        if !popover_mounted && shown_dialog.is_none() && scrim_strength <= 0.01 {
            return rect().into_element();
        }

        let (sync_state, service_stopped, active_tab_url, active_tab_title) = core
            .as_ref()
            .map(|c| {
                use crate::ui::core_view::SliceMask;
                let m = c.read_slices(SliceMask::SETTINGS | SliceMask::PANELS | SliceMask::TABS);
                let stopped = m
                    .services
                    .iter()
                    .find(|s| s.service == ServiceId::SyncServer)
                    .is_some_and(|s| s.status.is_down());
                let active_tab = m.active_tab.and_then(|id| m.tab(id));
                let is_priv = active_tab.is_some_and(|t| m.private_tabs.contains(&t.id)) || m.is_private_window();
                let (url, title) = match active_tab {
                    Some(t) if !is_priv => (Some(t.url.clone()), Some(t.display_title())),
                    _ => (None, None),
                };
                (m.sync.clone(), stopped, url, title)
            })
            .unwrap_or_default();

        let (vw, vh) = *viewport.read();

        let popover_el = popover_mounted.then(|| {
            let (left, top_opt, bottom_opt) = match anchor_rect {
                Some((ax, ay, aw, ah)) => {
                    let x = (ax + aw - POPOVER_WIDTH).clamp(10.0, (vw - POPOVER_WIDTH - 10.0).max(10.0));
                    if ay > vh * 0.55 {
                        (x, None, Some((vh - ay + 8.0).clamp(10.0, (vh - 80.0).max(10.0))))
                    } else {
                        (x, Some((ay + ah + 8.0).clamp(10.0, (vh - 120.0).max(10.0))), None)
                    }
                }
                None => ((vw - POPOVER_WIDTH - 16.0).max(10.0), Some(46.0), None),
            };
            let mut pos = Position::new_absolute().left(left);
            if let Some(t) = top_opt {
                pos = pos.top(t);
            }
            if let Some(b) = bottom_opt {
                pos = pos.bottom(b);
            }
            let close_ui = sync_ui;
            rect()
                .key("sync-account-popover-backdrop")
                .position(Position::new_absolute().left(0.0).top(0.0))
                .width(Size::percent(100.0))
                .height(Size::percent(100.0))
                .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
                // Only an open popover catches clicks outside it; while it fades out, clicks go through.
                .interactive(if popover_open {
                    Interactive::Yes
                } else {
                    Interactive::No
                })
                .on_mouse_down(move |e: Event<MouseEventData>| {
                    e.stop_propagation();
                    if let Some(mut ui) = close_ui {
                        ui.close_account_menu();
                    }
                })
                .child(
                    rect().position(pos).child(
                        AccountMenuPopoverCard::new(sync_state.clone())
                            .shown(popover_open)
                            .service_stopped(service_stopped)
                            .active_tab(active_tab_url, active_tab_title)
                            .on_close(move |_| {
                                if let Some(mut ui) = close_ui {
                                    ui.close_account_menu();
                                }
                            })
                            .key("sync-account-popover-card"),
                    ),
                )
        });

        let dialog_open = active_dialog.is_some();
        let scrim_alpha = match theme.scheme {
            ResolvedScheme::Dark => 0.48,
            ResolvedScheme::Light => 0.24,
        } * scrim_strength;

        let dialog_card: Option<Element> = shown_dialog.and_then(|kind| {
            let core_c = core.clone();
            let ui_c = sync_ui;
            match kind {
                SyncDialogKind::SignOut => Some(
                    PopupPresence::centered(dialog_open)
                        .child(
                            SyncSignOutCard::new(sync_state.email.clone())
                                .on_confirm(move |delete_local_data| {
                                    if let Some(mut ui) = ui_c {
                                        ui.close_dialog();
                                    }
                                    if let Some(c) = &core_c {
                                        c.invoke_or_log(Command::AccountSignOut { delete_local_data });
                                    }
                                })
                                .on_cancel(move |_| {
                                    if let Some(mut ui) = ui_c {
                                        ui.close_dialog();
                                    }
                                })
                                .key("sync-dialog-signout"),
                        )
                        .into_element(),
                ),
                SyncDialogKind::Disconnect => Some(
                    PopupPresence::centered(dialog_open)
                        .child(
                            SyncDisconnectCard::new()
                                .on_confirm(move |_| {
                                    if let Some(mut ui) = ui_c {
                                        ui.close_dialog();
                                    }
                                    if let Some(c) = &core_c {
                                        c.invoke_or_log(Command::SyncDisconnect);
                                    }
                                })
                                .on_cancel(move |_| {
                                    if let Some(mut ui) = ui_c {
                                        ui.close_dialog();
                                    }
                                })
                                .key("sync-dialog-disconnect"),
                        )
                        .into_element(),
                ),
                SyncDialogKind::MergeWarning => sync_state.pending_merge_warning.clone().map(|warning| {
                    let req_id = warning.request_id;
                    PopupPresence::centered(dialog_open)
                        .child(
                            SyncMergeWarningCard::new(warning)
                                .on_answer(move |allow| {
                                    if let Some(mut ui) = ui_c {
                                        ui.close_dialog();
                                    }
                                    if let Some(c) = &core_c {
                                        c.invoke_or_log(Command::AccountConfirmLink {
                                            request_id: req_id,
                                            allow,
                                        });
                                    }
                                })
                                .key(format!("sync-dialog-merge-{req_id}")),
                        )
                        .into_element()
                }),
                SyncDialogKind::RemoteSpaceDelete => sync_state.pending_remote_space_delete.clone().map(|prompt| {
                    let uuid = prompt.space_uuid.clone();
                    let uuid_key = format!("sync-dialog-rspace-{uuid}");
                    PopupPresence::centered(dialog_open)
                        .child(
                            SyncRemoteSpaceDeleteCard::new(prompt)
                                .on_answer(move |delete| {
                                    if let Some(mut ui) = ui_c {
                                        ui.close_dialog();
                                    }
                                    if let Some(c) = &core_c {
                                        c.invoke_or_log(Command::SyncConfirmRemoteSpaceDelete {
                                            space_uuid: uuid.clone(),
                                            delete,
                                        });
                                    }
                                })
                                .key(uuid_key),
                        )
                        .into_element()
                }),
            }
        });

        let dialog_el = dialog_card.map(|card| {
            let ui_bd = sync_ui;
            let core_bd = core.clone();
            let pending_merge_id = sync_state.pending_merge_warning.as_ref().map(|w| w.request_id);
            rect()
                .key("sync-dialog-backdrop")
                .position(Position::new_absolute().left(0.0).top(0.0))
                .width(Size::percent(100.0))
                .height(Size::percent(100.0))
                .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
                .interactive(if dialog_open { Interactive::Yes } else { Interactive::No })
                .background(Color::from_argb((scrim_alpha * 255.0).round() as u8, 0, 0, 0))
                .main_align(Alignment::center())
                .cross_align(Alignment::center())
                .on_mouse_down(move |e: Event<MouseEventData>| {
                    e.stop_propagation();
                    if !dialog_open {
                        return;
                    }
                    if active_dialog == Some(SyncDialogKind::MergeWarning)
                        && let (Some(c), Some(req_id)) = (&core_bd, pending_merge_id)
                    {
                        c.invoke_or_log(Command::AccountConfirmLink {
                            request_id: req_id,
                            allow: false,
                        });
                    }
                    if let Some(mut ui) = ui_bd {
                        ui.close_dialog();
                    }
                })
                .on_mouse_up(|e: Event<MouseEventData>| e.stop_propagation())
                .on_wheel(|e: Event<WheelEventData>| e.stop_propagation())
                .child(card)
        });

        rect()
            .position(Position::new_absolute().left(0.0).top(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            // Inert while nothing is open, so a closing popover or dialog lets clicks through. Freya makes a whole
            // subtree inert with its root, so this can't be `No` while the popover or a dialog is open.
            .interactive(if popover_open || dialog_open {
                Interactive::Yes
            } else {
                Interactive::No
            })
            .on_sized(move |e: Event<SizedEventData>| {
                let next = (e.area.width().max(320.0), e.area.height().max(240.0));
                if *viewport.peek() != next {
                    viewport.set(next);
                }
            })
            .maybe_child(popover_el)
            .maybe_child(dialog_el)
            .into_element()
    }
}
