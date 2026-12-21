/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The Library's Synced Tabs section (`syncedTabs.ftl`): view, search, open, and remotely close tabs open on other
//! connected Firefox / Zendia devices.

use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::{
    AnimatedIcon, DEFAULT_OVERSCAN_PX, Icon, IconSize, KitTooltip, build_prefix_tops, compute_variable_window,
    mix_color, use_interactive_feedback,
};
use crate::ui::library::nav::{LibraryCursorRing, LibraryNavLayout, LibraryNavRow, use_library_nav};
use crate::ui::library::search::LibrarySearchBar;
use crate::ui::liquid_glass::Corners;
use crate::ui::sync::{SyncActionBtn, SyncBtnTone, format_relative_sync_time};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::collections::HashSet;
use std::rc::Rc;
use zendia_browser_core::commands::Command;
use zendia_browser_core::history::format_display_url;
use zendia_browser_core::library::LibrarySection;
use zendia_browser_core::settings::SettingsGroupId;
use zendia_browser_core::sync::{SyncAccountStatus, SyncedDeviceTabs, SyncedRemoteTab};

/// Width of the Synced Tabs section body next to the Library rail.
pub const WIDTH: f32 = 340.0;

#[derive(Clone, PartialEq)]
pub struct SyncedTabsSection;

impl Component for SyncedTabsSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let query = use_state(String::new);
        let collapsed_devices = use_state(HashSet::<String>::new);
        let scroll = use_scroll_controller(ScrollConfig::default);
        let mut viewport_height = use_state(|| 480.0f32);
        let sync_btn_fb = use_interactive_feedback(true);
        let sync_btn_liquid = use_liquid_press(true);

        let sync = {
            let model = core.model().read();
            model.sync.clone()
        };
        let q = query.read().trim().to_ascii_lowercase();

        // Filter remote devices & tabs by search query.
        let filtered_devices: Vec<SyncedDeviceTabs> = sync
            .synced_tabs
            .iter()
            .filter_map(|dev| {
                let dev_matches = q.is_empty() || dev.device_name.to_ascii_lowercase().contains(&q);
                let tabs: Vec<SyncedRemoteTab> = dev
                    .tabs
                    .iter()
                    .filter(|t| {
                        dev_matches
                            || t.title.to_ascii_lowercase().contains(&q)
                            || t.url.to_ascii_lowercase().contains(&q)
                    })
                    .cloned()
                    .collect();
                if q.is_empty() || !tabs.is_empty() {
                    let mut copy = dev.clone();
                    copy.tabs = tabs;
                    Some(copy)
                } else {
                    None
                }
            })
            .collect();

        // Register rows for Library vim/keyboard navigation (`synced-tab:<device_id>\0<url>`).
        let collapsed_snapshot = collapsed_devices.read().clone();
        let mut nav_rows: Vec<LibraryNavRow> = Vec::new();
        for dev in &filtered_devices {
            if collapsed_snapshot.contains(&dev.device_id) {
                continue;
            }
            for tab in &dev.tabs {
                let row_key = format!("synced-tab:{}\0{}", dev.device_id, tab.url);
                nav_rows.push(LibraryNavRow::new(
                    row_key,
                    Some(Command::TabNew {
                        url: Some(tab.url.clone()),
                        after: None,
                        activate: true,
                    }),
                ));
            }
        }
        let cursor = use_library_nav(LibrarySection::SyncedTabs, LibraryNavLayout::List, nav_rows);

        let text_color = theme.color(ThemeRole::Text);
        let muted_color = theme.color(ThemeRole::TextMuted);
        let accent = theme.color(ThemeRole::Accent);

        let can_sync_now = sync.status == SyncAccountStatus::SignedIn && sync.sync_enabled && !sync.syncing;
        let sync_core = core.clone();
        let sync_now_btn = KitTooltip::new(if sync.syncing { "Syncing\u{2026}" } else { "Sync Now" }).child(
            sync_btn_liquid.attach(
                rect()
                    .child(sync_btn_liquid.lift(Corners::Fixed(8.0)))
                    .a11y_focusable(can_sync_now)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt("Sync Now")
                    .width(Size::px(30.0))
                    .height(Size::px(30.0))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(sync_btn_fb.background(
                        Color::TRANSPARENT,
                        theme.color(ThemeRole::Hover),
                        theme.color(ThemeRole::Selection),
                    ))
                    .center()
                    .cursor(if can_sync_now {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    })
                    .on_pointer_over(sync_btn_fb.on_pointer_over())
                    .on_pointer_out(sync_btn_fb.on_pointer_out())
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        if can_sync_now {
                            sync_core.invoke_or_log(Command::SyncNow);
                        }
                    })
                    .child(if sync.syncing {
                        AnimatedIcon::new("sync")
                            .size(IconSize::Regular)
                            .color(accent)
                            .active(true)
                            .into_element()
                    } else {
                        Icon::new("sync")
                            .size(IconSize::Regular)
                            .color(muted_color)
                            .into_element()
                    }),
                Some(sync_btn_fb),
            ),
        );

        let header = rect()
            .width(Size::fill())
            .padding(Gaps::new(14.0, 14.0, 8.0, 14.0))
            .spacing(10.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .child(
                                Icon::new("synced-tabs")
                                    .size(IconSize::Large)
                                    .duotone(true)
                                    .color(text_color),
                            )
                            .child(
                                label()
                                    .text("Synced Tabs")
                                    .font_size(16.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(text_color),
                            ),
                    )
                    .maybe_child((sync.status == SyncAccountStatus::SignedIn).then_some(sync_now_btn)),
            )
            .maybe_child(
                (sync.status == SyncAccountStatus::SignedIn && sync.sync_enabled && sync.engines.tabs)
                    .then(|| LibrarySearchBar::new("Search synced tabs", query)),
            );

        let body: Element = match sync.status {
            SyncAccountStatus::NotConfigured | SyncAccountStatus::SignedOut => {
                let signin_core = core.clone();
                empty_state_card(
                    "synced-tabs",
                    "Want to see your tabs from other devices here?",
                    "View a list of tabs from your other devices.",
                    "Sign in to sync",
                    move |_| {
                        signin_core.invoke_or_log(Command::AccountSignIn {
                            entrypoint: Some("synced-tabs".to_string()),
                        });
                    },
                    &theme,
                )
            }
            SyncAccountStatus::NotVerified => {
                let verify_core = core.clone();
                empty_state_card(
                    "warning",
                    "Your account needs to be verified.",
                    "Check your email inbox to finish setting up your Mozilla account.",
                    "Verify Account",
                    move |_| {
                        verify_core.invoke_or_log(Command::AccountReconnect);
                    },
                    &theme,
                )
            }
            SyncAccountStatus::LoginFailed => {
                let reauth_core = core.clone();
                empty_state_card(
                    "warning",
                    "You\u{2019}re signed out",
                    "Sign back in to reconnect and see tabs open on your other devices.",
                    "Sign in",
                    move |_| {
                        reauth_core.invoke_or_log(Command::AccountReconnect);
                    },
                    &theme,
                )
            }
            SyncAccountStatus::SignedIn if !sync.sync_enabled || !sync.engines.tabs => {
                let settings_core = core.clone();
                let sync_off = !sync.sync_enabled;
                empty_state_card(
                    "sync-off",
                    "Turn on tab syncing to view a list of tabs from your other devices.",
                    "Open Sync settings to enable syncing open tabs across your connected devices.",
                    if sync_off { "Turn on sync" } else { "Open Sync settings" },
                    move |_| {
                        if sync_off {
                            settings_core.invoke_or_log(Command::SyncTurnOn);
                        } else {
                            settings_core.invoke_or_log(Command::SettingsOpen {
                                group: Some(SettingsGroupId::Sync),
                            });
                        }
                    },
                    &theme,
                )
            }
            SyncAccountStatus::SignedIn if sync.synced_tabs.is_empty() => {
                let connect_core = core.clone();
                empty_state_card(
                    "device-phone",
                    "No other devices synced yet",
                    "Sign in to Zendia or Firefox on another computer or phone to see its open tabs here.",
                    "Connect Another Device",
                    move |_| {
                        connect_core.invoke_or_log(Command::SyncManageDevices);
                    },
                    &theme,
                )
            }
            SyncAccountStatus::SignedIn if filtered_devices.is_empty() => rect()
                .width(Size::fill())
                .padding(Gaps::new(32.0, 18.0, 24.0, 18.0))
                .cross_align(Alignment::center())
                .spacing(6.0)
                .child(Icon::new("search").size(IconSize::Display(28)).color(muted_color))
                .child(
                    label()
                        .text("No matching synced tabs")
                        .font_size(13.5)
                        .font_weight(FontWeight::MEDIUM)
                        .color(text_color),
                )
                .into_element(),
            SyncAccountStatus::SignedIn => {
                let mut flat_rows: Vec<SyncedFlatRow> = Vec::new();
                let mut flat_heights: Vec<f32> = Vec::new();
                for dev in filtered_devices {
                    let is_collapsed = collapsed_snapshot.contains(&dev.device_id);
                    let open_all_urls: Vec<String> = dev.tabs.iter().map(|t| t.url.clone()).collect();
                    flat_rows.push(SyncedFlatRow::Header {
                        device_id: dev.device_id.clone(),
                        device_name: dev.device_name.clone(),
                        device_icon: dev.device_type.icon_name(),
                        tab_count: dev.tabs.len(),
                        last_modified: (dev.last_modified_secs > 0).then_some(dev.last_modified_secs),
                        collapsed: is_collapsed,
                        open_all_urls,
                    });
                    flat_heights.push(48.0);
                    if !is_collapsed {
                        if dev.tabs.is_empty() {
                            flat_rows.push(SyncedFlatRow::Empty {
                                device_id: dev.device_id.clone(),
                            });
                            flat_heights.push(26.0);
                        } else {
                            for (idx, tab) in dev.tabs.iter().enumerate() {
                                flat_rows.push(SyncedFlatRow::Tab {
                                    device_id: dev.device_id.clone(),
                                    device_name: dev.device_name.clone(),
                                    close_capable: dev.close_tab_capable,
                                    idx,
                                    title: if tab.title.trim().is_empty() {
                                        format_display_url(&tab.url)
                                    } else {
                                        tab.title.clone()
                                    },
                                    url: tab.url.clone(),
                                    display_url: format_display_url(&tab.url),
                                });
                                flat_heights.push(50.0);
                            }
                        }
                    }
                }
                let prefix_tops = Rc::new(build_prefix_tops(flat_heights));
                let rows = Rc::new(flat_rows);
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .on_sized(move |e: Event<SizedEventData>| {
                        let h = e.area.height();
                        if (*viewport_height.peek() - h).abs() > 1.0 {
                            viewport_height.set(h);
                        }
                    })
                    .child(
                        ScrollView::new_controlled(scroll)
                            .width(Size::fill())
                            .height(Size::fill())
                            .child(SyncedTabsVirtualList {
                                rows,
                                prefix_tops,
                                scroll,
                                viewport_height: *viewport_height.read(),
                                cursor,
                                collapsed_devices,
                                muted_color,
                            }),
                    )
                    .into_element()
            }
        };

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .child(header)
            .child(body)
    }
}

#[derive(Clone, PartialEq)]
enum SyncedFlatRow {
    Header {
        device_id: String,
        device_name: String,
        device_icon: &'static str,
        tab_count: usize,
        last_modified: Option<u64>,
        collapsed: bool,
        open_all_urls: Vec<String>,
    },
    Empty {
        device_id: String,
    },
    Tab {
        device_id: String,
        device_name: String,
        close_capable: bool,
        idx: usize,
        title: String,
        url: String,
        display_url: String,
    },
}

#[derive(Clone, PartialEq)]
struct SyncedTabsVirtualList {
    rows: Rc<Vec<SyncedFlatRow>>,
    prefix_tops: Rc<Vec<f32>>,
    scroll: ScrollController,
    viewport_height: f32,
    cursor: Option<String>,
    collapsed_devices: State<HashSet<String>>,
    muted_color: Color,
}

impl Component for SyncedTabsVirtualList {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let (_, scroll_y): (i32, i32) = self.scroll.into();
        let win = compute_variable_window(&self.prefix_tops, scroll_y, self.viewport_height, DEFAULT_OVERSCAN_PX);
        let mut slice = rect().width(Size::fill());
        for idx in win.range {
            match &self.rows[idx] {
                SyncedFlatRow::Header {
                    device_id,
                    device_name,
                    device_icon,
                    tab_count,
                    last_modified,
                    collapsed,
                    open_all_urls,
                } => {
                    let dev_id_toggle = device_id.clone();
                    let mut collapsed_devices = self.collapsed_devices;
                    let urls = open_all_urls.clone();
                    let open_all_core = core.clone();
                    slice = slice.child(
                        rect()
                            .key(format!("synced-hdr-slot-{device_id}"))
                            .width(Size::fill())
                            .height(Size::px(48.0))
                            .child(SyncedDeviceHeader {
                                device_name: device_name.clone(),
                                device_icon,
                                tab_count: *tab_count,
                                last_modified: *last_modified,
                                collapsed: *collapsed,
                                on_toggle: EventHandler::new(move |_| {
                                    let mut set = collapsed_devices.write();
                                    if !set.remove(&dev_id_toggle) {
                                        set.insert(dev_id_toggle.clone());
                                    }
                                }),
                                on_open_all: (!urls.is_empty()).then(|| {
                                    EventHandler::new(move |_| {
                                        for url in &urls {
                                            open_all_core.invoke_or_log(Command::TabNew {
                                                url: Some(url.clone()),
                                                after: None,
                                                activate: false,
                                            });
                                        }
                                    })
                                }),
                                key: DiffKey::from(&format!("synced-dev-hdr-{device_id}")),
                            }),
                    );
                }
                SyncedFlatRow::Empty { device_id } => {
                    slice = slice.child(
                        rect()
                            .key(format!("synced-dev-empty-{device_id}"))
                            .width(Size::fill())
                            .height(Size::px(26.0))
                            .padding(Gaps::new(4.0, 16.0, 10.0, 32.0))
                            .child(label().text("No open tabs").font_size(12.0).color(self.muted_color)),
                    );
                }
                SyncedFlatRow::Tab {
                    device_id,
                    device_name,
                    close_capable,
                    idx: tab_idx,
                    title,
                    url,
                    display_url,
                } => {
                    let row_key = format!("synced-tab:{device_id}\0{url}");
                    let focused = self.cursor.as_deref() == Some(row_key.as_str());
                    let open_core = core.clone();
                    let close_core = core.clone();
                    let copy_core = core.clone();
                    let tab_url = url.clone();
                    let tab_url_close = url.clone();
                    let tab_url_copy = url.clone();
                    let dev_id_close = device_id.clone();
                    slice = slice.child(
                        rect()
                            .key(format!("synced-tab-slot-{device_id}-{tab_idx}"))
                            .width(Size::fill())
                            .height(Size::px(50.0))
                            .padding(Gaps::new(0.0, 0.0, 2.0, 0.0))
                            .child(SyncedTabRow {
                                row_key,
                                title: title.clone(),
                                display_url: display_url.clone(),
                                device_name: device_name.clone(),
                                close_capable: *close_capable,
                                focused,
                                on_open: EventHandler::new(move |_| {
                                    open_core.invoke_or_log(Command::TabNew {
                                        url: Some(tab_url.clone()),
                                        after: None,
                                        activate: true,
                                    });
                                }),
                                on_copy: EventHandler::new(move |_| {
                                    copy_core.invoke_or_log(Command::PageCopyLink {
                                        url: tab_url_copy.clone(),
                                    });
                                }),
                                on_close_remote: close_capable.then(|| {
                                    EventHandler::new(move |_| {
                                        close_core.invoke_or_log(Command::TabCloseOnDevice {
                                            device_id: dev_id_close.clone(),
                                            url: tab_url_close.clone(),
                                        });
                                    })
                                }),
                                key: DiffKey::from(&format!("synced-tab-row-{device_id}-{tab_idx}")),
                            }),
                    );
                }
            }
        }
        rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 10.0, 16.0, 10.0))
            .maybe_child((win.top_spacer > 0.0).then(|| {
                rect()
                    .width(Size::fill())
                    .height(Size::px(win.top_spacer))
            }))
            .child(slice)
            .maybe_child((win.bottom_spacer > 0.0).then(|| {
                rect()
                    .width(Size::fill())
                    .height(Size::px(win.bottom_spacer))
            }))
    }
}

fn empty_state_card(
    icon: &'static str,
    title: &'static str,
    subtitle: &'static str,
    button_label: &'static str,
    on_press: impl FnMut(()) + 'static,
    theme: &crate::ui::theme::ResolvedTheme,
) -> Element {
    let text = theme.color(ThemeRole::Text);
    let muted = theme.color(ThemeRole::TextMuted);

    rect()
        .width(Size::fill())
        .height(Size::flex(1.0))
        .padding(Gaps::new(28.0, 22.0, 28.0, 22.0))
        .main_align(Alignment::center())
        .cross_align(Alignment::center())
        .spacing(12.0)
        .child(Icon::new(icon).size(IconSize::Display(36)).duotone(true).color(muted))
        .child(
            label()
                .width(Size::fill())
                .text(title)
                .text_align(TextAlign::Center)
                .font_size(14.5)
                .font_weight(FontWeight::SEMI_BOLD)
                .color(text),
        )
        .child(
            label()
                .width(Size::fill())
                .text(subtitle)
                .text_align(TextAlign::Center)
                .font_size(12.5)
                .line_height(1.4)
                .color(muted),
        )
        .child(SyncActionBtn::new(button_label, SyncBtnTone::Primary, on_press).key("synced-tabs-empty-cta"))
        .into_element()
}

#[derive(Clone, PartialEq)]
struct SyncedDeviceHeader {
    device_name: String,
    device_icon: &'static str,
    tab_count: usize,
    last_modified: Option<u64>,
    collapsed: bool,
    on_toggle: EventHandler<()>,
    on_open_all: Option<EventHandler<()>>,
    key: DiffKey,
}

impl KeyExt for SyncedDeviceHeader {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SyncedDeviceHeader {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let open_fb = use_interactive_feedback(true);

        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let accent = theme.color(ThemeRole::Accent);
        let on_toggle = self.on_toggle.clone();
        let on_open_all = self.on_open_all.clone();

        let sub = match self.last_modified {
            Some(ts) => format!("{} \u{00B7} {}", self.tab_count, format_relative_sync_time(Some(ts))),
            None => format!("{} tabs", self.tab_count),
        };

        rect()
            .width(Size::fill())
            .margin(Gaps::new(8.0, 0.0, 2.0, 0.0))
            .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .background(feedback.background(
                Color::TRANSPARENT,
                theme.color(ThemeRole::Hover),
                theme.color(ThemeRole::Selection),
            ))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_toggle.call(());
            })
            .child(
                Icon::new(if self.collapsed {
                    "chevron-right"
                } else {
                    "chevron-down"
                })
                .size(IconSize::Small)
                .color(muted),
            )
            .child(Icon::new(self.device_icon).size(IconSize::Regular).color(text))
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(1.0)
                    .child(
                        label()
                            .width(Size::fill())
                            .text(self.device_name.clone())
                            .font_size(13.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(text)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(
                        label()
                            .width(Size::fill())
                            .text(sub)
                            .font_size(11.0)
                            .color(muted)
                            .max_lines(1),
                    ),
            )
            .maybe_child(on_open_all.map(|cb| {
                KitTooltip::new("Open All in Tabs").child(
                    rect()
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt("Open All in Tabs")
                        .padding(Gaps::new(3.0, 7.0, 3.0, 7.0))
                        .corner_radius(CornerRadius::new_all(6.0))
                        .background(open_fb.background(
                            Color::TRANSPARENT,
                            mix_color(Color::TRANSPARENT, accent, 0.16),
                            mix_color(Color::TRANSPARENT, accent, 0.28),
                        ))
                        .cursor(CursorIcon::Pointer)
                        .on_pointer_over(open_fb.on_pointer_over())
                        .on_pointer_out(open_fb.on_pointer_out())
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            cb.call(());
                        })
                        .child(
                            label()
                                .text("Open all")
                                .font_size(11.0)
                                .font_weight(FontWeight::MEDIUM)
                                .color(accent)
                                .max_lines(1),
                        ),
                )
            }))
    }
}

#[derive(Clone, PartialEq)]
struct SyncedTabRow {
    row_key: String,
    title: String,
    display_url: String,
    device_name: String,
    close_capable: bool,
    focused: bool,
    on_open: EventHandler<()>,
    on_copy: EventHandler<()>,
    on_close_remote: Option<EventHandler<()>>,
    key: DiffKey,
}

impl KeyExt for SyncedTabRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SyncedTabRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let copy_fb = use_interactive_feedback(true);
        let close_fb = use_interactive_feedback(true);

        let hovered = feedback.is_hovered();
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let danger = theme.color(ThemeRole::Danger);
        let on_open = self.on_open.clone();
        let on_copy = self.on_copy.clone();
        let on_close_remote = self.on_close_remote.clone();
        let close_tip = format!("Close tab in {}", self.device_name);

        let show_actions = hovered || self.focused;

        let row = liquid.attach(
            rect()
                .child(liquid.lift_in(Corners::Fixed(8.0), Gaps::new(7.0, 8.0, 7.0, 10.0)))
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.title.clone())
                .width(Size::fill())
                .padding(Gaps::new(7.0, 8.0, 7.0, 10.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(feedback.background(
                    Color::TRANSPARENT,
                    theme.color(ThemeRole::Hover),
                    theme.color(ThemeRole::Selection),
                ))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(9.0)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_open.call(());
                })
                .child(
                    rect()
                        .width(Size::px(22.0))
                        .height(Size::px(22.0))
                        .corner_radius(CornerRadius::new_all(6.0))
                        .background(theme.color(ThemeRole::SurfaceRaised))
                        .center()
                        .child(Icon::new("globe").size(IconSize::Small).color(muted)),
                )
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .spacing(1.5)
                        .child(
                            label()
                                .width(Size::fill())
                                .text(self.title.clone())
                                .font_size(12.5)
                                .font_weight(FontWeight::MEDIUM)
                                .color(text)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .child(
                            label()
                                .width(Size::fill())
                                .text(self.display_url.clone())
                                .font_size(11.0)
                                .color(muted)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        ),
                )
                .maybe_child(show_actions.then(|| {
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(3.0)
                        .child(
                            KitTooltip::new("Copy link").child(
                                rect()
                                    .a11y_focusable(true)
                                    .a11y_role(AccessibilityRole::Button)
                                    .a11y_alt("Copy link")
                                    .width(Size::px(24.0))
                                    .height(Size::px(24.0))
                                    .corner_radius(CornerRadius::new_all(6.0))
                                    .background(copy_fb.background(
                                        Color::TRANSPARENT,
                                        theme.color(ThemeRole::Selection),
                                        theme.color(ThemeRole::Selection),
                                    ))
                                    .center()
                                    .cursor(CursorIcon::Pointer)
                                    .on_pointer_over(copy_fb.on_pointer_over())
                                    .on_pointer_out(copy_fb.on_pointer_out())
                                    .on_press(move |e: Event<PressEventData>| {
                                        e.stop_propagation();
                                        on_copy.call(());
                                    })
                                    .child(Icon::new("copy").size(IconSize::Small).color(muted)),
                            ),
                        )
                        .maybe_child((self.close_capable && on_close_remote.is_some()).then(|| {
                            let cb = on_close_remote.clone().unwrap();
                            KitTooltip::new(close_tip).child(
                                rect()
                                    .a11y_focusable(true)
                                    .a11y_role(AccessibilityRole::Button)
                                    .a11y_alt("Close tab on remote device")
                                    .width(Size::px(24.0))
                                    .height(Size::px(24.0))
                                    .corner_radius(CornerRadius::new_all(6.0))
                                    .background(close_fb.background(
                                        Color::TRANSPARENT,
                                        mix_color(Color::TRANSPARENT, danger, 0.18),
                                        mix_color(Color::TRANSPARENT, danger, 0.30),
                                    ))
                                    .center()
                                    .cursor(CursorIcon::Pointer)
                                    .on_pointer_over(close_fb.on_pointer_over())
                                    .on_pointer_out(close_fb.on_pointer_out())
                                    .on_press(move |e: Event<PressEventData>| {
                                        e.stop_propagation();
                                        cb.call(());
                                    })
                                    .child(Icon::new("close").size(IconSize::Small).color(danger)),
                            )
                        }))
                })),
            Some(feedback),
        );

        LibraryCursorRing::new(self.focused, row)
            .corner_radius(8.0)
            .row_key(self.row_key.clone())
    }
}
