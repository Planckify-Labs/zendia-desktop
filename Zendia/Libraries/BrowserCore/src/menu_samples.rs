/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Every menu Zendia builds, in every state that changes its rows. The tests that a row has an icon (`context_menu.rs`
//! in the UI) and runs a real command (`stub/devtools.rs`) go through these, so a menu that is added belongs here.

use crate::BrowserCore;
use crate::commands::Command;
use crate::menus::{
    MediaMenuContext, PageContextMenuKind, PageContextMenuRequest, PasswordContextMenuInfo, ResolvedMenuItem,
    build_app_menu, build_folder_context_menu, build_page_context_menu, build_space_context_menu,
    build_tab_context_menu_for_tabs, builtin_create_new_menu_items, retarget_ask_menu_all,
};
use crate::model::{BrowserModel, TabId, ToolbarLayout};
use crate::profiles::ProfileSummary;
use crate::stub::StubBackend;

/// A menu's name for a test's message, and its rows.
pub type NamedMenu = (String, Vec<ResolvedMenuItem>);

pub fn every_menu() -> Vec<NamedMenu> {
    let core = core_with_every_state();
    let model = core.model();
    let mut menus = vec![
        ("app menu".to_string(), build_app_menu(&model, None)),
        (
            "app menu (closed windows, a page for Reader View)".to_string(),
            build_app_menu(&with_closed_window_and_reader(&model), None),
        ),
        (
            "app menu (several profiles)".to_string(),
            build_app_menu(&with_two_profiles(&model), None),
        ),
        ("create new menu".to_string(), builtin_create_new_menu_items(None)),
    ];
    menus.extend(sidebar_menus(&model));
    menus.extend(library_menus(&model));
    menus.extend(page_menus(&model));
    menus
}

/// The sample model with what it lacks: a tab in Essentials and one pinned, a split, a folder in a folder.
fn core_with_every_state() -> StubBackend {
    let core = StubBackend::new();
    let run = |name: &str, args: &[(&str, String)]| {
        let args: Vec<_> = args.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        let command = Command::from_name_and_args(name, &args).expect(name);
        core.invoke(command).expect(name);
    };
    for _ in 0..4 {
        run("tab.new", &[("url", "https://example.org/".to_string())]);
    }
    let fresh: Vec<TabId> = core.model().tabs.iter().rev().take(4).map(|tab| tab.id).collect();
    run("tab.add_to_essentials", &[("tab_id", fresh[0].0.to_string())]);
    run("tab.pin", &[("tab_id", fresh[1].0.to_string())]);
    run("split.tabs", &[("tab_ids", format!("{},{}", fresh[2].0, fresh[3].0))]);
    let folder = core.model().folders[0].id;
    run("folder.create", &[("parent_folder_id", folder.0.to_string())]);
    core
}

fn with_closed_window_and_reader(model: &BrowserModel) -> BrowserModel {
    let mut model = model.clone();
    model.closed_windows = vec![crate::windows::ClosedWindowEntry {
        id: 1,
        title: "Example".to_string(),
        tab_count: 2,
        closed_at_unix: 0,
        record: Default::default(),
    }];
    if let Some(tab) = model.active_tab {
        model.tab_reader.insert(tab, (true, false));
    }
    model
}

fn with_two_profiles(model: &BrowserModel) -> BrowserModel {
    let mut model = model.clone();
    model.profile_manager.profiles = ["Home", "Work"]
        .map(|name| ProfileSummary {
            id: name.to_string(),
            name: name.to_string(),
            look: Default::default(),
            path: String::new(),
            is_default: false,
            is_active: false,
            in_use: false,
        })
        .to_vec();
    model
}

fn sidebar_menus(model: &BrowserModel) -> Vec<NamedMenu> {
    let mut menus = Vec::new();
    for tab in &model.tabs {
        menus.push((
            format!("tab menu ({})", tab.title),
            build_tab_context_menu_for_tabs(model, &[tab.id], None),
        ));
    }
    let all: Vec<TabId> = model.tabs.iter().map(|tab| tab.id).collect();
    menus.push((
        "tab menu (every tab selected)".to_string(),
        build_tab_context_menu_for_tabs(model, &all, None),
    ));
    if let Some(space) = model.active_space {
        let normal: Vec<TabId> = model.normal_tabs_in_space(space).iter().map(|tab| tab.id).collect();
        if normal.len() > 1 {
            menus.push((
                "tab menu (several tabs selected)".to_string(),
                build_tab_context_menu_for_tabs(model, &normal, None),
            ));
        }
    }
    for folder in &model.folders {
        menus.push((
            format!("folder menu ({})", folder.name),
            build_folder_context_menu(model, folder.id, None),
        ));
    }
    for space in &model.spaces {
        menus.push((
            format!("space menu ({})", space.name),
            build_space_context_menu(model, space.id, None),
        ));
    }
    for layout in [ToolbarLayout::Single, ToolbarLayout::Multiple] {
        for compact in [false, true] {
            let mut model = model.clone();
            model.layout.toolbar_layout = layout;
            model.layout.sidebar_expanded = true;
            model.layout.compact_mode = compact;
            menus.push((
                format!("sidebar menu ({layout:?}, compact {compact})"),
                crate::shell_layout::build_sidebar_context_menu(&model, None),
            ));
        }
    }
    for extension in crate::modules::sample_extensions() {
        for pinned in [false, true] {
            let mut extension = extension.clone();
            extension.pinned_to_toolbar = pinned;
            menus.push((
                format!("extension menu ({})", extension.name),
                crate::modules::build_extension_context_menu(&extension, "https://example.com/"),
            ));
        }
    }
    menus
}

fn library_menus(model: &BrowserModel) -> Vec<NamedMenu> {
    let now = 1_795_694_400;
    let mut menus = Vec::new();
    for space in &model.spaces {
        menus.push((
            format!("library space menu ({})", space.name),
            crate::space_routing::build_library_space_menu(model, space.id, None),
        ));
    }
    for entry in crate::history::sample_library_history(now) {
        menus.push((
            "history row menu".to_string(),
            crate::history::build_history_row_context_menu(&entry),
        ));
    }
    menus.push((
        "history tab menu".to_string(),
        crate::history::build_history_tab_context_menu(),
    ));
    menus.push((
        "Back button menu".to_string(),
        crate::history::build_history_steps_menu(&[(-1, "https://example.org/".to_string())]),
    ));
    menus.push((
        "Back button menu (nothing to go back to)".to_string(),
        crate::history::build_history_steps_menu(&[]),
    ));
    let (folders, bookmarks) = crate::bookmarks::sample_bookmarks(now);
    for folder in crate::bookmarks::folder_rows(&folders, &bookmarks) {
        menus.push((
            format!("bookmark folder menu ({})", folder.title),
            crate::bookmarks::build_bookmark_folder_context_menu(&folder),
        ));
    }
    for bookmark in &bookmarks {
        menus.push((
            "bookmark menu".to_string(),
            crate::bookmarks::build_bookmark_context_menu(bookmark),
        ));
    }
    let queues = vec![
        ("main".to_string(), "Main".to_string()),
        ("night".to_string(), "Night".to_string()),
    ];
    let downloads: Vec<_> = [
        crate::downloads::sample_mixed_downloads(now, None),
        crate::downloads::sample_d1_active_segments_downloads(now),
        crate::downloads::sample_d1_waiting_retry_downloads(now),
        crate::downloads::sample_d1_damaged_downloads(now),
        crate::downloads::sample_d1_paused_downloads(now),
        crate::downloads::sample_d1_verified_downloads(now),
    ]
    .concat();
    for download in &downloads {
        menus.push((
            format!("download menu ({}, {:?})", download.filename, download.status),
            crate::downloads::build_download_context_menu_with_queues(download, &queues),
        ));
    }
    let ids: Vec<_> = downloads.iter().map(|download| download.id).collect();
    menus.push((
        "selected downloads' queue menu".to_string(),
        crate::downloads::build_queue_picker_menu(&ids, &queues),
    ));
    menus.push((
        "downloads tab menu".to_string(),
        crate::downloads::build_downloads_tab_context_menu(),
    ));
    let media = crate::library_media::LibraryMediaItem {
        id: crate::model::LibraryMediaId(1),
        name: "photo.png".to_string(),
        path: "/tmp/photo.png".to_string(),
        folder: "Pictures".to_string(),
        extension: "png".to_string(),
        kind: crate::library_media::LibraryMediaKind::Image,
        size_bytes: 1,
        dimensions: None,
        modified_at_unix: now,
        thumbnail_path: None,
        duration_secs: None,
    };
    menus.push((
        "media menu".to_string(),
        crate::library_media::build_media_context_menu(&media),
    ));
    menus.push((
        "media tab menu".to_string(),
        crate::library_media::build_media_tab_context_menu(true),
    ));
    let routes = crate::space_routing::sample_routing_settings().rules;
    for route in &routes {
        menus.push((
            "route menu".to_string(),
            crate::space_routing::build_route_context_menu(&routes, route.id),
        ));
    }
    menus
}

fn page_menus(model: &BrowserModel) -> Vec<NamedMenu> {
    let page = PageContextMenuRequest {
        tab_id: model.active_tab,
        page_url: Some("https://example.org/".into()),
        can_navigate_back: true,
        can_navigate_forward: true,
        can_view_source: true,
        can_report_website_issue: true,
        can_inspect_element: true,
        has_navigation: true,
        supports_private_browsing_windows: true,
        search_engine_name: Some("Google".into()),
        sync_signed_in: true,
        sync_devices: vec![("d1".into(), "Phone".into(), "device-phone".into())],
        ..Default::default()
    };
    let selected = PageContextMenuRequest {
        selected_text: Some("some words".into()),
        makes_link_to_highlight: true,
        has_link_to_highlight: true,
        has_dictionary_lookup: true,
        dictionary_lookup_text: Some("some words".into()),
        ..page.clone()
    };
    let link = PageContextMenuRequest {
        kind: PageContextMenuKind::Link,
        link_url: Some("https://example.org/a".into()),
        has_link_navigation: true,
        makes_link_to_highlight: true,
        ..page.clone()
    };
    let image = PageContextMenuRequest {
        kind: PageContextMenuKind::Image,
        navigation_url: Some("https://example.org/a.png".into()),
        has_image_bitmap: true,
        image_mime_type: Some("image/png".into()),
        ..page.clone()
    };
    let media = |is_video: bool, on: bool| PageContextMenuRequest {
        kind: PageContextMenuKind::Media,
        media: Some(MediaMenuContext {
            media_url: Some("https://example.org/v.mp4".into()),
            is_video,
            is_playing: on,
            is_muted: on,
            has_user_agent_controls: on,
            is_looping: on,
            is_fullscreen: on,
            is_picture_in_picture: on,
            can_enter_picture_in_picture: is_video,
        }),
        ..page.clone()
    };
    // A site that streams gives its player a blob address, which only the page itself can read.
    let streamed = |is_video: bool| {
        let mut request = media(is_video, false);
        if let Some(media) = &mut request.media {
            media.media_url = Some("blob:https://example.org/5f0c".into());
        }
        request
    };
    let field = PageContextMenuRequest {
        is_editable: true,
        can_undo: true,
        can_redo: true,
        spell_check_available: true,
        ..page.clone()
    };
    let misspelled = |guesses: &[&str]| PageContextMenuRequest {
        misspelled_word: Some("wrod".into()),
        spelling_guesses: guesses.iter().map(|guess| guess.to_string()).collect(),
        spell_check_enabled: true,
        spell_check_languages: vec![
            ("en-US".into(), "English (US)".into()),
            ("id-ID".into(), "Indonesian".into()),
        ],
        active_spell_check_languages: vec!["en-US".into()],
        ..field.clone()
    };
    let password = |is_locked: bool, logins: &[(&str, &str)]| PageContextMenuRequest {
        password_context: Some(PasswordContextMenuInfo {
            origin: "https://example.org".into(),
            role: "password".into(),
            is_locked,
            can_generate_password: !is_locked,
            matching_logins: logins
                .iter()
                .map(|(id, name)| (id.to_string(), name.to_string()))
                .collect(),
        }),
        ..field.clone()
    };
    let mut menus = Vec::new();
    for (name, request) in [
        ("page menu", page.clone()),
        (
            "page menu (private)",
            PageContextMenuRequest {
                is_private: true,
                ..page.clone()
            },
        ),
        (
            "page menu (not signed in to sync)",
            PageContextMenuRequest {
                sync_signed_in: false,
                sync_devices: Vec::new(),
                ..page.clone()
            },
        ),
        (
            "page menu (no other device)",
            PageContextMenuRequest {
                sync_devices: Vec::new(),
                ..page.clone()
            },
        ),
        (
            "page menu (two devices)",
            PageContextMenuRequest {
                sync_devices: vec![
                    ("d1".into(), "Phone".into(), "device-phone".into()),
                    ("d2".into(), "Laptop".into(), "device-desktop".into()),
                ],
                ..page.clone()
            },
        ),
        ("selection menu", selected.clone()),
        ("link menu", link.clone()),
        (
            "link menu (mail address)",
            PageContextMenuRequest {
                link_url: Some("mailto:a@example.org".into()),
                ..link.clone()
            },
        ),
        ("image menu", image.clone()),
        (
            "linked image menu",
            PageContextMenuRequest {
                link_url: link.link_url.clone(),
                has_link_navigation: true,
                ..image
            },
        ),
        ("video menu", media(true, false)),
        ("video menu (all on)", media(true, true)),
        ("audio menu", media(false, false)),
        ("streamed video menu", streamed(true)),
        (
            "streamed video menu (in a post)",
            PageContextMenuRequest {
                media_item_url: Some("https://example.org/post/1".into()),
                ..streamed(true)
            },
        ),
        ("streamed audio menu", streamed(false)),
        ("text field menu", field.clone()),
        (
            "text field menu (selection)",
            PageContextMenuRequest {
                is_editable: true,
                spell_check_available: true,
                ..selected
            },
        ),
        ("text field menu (misspelled)", misspelled(&["word", "wrote"])),
        ("text field menu (misspelled, no guesses)", misspelled(&[])),
        ("password field menu", password(false, &[("g1", "someone")])),
        ("password field menu (no logins)", password(false, &[])),
        ("password field menu (locked)", password(true, &[])),
    ] {
        let items = build_page_context_menu(&request, &model.contributions.menu_entries, None);
        let mut all_sites = items.clone();
        retarget_ask_menu_all(&mut all_sites);
        menus.push((name.to_string(), items));
        menus.push((format!("{name}, every chat site picked"), all_sites));
    }
    menus
}
