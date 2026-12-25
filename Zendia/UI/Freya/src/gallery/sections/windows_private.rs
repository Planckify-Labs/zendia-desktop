/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Gallery section showcasing Multi-Window, Private Window, Close/Quit Warning modals, and Recently Closed Windows
//! menu surfaces.

use crate::gallery::registry::GalleryCore;
use crate::gallery::sections::{demo_card, gallery_sample_model, glass_backdrop, state_caption};
use crate::ui::chrome::menus::ContextMenuCard;
use crate::ui::chrome::{CloseWarningCard, PrivateWindowBadge, PrivateWindowEmptySurface, WindowShell};
use crate::ui::core_view::use_provide_core_for_window;
use crate::ui::startup_notice::{StartupNotice, StartupNoticeCard};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::menus::{
    APP_MENU_GROUPS, PageContextMenuKind, PageContextMenuRequest, ResolvedMenuItem, build_app_menu,
    build_page_context_menu,
};
use zendia_browser_core::model::{Space, SpaceGradient, SpaceId, Tab, TabId, TabKind, ToolbarLayout, Window, WindowId};
use zendia_browser_core::stub::StubBackend;
use zendia_browser_core::windows::{CloseWarningKind, CloseWarningPrompt, ClosedWindowEntry, quit_shortcut_label};
use zendia_keymap::KeyTable;

#[derive(Clone)]
pub struct WindowsPrivateSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for WindowsPrivateSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for WindowsPrivateSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl WindowsPrivateSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

impl Component for WindowsPrivateSection {
    fn render_key(&self) -> DiffKey {
        self.key.clone().or(DiffKey::from(&self.state_id))
    }

    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let last_action = use_state(|| "Click any button to test interactive response.".to_string());
        let key_table = use_hook(KeyTable::standard);

        let content: Element = match self.state_id.as_str() {
            "private-window" => PrivateWindowPreview { scheme: theme.scheme }.into_element(),
            "close-tabs-dialog" => render_close_tabs_state(&theme, last_action),
            "quit-shortcut-dialog" => render_quit_shortcut_state(&theme, last_action),
            "startup-notice" => render_startup_notice_state(&theme, last_action),
            "closed-windows-menu" => render_closed_windows_menu_state(&theme, &key_table),
            _ => PrivateWindowPreview { scheme: theme.scheme }.into_element(),
        };

        ScrollView::new().width(Size::fill()).height(Size::fill()).child(
            rect()
                .width(Size::fill())
                .padding(Gaps::new_all(20.0))
                .spacing(theme.spacing.xl)
                .child(content),
        )
    }
}

/// Self-contained Private Window preview using an isolated [`StubBackend`] so it never alters the shared gallery core.
#[derive(Clone, PartialEq)]
struct PrivateWindowPreview {
    scheme: crate::ui::theme::ResolvedScheme,
}

impl Component for PrivateWindowPreview {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let location = use_state(String::new);
        let location_a11y = use_hook(AccessibilityId::new_unique);
        let private_core = use_hook(|| {
            let stub = Arc::new(StubBackend::new());
            let mut model = gallery_sample_model();
            model.theme.scheme = match self.scheme {
                crate::ui::theme::ResolvedScheme::Dark => zendia_browser_core::model::ThemeScheme::Dark,
                crate::ui::theme::ResolvedScheme::Light => zendia_browser_core::model::ThemeScheme::Light,
            };
            model.layout.toolbar_layout = ToolbarLayout::Multiple;
            model.layout.sidebar_expanded = true;
            let priv_space = SpaceId(99);
            let priv_win = WindowId(99);
            model.spaces.push(Space {
                id: priv_space,
                name: "Incognito".to_string(),
                icon: "private-window".to_string(),
                gradient: SpaceGradient {
                    stops: vec![(14, 19, 28), (22, 30, 44)],
                    angle_deg: 140.0,
                    opacity: 0.45,
                },
                last_active_tab: Some(TabId(901)),
            });
            model.space_owners.insert(priv_space, priv_win);
            let tab1 = Tab {
                id: TabId(901),
                view_id: None,
                space_id: Some(priv_space),
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Normal,
                title: "Private Browsing".to_string(),
                custom_title: None,
                url: "about:blank".to_string(),
                favicon: Some("private-window".to_string()),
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
            let tab2 = Tab {
                id: TabId(902),
                view_id: None,
                space_id: Some(priv_space),
                folder_id: None,
                split_group_id: None,
                kind: TabKind::Normal,
                title: "Private Research Notes".to_string(),
                custom_title: None,
                url: "https://private.example.org/notes".to_string(),
                favicon: Some("globe".to_string()),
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
            };
            model.tabs.push(tab1);
            model.tabs.push(tab2);
            model.private_tabs.insert(TabId(901));
            model.private_tabs.insert(TabId(902));
            model.tab_windows.insert(TabId(901), priv_win);
            model.tab_windows.insert(TabId(902), priv_win);
            model
                .windows
                .push(Window::new_private(priv_win, Some(priv_space), Some(TabId(901))));
            model.focused_window = Some(priv_win);
            stub.replace_model(model);
            stub
        });

        let _core_view =
            use_provide_core_for_window(Arc::clone(&private_core) as Arc<dyn BrowserCore>, WindowId(99), |_| {});

        let badge_strip = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(12.0)
            .child(state_caption("PRIVATE INDICATORS"))
            .child(PrivateWindowBadge::new())
            .child(PrivateWindowBadge::new().compact(true));

        let shell_frame = rect()
            .width(Size::fill())
            .height(Size::px(600.0))
            .corner_radius(CornerRadius::new_all(12.0))
            .overflow(Overflow::Clip)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::BorderSubtle)),
            )
            .child(
                WindowShell::new(location, location_a11y, PrivateWindowEmptySurface).interactive_window_controls(false),
            );

        demo_card(
            "Private Window — Liquid Glass Chrome",
            "Cool obsidian-slate (dark) and frosted silver-slate (light) window glass, Private indicator pill, isolated Incognito space (no synced essentials or space switcher), and calm Private start card.",
            rect()
                .width(Size::fill())
                .spacing(16.0)
                .child(badge_strip)
                .child(shell_frame),
        )
    }
}

fn render_close_tabs_state(theme: &crate::ui::theme::ResolvedTheme, mut last_action: State<String>) -> Element {
    let prompt_tabs = CloseWarningPrompt {
        window_id: WindowId(1),
        kind: CloseWarningKind::CloseWindowTabs { tab_count: 4 },
        is_quit: false,
        quit_shortcut_label: quit_shortcut_label().to_string(),
    };
    let prompt_windows = CloseWarningPrompt {
        window_id: WindowId(1),
        kind: CloseWarningKind::QuitWindows { window_count: 3 },
        is_quit: true,
        quit_shortcut_label: quit_shortcut_label().to_string(),
    };

    demo_card(
        "Close Multiple Tabs & Close Windows Warnings",
        "Liquid Glass confirmation sheets for `browser.tabs.warnOnClose`, shown before `beforeunload` preflight checks.",
        rect()
            .width(Size::fill())
            .spacing(16.0)
            .child(glass_backdrop(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::center())
                    .cross_align(Alignment::Start)
                    .spacing(24.0)
                    .child(
                        rect()
                            .spacing(8.0)
                            .cross_align(Alignment::center())
                            .child(state_caption("CLOSE 4 TABS"))
                            .child(
                                CloseWarningCard::new(prompt_tabs).on_answer(move |(action, ask_again)| {
                                    last_action.set(format!("Close tabs dialog -> {action:?} (ask_again={ask_again})"));
                                }),
                            ),
                    )
                    .child(
                        rect()
                            .spacing(8.0)
                            .cross_align(Alignment::center())
                            .child(state_caption("CLOSE 3 WINDOWS"))
                            .child(
                                CloseWarningCard::new(prompt_windows).on_answer(move |(action, ask_again)| {
                                    last_action
                                        .set(format!("Close windows dialog -> {action:?} (ask_again={ask_again})"));
                                }),
                            ),
                    ),
            ))
            .child(
                label()
                    .text(last_action.read().clone())
                    .font_size(theme.font_sizes.sm)
                    .color(theme.color(ThemeRole::TextMuted)),
            ),
    )
}

fn render_startup_notice_state(theme: &crate::ui::theme::ResolvedTheme, mut last_action: State<String>) -> Element {
    let notices = [
        ("ALREADY RUNNING, STUCK", StartupNotice::unresponsive()),
        (
            "COULD NOT START",
            StartupNotice::failed_to_start("the Hub did not start: the Hub is gone (exit status: 1)"),
        ),
        (
            "STOPPED ON AN ERROR",
            StartupNotice::crashed("called `Option::unwrap()` on a `None` value"),
        ),
    ];
    let cards = notices.into_iter().fold(
        rect()
            .width(Size::fill())
            .cross_align(Alignment::center())
            .spacing(20.0),
        |cards, (caption, notice)| {
            cards.child(
                rect()
                    .spacing(8.0)
                    .cross_align(Alignment::center())
                    .child(state_caption(caption))
                    .child(StartupNoticeCard::new(notice).on_answer(move |confirmed: bool| {
                        last_action.set(format!("{caption} -> confirmed={confirmed}"));
                    })),
            )
        },
    );
    demo_card(
        "Startup Notices",
        "The one window of a launch that has no browser window: another Zendia is stuck, Zendia could not start, or it stopped on an error.",
        rect()
            .width(Size::fill())
            .spacing(16.0)
            .child(glass_backdrop(cards))
            .child(
                label()
                    .text(last_action.read().clone())
                    .font_size(theme.font_sizes.sm)
                    .color(theme.color(ThemeRole::TextMuted)),
            ),
    )
}

fn render_quit_shortcut_state(theme: &crate::ui::theme::ResolvedTheme, mut last_action: State<String>) -> Element {
    let prompt_three = CloseWarningPrompt {
        window_id: WindowId(1),
        kind: CloseWarningKind::QuitShortcutOrCloseTab,
        is_quit: true,
        quit_shortcut_label: quit_shortcut_label().to_string(),
    };
    let prompt_single = CloseWarningPrompt {
        window_id: WindowId(1),
        kind: CloseWarningKind::QuitShortcutSingle,
        is_quit: true,
        quit_shortcut_label: quit_shortcut_label().to_string(),
    };

    demo_card(
        "Quit Shortcut Confirmation (Ctrl+Q)",
        "Exact Firefox 160 / Zendia `browser.warnOnQuitShortcut` dialogs: 3-button choice when multiple tabs/windows are open, 2-button confirmation on a single tab.",
        rect()
            .width(Size::fill())
            .spacing(16.0)
            .child(glass_backdrop(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::center())
                    .cross_align(Alignment::Start)
                    .spacing(24.0)
                    .child(
                        rect()
                            .spacing(8.0)
                            .cross_align(Alignment::center())
                            .child(state_caption("MULTI-TAB / MULTI-WINDOW (3 BUTTONS)"))
                            .child(
                                CloseWarningCard::new(prompt_three).on_answer(move |(action, ask_again)| {
                                    last_action
                                        .set(format!("Quit 3-button dialog -> {action:?} (ask_again={ask_again})"));
                                }),
                            ),
                    )
                    .child(
                        rect()
                            .spacing(8.0)
                            .cross_align(Alignment::center())
                            .child(state_caption("SINGLE WINDOW / SINGLE TAB"))
                            .child(
                                CloseWarningCard::new(prompt_single).on_answer(move |(action, ask_again)| {
                                    last_action
                                        .set(format!("Quit single dialog -> {action:?} (ask_again={ask_again})"));
                                }),
                            ),
                    ),
            ))
            .child(
                label()
                    .text(last_action.read().clone())
                    .font_size(theme.font_sizes.sm)
                    .color(theme.color(ThemeRole::TextMuted)),
            ),
    )
}

fn render_closed_windows_menu_state(theme: &crate::ui::theme::ResolvedTheme, key_table: &KeyTable) -> Element {
    let mut model = gallery_sample_model();
    model.closed_windows = vec![
        ClosedWindowEntry {
            id: 2,
            title: "Architecture — Zendia".to_string(),
            tab_count: 3,
            closed_at_unix: 1_765_030_920,
            record: zendia_browser_core::session_store::WindowRecord::default(),
        },
        ClosedWindowEntry {
            id: 1,
            title: "Releases — Zendia".to_string(),
            tab_count: 2,
            closed_at_unix: 1_765_029_900,
            record: zendia_browser_core::session_store::WindowRecord::default(),
        },
    ];

    let app_items = build_app_menu(&model, Some(key_table));
    let _ = APP_MENU_GROUPS;
    let history_children: Vec<ResolvedMenuItem> = app_items
        .iter()
        .find(|item| item.id.as_str() == "zendia.app.history")
        .map(|item| item.children.clone())
        .unwrap_or_default();
    let closed_windows_children: Vec<ResolvedMenuItem> = history_children
        .iter()
        .find(|item| item.id.as_str() == "zendia.app.history.recently_closed_windows")
        .map(|item| item.children.clone())
        .unwrap_or_default();

    let link_items = build_page_context_menu(
        &PageContextMenuRequest {
            tab_id: Some(TabId(6)),
            page_url: Some("https://zendia.local/docs".to_string()),
            kind: PageContextMenuKind::Link,
            position: (200, 140),
            is_editable: false,
            can_undo: false,
            can_redo: false,
            selected_text: None,
            has_dictionary_lookup: false,
            dictionary_lookup_text: None,
            misspelled_word: None,
            spelling_guesses: Vec::new(),
            spell_check_available: false,
            spell_check_enabled: false,
            spell_check_languages: Vec::new(),
            active_spell_check_languages: Vec::new(),
            makes_link_to_highlight: false,
            has_link_to_highlight: false,
            can_inspect_element: true,
            link_url: Some("https://zendia.local/architecture".to_string()),
            has_link_navigation: true,
            navigation_url: Some("https://zendia.local/docs".to_string()),
            has_navigation: true,
            has_image_bitmap: false,
            image_mime_type: None,
            password_context: None,
            media: None,
            media_item_url: None,
            can_navigate_back: true,
            can_navigate_forward: false,
            can_view_source: true,
            can_report_website_issue: true,
            is_private: false,
            supports_private_browsing_windows: true,
            search_engine_name: Some("Google".to_string()),
            can_put_back: None,
            webchat_ask_menu_hidden: false,
            webchat_active_language: None,
            link_text: None,
            sync_signed_in: false,
            sync_devices: Vec::new(),
        },
        &model.contributions.menu_entries,
        Some(key_table),
    );

    let _ = theme;
    demo_card(
        "Recently Closed Windows & Link Context Menu",
        "History → Recently Closed Windows submenu (capped at `browser.sessionstore.max_windows_undo = 2` with Reopen All Windows) and Link context menu with Open Link in New Window / Open Link in Private Window.",
        glass_backdrop(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .main_align(Alignment::center())
                .cross_align(Alignment::Start)
                .spacing(20.0)
                .child(
                    rect()
                        .spacing(8.0)
                        .child(state_caption("HISTORY SUBMENU"))
                        .child(ContextMenuCard::new(history_children)),
                )
                .child(
                    rect()
                        .spacing(8.0)
                        .child(state_caption("RECENTLY CLOSED WINDOWS"))
                        .child(ContextMenuCard::new(closed_windows_children)),
                )
                .child(
                    rect()
                        .spacing(8.0)
                        .child(state_caption("LINK CONTEXT MENU"))
                        .child(ContextMenuCard::new(link_items)),
                ),
        ),
    )
}
