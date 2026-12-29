/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The icon at the start of a menu row, for the app menu and the context menus alike (IconGuide.md, section 5).

use crate::ui::extensions::ExtensionIconView;
use crate::ui::kit::{Icon, IconSize, SpaceIcon};
use crate::ui::theme::{ResolvedTheme, ThemeRole};
use crate::ui::webchat::chat_site_logo;
use freya::prelude::*;
use zendia_browser_core::contributions::MenuEntryKind;
use zendia_browser_core::menus::ResolvedMenuItem;
use zendia_browser_core::modules::ExtensionInfo;

/// Icon names that are not in the icon set: a chat site's logo, an extension's own icon, a space's icon and a few
/// letters.
pub(crate) const CHAT_SITE_ICON: &str = "chat-site:";
pub(crate) const EXTENSION_ICON: &str = "ext-icon:";
pub(crate) const SPACE_ICON: &str = "space-icon:";
pub(crate) const TEXT_ICON: &str = "text:";

/// A row that is on or off. Its check stands at the row's end, so the icon stays in its place.
pub(crate) fn is_on_off_row(item: &ResolvedMenuItem) -> bool {
    matches!(
        item.kind,
        MenuEntryKind::Checkable { .. } | MenuEntryKind::Toggle { .. }
    )
}

/// Draws the icon `item` starts with, in the secondary text colour: the label is the main thing.
pub(crate) fn menu_row_icon(theme: &ResolvedTheme, extensions: &[ExtensionInfo], item: &ResolvedMenuItem) -> Element {
    let color = if item.enabled {
        theme.color(ThemeRole::TextMuted)
    } else {
        theme.faded(ThemeRole::TextMuted, 0.55)
    };
    let icon = menu_item_icon(item).unwrap_or_default();
    let drawn = if let Some(site) = icon.strip_prefix(CHAT_SITE_ICON) {
        chat_site_logo(site, 15.0, theme.color(ThemeRole::Text))
    } else if let Some(id) = icon.strip_prefix(EXTENSION_ICON) {
        let extension = extensions.iter().find(|extension| extension.id.as_str() == id);
        ExtensionIconView::new(
            format!("ctx-ext-{id}"),
            extension.map_or("extensions", |extension| extension.icon.as_str()),
            extension.and_then(|extension| extension.icon_data.clone()),
            15.0,
            ThemeRole::TextMuted,
        )
        .into_element()
    } else if let Some(name) = icon.strip_prefix(SPACE_ICON) {
        if SpaceIcon::exists(name) {
            SpaceIcon::new(name).size(IconSize::Regular).color(color).into_element()
        } else {
            Icon::new("spaces").size(IconSize::Regular).color(color).into_element()
        }
    } else if let Some(text) = icon.strip_prefix(TEXT_ICON) {
        label()
            .text(text.to_string())
            .font_size(if text.is_ascii() { 9.5 } else { 12.0 })
            .font_weight(FontWeight::BOLD)
            .max_lines(1)
            .color(color)
            .into_element()
    } else {
        Icon::new(icon).size(IconSize::Regular).color(color).into_element()
    };
    rect()
        .width(Size::px(16.0))
        .height(Size::px(16.0))
        .center()
        .child(drawn)
        .into_element()
}

/// A language's mark: its code, or for the two ways to write Chinese the character that tells them apart.
fn language_mark(code: &str) -> String {
    let mark = match code {
        "zh-CN" => "\u{7b80}".to_string(),
        "zh-TW" => "\u{7e41}".to_string(),
        _ => code.split('-').next().unwrap_or(code).to_uppercase(),
    };
    format!("{TEXT_ICON}{mark}")
}

/// What a prompt asks a chat site to do.
fn ask_prompt_icon(id: &str, prompt: &str) -> Option<&'static str> {
    if id.ends_with(".every_site") || id.ends_with(".every") {
        return Some("web-chat");
    }
    Some(match prompt {
        "summarize" | "summarize-page" | "summarize-link" | "summarize-tabs" => "summarize",
        "key-points" => "instructions",
        "translate" | "translate-page" | "translate-image" => "translate",
        "explain" | "explain-image" => "explain",
        "define" => "define",
        "factcheck" => "fact-check",
        "reply" => "reply",
        "describe" => "captions",
        "ocr" => "extract-text",
        "rewrite" => "edit",
        "grammar" => "spelling",
        "shorter" => "make-shorter",
        "longer" => "make-longer",
        "tone-formal" => "tone-formal",
        "tone-friendly" => "tone-friendly",
        "tone-confident" => "tone-confident",
        "tone-casual" => "tone-casual",
        "compare-tabs" => "compare",
        "ask" => "chat",
        _ => return None,
    })
}

/// What one of the Developer menu's dumps writes out.
fn dump_icon(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "session-history" => "history",
        "dom-tree" => "tree",
        "layout-tree" => "page-layout",
        "stacking-context-tree" => "compositor-layers",
        "site-isolation-process-tree" => "system-process",
        "display-list" => "display-list",
        "style-sheets" => "palette",
        "all-resolved-styles" => "appearance",
        "css-errors" => "warning",
        "cookies" => "cookies",
        "local-storage" => "storage",
        "session-storage" => "tab",
        "gc-graph" => "graph",
        "page-dumps" => "document",
        _ => return None,
    })
}

/// The icon a menu row has: its own, or the set's icon for what its command means. Every row of every menu and submenu
/// has one; `every_menu_item_has_an_icon` (`context_menu.rs`) fails for one that doesn't.
pub(crate) fn menu_item_icon(item: &ResolvedMenuItem) -> Option<String> {
    if let Some(icon) = &item.icon {
        return Some(icon.clone());
    }
    // A row for several tabs has the icon of what it does to each of them.
    let command = item
        .command_args
        .iter()
        .find(|(key, _)| item.command == "tabs.each" && key == "command")
        .map_or(item.command.as_str(), |(_, command)| command.as_str());
    let arg = |name: &str| {
        item.command_args
            .iter()
            .find(|(key, _)| key == name)
            .map_or("", |(_, value)| value.as_str())
    };
    if let Some(code) = item.id.as_str().strip_prefix("zendia.page.ask.language.") {
        return Some(language_mark(code));
    }
    if command == "spellcheck.toggle_language" {
        return Some(language_mark(arg("language")));
    }
    // Items whose icon follows their state, and submenus (which have no command), by label and id.
    let by_state = match command {
        "tab.toggle_mute" => Some(if item.label.starts_with("Unmute") {
            "sound"
        } else {
            "sound-off"
        }),
        "tab.pin" | "tab.unpin" => Some(if item.label.starts_with("Unpin") {
            "unpin"
        } else {
            "pin"
        }),
        "tab.add_to_essentials" | "tab.remove_from_essentials" => Some(if item.label.starts_with("Remove") {
            "remove-from-essentials"
        } else {
            "add-to-essentials"
        }),
        "folder.toggle_collapsed" => Some(if item.label.starts_with("Expand") {
            "chevron-down"
        } else {
            "chevron-up"
        }),
        "media.toggle_play" => Some(if item.label.starts_with("Pause") {
            "pause"
        } else {
            "play"
        }),
        "media.toggle_mute" => Some(if item.label.starts_with("Unmute") {
            "sound"
        } else {
            "sound-off"
        }),
        "webchat.ask" | "webchat.ask_all" => ask_prompt_icon(item.id.as_str(), arg("prompt_id")),
        "history.clear.ask" => match arg("range") {
            "last_hour" => Some("last-hour"),
            "last_12_hours" => Some("last-12-hours"),
            "today" => Some("today"),
            "last_week" => Some("last-week"),
            "last_month" => Some("last-month"),
            _ => Some("delete"),
        },
        "layout.set_compact_hide" => match arg("hide") {
            "sidebar" => Some("hide-tab-bar"),
            "toolbar" => Some("hide-top-bar"),
            _ => Some("hide-both"),
        },
        "tab.move_to_folder" | "tabs.move_to_folder" => Some(if arg("folder_id").is_empty() {
            "move-out"
        } else {
            "folder"
        }),
        "library.open" if arg("section") == "bookmarks" => Some("bookmarks-menu"),
        "devtools.dump" => dump_icon(arg("kind")),
        "devtools.set_user_agent" => Some(match arg("preset") {
            "Disabled" => "block",
            preset if preset.ends_with("Mobile") => "device-phone",
            _ => "device-desktop",
        }),
        "devtools.set_compat_mode" => match arg("mode") {
            "chrome" => Some("engine-chrome"),
            "gecko" => Some("engine-gecko"),
            _ => Some("engine-webkit"),
        },
        "devtools.set_contrast" => match arg("contrast") {
            "less" => Some("contrast-less"),
            "more" => Some("contrast-more"),
            "auto" => Some("this-device"),
            _ => Some("no-preference"),
        },
        "devtools.set_motion" => match arg("motion") {
            "reduce" => Some("motion-off"),
            "auto" => Some("this-device"),
            _ => Some("no-preference"),
        },
        _ => match item.id.as_str() {
            "zendia.app.developer" => Some("developer"),
            "zendia.app.developer.dump" => Some("document"),
            "zendia.app.developer.user_agent" => Some("devices"),
            "zendia.app.developer.compat_mode" => Some("engine-settings"),
            "zendia.app.developer.contrast" => Some("contrast"),
            "zendia.app.developer.motion" => Some("motion"),
            "zendia.app.history.closed_windows.empty" => Some("info"),
            "zendia.tab.move_to_folder" => Some("folder"),
            "zendia.tab.move_to_space" => Some("spaces"),
            "zendia.tab.move" => Some("move"),
            "ctx.link.send_to_device" | "ctx.page.send_to_device" => Some("send-to-device"),
            "ctx.image.open" => Some("image"),
            "ctx.media.open" => Some(if item.label.ends_with("Audio") {
                "audio"
            } else {
                "video"
            }),
            "ctx.image.copy_address" => Some("copy"),
            "ctx.password.menu" => Some("passwords"),
            "ctx.password.unlock" => Some("lock"),
            id if id.ends_with(".ask.language") => Some("languages"),
            "zendia.page.ask.kind.page" => Some("document"),
            "zendia.page.ask.kind.link" => Some("link"),
            "zendia.page.ask.kind.image" => Some("image"),
            "zendia.page.ask.kind.video" => Some("video"),
            "zendia.page.ask.kind.selection" => Some("text-cursor"),
            "zendia.page.ask.kind.editable" => Some("edit"),
            id if id.ends_with(".tone") => Some("tone"),
            // Send to Device with nothing to send to, and the way to add a device.
            id if id.ends_with(".send.none") => Some("info"),
            id if id.ends_with(".send.connect") => Some("add"),
            id if id.ends_with(".ask.hint") => Some("info"),
            _ => None,
        },
    };
    if let Some(icon) = by_state {
        return Some(icon.to_string());
    }
    let icon = match command {
        "tab.reload" => "reload",
        "tab.start_rename" => "edit",
        "tab.duplicate" => "duplicate-tab",
        "tab.unload" => "moon",
        "background_tabs.demote" | "background_tabs.toggle" | "background_tabs.open" => "background-tabs",
        "background_tabs.new" => "background-tab",
        "background_tabs.promote" => "pop-out",
        "background_tabs.toggle_pin" => "pin",
        "background_tabs.sleep" => "sleeping-tab",
        "background_tabs.wake" => "wake-tab",
        "background_tabs.close" => "close",
        "agent.mention" => "agent",
        "tab.select_all" => "check",
        "tab.reopen_closed" => "put-back",
        "space_routing.add_domain" => "space-routing",
        "site.bookmark.edit" | "tab.bookmark" => "bookmark",
        "tab.close" | "tab.close_multiple" => "close",
        "tab.close_others" => "close-others",
        "split.add" | "split.tabs" => "split",
        "split.unsplit" => "unsplit",
        "folder.create" | "folder.group_tabs" => "new-folder",
        "page.open_link_in_new_tab" | "page.open_image_in_new_tab" | "tab.new" => "new-tab",
        "page.open_link_in_new_window" => "window",
        "page.open_link_in_private_window" => "private-window",
        "page.copy_link" | "page.copy_image" => "copy",
        "page.download_link"
        | "page.download_image"
        | "download.add_from_page"
        | "download.add_dialog.open"
        | "download.grabber.collect" => "downloads",
        "page.save_link_as" | "page.save_image" => "save",
        "download.video.open" => "video",
        "split.open_url" | "split.new_empty" => "split",
        "glance.open" => "glance",
        "page.take_screenshot" => "screenshot",
        "page.view_source" => "code",
        "navigation.back" => "back",
        "navigation.forward" => "forward",
        "navigation.reload" => "reload",
        "page.look_up" => "search",
        "login.generate_password" | "login.fill_saved" => "key",
        "passwords.open" => "passwords",
        "media.toggle_fullscreen" => "fullscreen",
        "media.toggle_pip" => "picture-in-picture",
        "zendia.page.ask.translate" | "zendia.tab.ask.translate" => "translate",
        "page.report_issue" => "report",
        "page.inspect_element" => "inspect",
        "folder.start_rename" => "edit",
        "folder.unpack" => "extract",
        "folder.delete" => "delete",
        "space.switch" => "spaces",
        "space.previous" => "chevron-left",
        "space.next" => "chevron-right",
        "media.toggle_controls" => "sliders",
        "page.open_media_in_new_tab" => "new-tab",
        "page.copy_media_address" | "page.copy" => "copy",
        "page.search_selected_text" => "search",
        "page.undo" => "undo",
        "page.redo" => "redo",
        "page.cut" => "cut",
        "page.paste" | "page.paste_and_match_style" => "paste",
        "page.select_all" => "check",
        "webchat.put_reply" => "put-back",
        "tab.move_to_start" => "arrow-up",
        "tab.move_to_end" => "arrow-down",
        "tab.move_to_new_window" => "new-window",
        "download.queue.assign" => "queue",
        "account.sign_in" => "account",
        "sync.manage_devices" => "devices",
        "layout.toggle_compact_mode" => "compact-mode",
        "window.reopen_all_closed" => "restore",
        "privacy.clear_history.open" | "devtools.collect_garbage" => "clean",
        "translation.panel.open" => "translate",
        "site.reader_mode.toggle" => "reader-mode",
        "reader.simplify_page" => "save",
        "toolbar.customize" => "sliders",
        "app.about" => "info",
        "help.shortcuts" => "keyboard",
        "help.release_notes" => "whats-new",
        "task_manager.open" => "task-manager",
        "crash_reports.open" => "report",
        "devtools.dock.toggle" => "developer-tools",
        "devtools.toggle" => "local-network",
        "devtools.launch_client" => "pop-out",
        "devtools.compositor_layers.open" => "compositor-layers",
        "devtools.compositor_layers.toggle" => "compositor-layers",
        "devtools.performance_monitor.toggle" => "performance",
        "devtools.line_box_borders.toggle" => "text-layout",
        "devtools.caret_hit_test.toggle" => "text-cursor",
        "devtools.report_leaked_documents" => "find-in-page",
        "devtools.crash_page" => "page-crashed",
        "devtools.crash_compositor" => "error",
        "devtools.scripting.toggle" => "code",
        "devtools.block_popups.toggle" => "popups-blocked",
        _ => return None,
    };
    Some(icon.to_string())
}
