/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Application menu, Ladybird-style context menus, `<select>` dropdowns, and the window-root [`MenuLayer`].

pub mod app_menu;
pub mod context_menu;
pub mod extensions_menu;
pub(crate) mod row_icon;
pub mod select_dropdown;
pub mod state;

pub use app_menu::{AppMenuInteractive, AppMenuOverlay};
pub use context_menu::{ContextMenuCard, ContextMenuOverlay};
pub use extensions_menu::{ExtensionsMenuOverlay, ExtensionsMenuPanel};
pub use select_dropdown::{SelectDropdownCard, SelectDropdownOverlay};
pub use state::{
    AnchorRect, MenuViewState, OpenContextMenu, OpenSelectDropdown, try_use_menu_state, use_menu_state,
    use_provide_menu_state,
};

use crate::ui::chrome::about::AboutDialogOverlay;
use crate::ui::chrome::menus::state::compute_popup_origin_above_or_below;
use crate::ui::core_view::use_core;
use crate::ui::kit::PopupPresence;
use crate::ui::page::PageSurfaceContext;
use freya::prelude::*;
use hub_protocol::{Gfx_IntPoint, Web_HTML_SelectItem, WebView_ContextMenuKind, WebView_ContextMenuRequest};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::menus::{
    MediaMenuContext, PageContextMenuKind, PageContextMenuRequest, SelectDropdownItem, SelectOption,
    build_folder_context_menu, build_page_context_menu, build_space_context_menu, build_tab_context_menu,
    build_tab_context_menu_for_tabs, builtin_create_new_menu_items,
};
use zendia_browser_core::model::{BrowserModel, FolderId, SpaceId, TabId};

/// Single overlay host placed once at the window root above all chrome and page surfaces.
///
/// Renders whichever of the application menu, Create New popup, context menu, `<select>` dropdown, or About dialog is
/// currently open in [`MenuViewState`].
#[derive(Clone, PartialEq)]
pub struct MenuLayer;

impl Component for MenuLayer {
    fn render(&self) -> impl IntoElement {
        let _ = crate::ui::theme::ink::use_raw_theme_surface();
        rect()
            .child(AppMenuOverlay)
            .child(ExtensionsMenuOverlay)
            .child(CreateNewOverlay)
            .child(ContextMenuOverlay)
            .child(SelectDropdownOverlay)
            .child(AboutDialogOverlay)
    }
}

/// Anchored Create New popup (`#zenCreateNewPopup`) opened by the sidebar bottom `+` button (`TB-03`).
#[derive(Clone, PartialEq)]
struct CreateNewOverlay;

impl Component for CreateNewOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let menu_state = use_menu_state();
        let is_open = *menu_state.create_new_open.read();
        let mut open_seq = use_state(|| 0u64);
        let mut was_open = use_state(|| is_open);
        let mut ever_opened = use_state(|| is_open);
        let cached_items = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(Vec::new())));
        if *was_open.peek() != is_open {
            was_open.set(is_open);
            if is_open {
                if !*ever_opened.peek() {
                    ever_opened.set(true);
                }
                let next = open_seq.peek().wrapping_add(1);
                open_seq.set(next);
            }
        }
        if !is_open && !*ever_opened.peek() {
            return rect().into_element();
        }

        let anchor = *menu_state.create_new_anchor.read();
        let items = if is_open {
            let key_table = zendia_browser_core::shortcuts::standard_key_table_shared(
                &core
                    .read_slices(crate::ui::core_view::SliceMask::SETTINGS)
                    .shortcut_overrides,
            );
            let built = builtin_create_new_menu_items(Some(key_table.as_ref()));
            *cached_items.borrow_mut() = built.clone();
            built
        } else {
            cached_items.borrow().clone()
        };
        let root_size = *Platform::get().current_window().root_size.read();
        let window_size = (root_size.width.max(320.0), root_size.height.max(240.0));
        let popup_size = (224.0, 126.0);
        let origin = compute_popup_origin_above_or_below(anchor, popup_size, window_size);
        let seq = *open_seq.read();

        PopupPresence::anchored(is_open, origin)
            .animate_on_mount(true)
            .open_seq(seq)
            .button(Some(anchor))
            .on_backdrop_mouse_down(move |_| menu_state.close_create_new())
            .on_escape(move |_| menu_state.close_create_new())
            .child(
                ContextMenuCard::new(items)
                    .window_size(window_size)
                    .capture_global_keys(is_open)
                    .on_close(move |_| menu_state.close_create_new()),
            )
            .into_element()
    }
}

/// Converts a Hub `view_request_context_menu` payload into a core [`PageContextMenuRequest`] and opens it in
/// `menu_state`.
#[allow(clippy::too_many_arguments)]
pub fn open_hub_context_menu(
    core: &dyn BrowserCore,
    page_ctx: &PageSurfaceContext,
    menu_state: &MenuViewState,
    view_id: u64,
    request: &WebView_ContextMenuRequest,
    can_view_source: bool,
    can_report_website_issue: bool,
    search_engine_name: Option<String>,
    extension_items: Vec<zendia_browser_core::modules::ExtensionContextMenuItem>,
    extension_target_json: &str,
) {
    let model = core.model();
    let tab = model.tab_by_view_id(view_id);
    let tab_id = tab.map(|t| t.id).or(Some(TabId(view_id)));

    let surface_rect = {
        let mut tracker = page_ctx.tracker().borrow_mut();
        tracker.clear_button_for_context_menu(view_id);
        tracker.surface_rect(view_id)
    };
    if model.login_dropdown.as_ref().is_some_and(|d| Some(d.tab_id) == tab_id) {
        let _ = core.invoke(zendia_browser_core::commands::Command::LoginDropdownClose);
    }
    let window_pos = match surface_rect {
        Some(rect) => {
            let dpr = rect.device_pixel_ratio.max(0.5) as f32;
            (
                rect.x + request.widget_position.x as f32 / dpr,
                rect.y + request.widget_position.y as f32 / dpr,
            )
        }
        None => (request.widget_position.x as f32, request.widget_position.y as f32),
    };

    let kind = match request.kind {
        WebView_ContextMenuKind::Page => PageContextMenuKind::Page,
        WebView_ContextMenuKind::Link => PageContextMenuKind::Link,
        WebView_ContextMenuKind::Image => PageContextMenuKind::Image,
        WebView_ContextMenuKind::Media => PageContextMenuKind::Media,
    };

    let media = request.media.as_ref().map(|m| MediaMenuContext {
        media_url: m.media_url.as_ref().map(|u| u.as_str().to_string()),
        is_video: m.is_video,
        is_playing: m.is_playing,
        is_muted: m.is_muted,
        has_user_agent_controls: m.has_user_agent_controls,
        is_looping: m.is_looping,
        is_fullscreen: m.is_fullscreen,
        is_picture_in_picture: m.is_picture_in_picture,
        can_enter_picture_in_picture: m.can_enter_picture_in_picture,
    });

    let password_context = request
        .is_editable
        .then(|| {
            let tid = tab_id?;
            let focused = model.focused_login_fields.get(&tid)?;
            Some(zendia_browser_core::menus::PasswordContextMenuInfo {
                origin: focused.origin.clone(),
                role: focused.role.clone(),
                is_locked: model.logins_locked,
                can_generate_password: model.settings.passwords_generate
                    && !model.logins_locked
                    && matches!(focused.role.as_str(), "new_password" | "password"),
                matching_logins: if model.logins_locked {
                    Vec::new()
                } else {
                    focused.matching_logins.clone()
                },
            })
        })
        .flatten();

    let core_request = PageContextMenuRequest {
        tab_id,
        page_url: tab.map(|t| t.url.clone()).filter(|u| !u.is_empty()),
        kind,
        position: (request.widget_position.x, request.widget_position.y),
        is_editable: request.is_editable,
        can_undo: tab.is_some_and(|t| t.can_undo),
        can_redo: tab.is_some_and(|t| t.can_redo),
        selected_text: request
            .selected_text
            .as_ref()
            .map(|s| s.as_str().unwrap_or_default().to_string()),
        has_dictionary_lookup: request.dictionary_lookup.is_some()
            || (cfg!(target_os = "macos")
                && request
                    .selected_text
                    .as_ref()
                    .and_then(|s| s.as_str().ok())
                    .is_some_and(|s| !s.trim().is_empty())),
        dictionary_lookup_text: request
            .dictionary_lookup
            .as_ref()
            .map(|lookup| lookup.text.as_str().unwrap_or_default().to_string())
            .or_else(|| {
                cfg!(target_os = "macos").then(|| {
                    request
                        .selected_text
                        .as_ref()
                        .and_then(|s| s.as_str().ok())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                })?
            }),
        misspelled_word: request.misspelled_word.as_ref().map(|w| w.to_string_lossy()),
        spelling_guesses: request
            .spelling_guesses
            .iter()
            .map(|guess| guess.to_string_lossy())
            .collect(),
        spell_check_available: model.spellcheck.engine_available,
        spell_check_enabled: model.spellcheck.enabled,
        spell_check_languages: model
            .spellcheck
            .available_languages
            .iter()
            .map(|lang| (lang.code.clone(), lang.display_name.clone()))
            .collect(),
        active_spell_check_languages: model.spellcheck.active_languages.clone(),
        makes_link_to_highlight: request.makes_link_to_highlight,
        has_link_to_highlight: tab_id.is_some_and(|id| model.tab_link_to_highlight.contains_key(&id)),
        can_inspect_element: request.can_inspect_element,
        link_url: request.link_navigation.as_ref().map(|n| n.url.as_str().to_string()),
        has_link_navigation: request.link_navigation.is_some(),
        navigation_url: request.navigation.as_ref().map(|n| n.url.as_str().to_string()),
        has_navigation: request.navigation.is_some(),
        has_image_bitmap: request.image_can_be_copied,
        image_mime_type: request
            .image_mime_type
            .as_ref()
            .map(|m| m.as_str().unwrap_or_default().to_string()),
        password_context,
        media,
        media_item_url: (kind == PageContextMenuKind::Media)
            .then(|| {
                let tid = tab_id?;
                model
                    .media_hover
                    .as_ref()
                    .filter(|h| h.tab_id == tid)
                    .and_then(|h| h.item_url.clone())
            })
            .flatten(),
        can_navigate_back: tab.is_some_and(|t| t.can_navigate_back),
        can_navigate_forward: tab.is_some_and(|t| t.can_navigate_forward),
        can_view_source,
        can_report_website_issue,
        is_private: tab_id.is_some_and(|id| model.private_tabs.contains(&id)) || model.is_private_window(),
        supports_private_browsing_windows: true,
        search_engine_name,
        can_put_back: Some(tab_id.is_some_and(|tid| {
            model.settings.ai_enabled
                && model
                    .webchat_put_back
                    .as_ref()
                    .is_some_and(|pb| pb.ready && pb.tab_id == tid)
        })),
        webchat_ask_menu_hidden: !model.settings.ai_enabled || !model.settings.webchat_ask_menu,
        webchat_active_language: model.webchat_recent_languages.first().cloned(),
        // The page tells it once the menu is open (`WindowInboxMsg::ContextMenuLinkText`).
        link_text: None,
        sync_signed_in: model.sync.status == zendia_browser_core::sync::SyncAccountStatus::SignedIn,
        sync_devices: model
            .sync
            .send_tab_targets()
            .into_iter()
            .map(|d| (d.id.clone(), d.name.clone(), d.device_type.icon_name().to_string()))
            .collect(),
    };

    let key_table = zendia_browser_core::shortcuts::standard_key_table_shared(&model.shortcut_overrides);
    let mut items = build_page_context_menu(
        &core_request,
        &model.contributions.menu_entries,
        Some(key_table.as_ref()),
    );
    if !extension_items.is_empty() {
        if !items.is_empty() {
            items.push(zendia_browser_core::menus::ResolvedMenuItem::separator(
                "ext.page.ctx.sep",
            ));
        }
        items.extend(convert_extension_menu_items(&extension_items, extension_target_json));
    }
    if !items.is_empty() {
        menu_state.open_context_menu(OpenContextMenu {
            position: window_pos,
            items,
            tab_id,
            open_submenu: None,
        });
    }
}

fn convert_extension_menu_items(
    items: &[zendia_browser_core::modules::ExtensionContextMenuItem],
    target_json: &str,
) -> Vec<zendia_browser_core::menus::ResolvedMenuItem> {
    use zendia_browser_core::contributions::MenuEntryKind;
    use zendia_browser_core::menus::ResolvedMenuItem;
    // One extension's group shows its only item directly, or a submenu named after the extension for several, as
    // Firefox shows them.
    let flattened: Vec<zendia_browser_core::modules::ExtensionContextMenuItem> = items
        .iter()
        .flat_map(|item| {
            if item.kind == "group" && item.children.len() == 1 {
                item.children.clone()
            } else {
                vec![item.clone()]
            }
        })
        .collect();
    flattened
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let id = format!("ext.ctx.{}.{}.{}", item.extension_id.as_str(), item.item_id, idx);
            if item.is_separator {
                return ResolvedMenuItem::separator(id);
            }
            // Every row of every menu starts with an icon, in the submenu too: the extension's own.
            let ext_icon = Some(format!("ext-icon:{}", item.extension_id.as_str()));
            if !item.children.is_empty() {
                let mut sub = ResolvedMenuItem::action(id, item.title.clone(), "");
                sub.kind = MenuEntryKind::Submenu;
                sub.enabled = item.enabled;
                sub.icon = ext_icon;
                sub.children = convert_extension_menu_items(&item.children, target_json);
                return sub;
            }
            let mut action = ResolvedMenuItem::action(id, item.title.clone(), "extension.context_menu_click");
            if matches!(item.kind.as_str(), "checkbox" | "radio") {
                action.kind = MenuEntryKind::Checkable { checked: item.checked };
            }
            action.enabled = item.enabled;
            action.icon = ext_icon;
            action.command_args = vec![
                ("extension_id".to_string(), item.extension_id.0.clone()),
                ("item_id".to_string(), item.item_id.clone()),
                ("target_json".to_string(), target_json.to_string()),
            ];
            action
        })
        .collect()
}

/// Converts a Hub `view_request_select_dropdown` payload into [`OpenSelectDropdown`] and opens it in `menu_state`.
pub fn open_hub_select_dropdown(
    core: &dyn BrowserCore,
    page_ctx: &PageSurfaceContext,
    menu_state: &MenuViewState,
    view_id: u64,
    content_position: &Gfx_IntPoint,
    minimum_width: i32,
    items: &[Web_HTML_SelectItem],
) {
    let model = core.model();
    let tab_id = model.tab_by_view_id(view_id).map(|t| t.id).or(Some(TabId(view_id)));

    let surface_rect = page_ctx.tracker().borrow().surface_rect(view_id);
    let (window_pos, min_width) = match surface_rect {
        Some(rect) => {
            // NB: `content_position` and `minimum_width` arrive in CSS/logical pixels relative to the page viewport.
            (
                (rect.x + content_position.x as f32, rect.y + content_position.y as f32),
                minimum_width.max(0) as f32,
            )
        }
        None => (
            (content_position.x as f32, content_position.y as f32),
            minimum_width.max(0) as f32,
        ),
    };

    let converted: Vec<SelectDropdownItem> = items
        .iter()
        .map(|item| match item {
            Web_HTML_SelectItem::Option(opt) => SelectDropdownItem::Option(SelectOption {
                id: opt.id,
                label: opt.label.to_string_lossy(),
                value: opt.value.to_string_lossy(),
                selected: opt.selected,
                disabled: opt.disabled,
            }),
            Web_HTML_SelectItem::OptionGroup(group) => SelectDropdownItem::Group {
                label: group.label.to_string_lossy(),
                items: group
                    .items
                    .iter()
                    .map(|opt| SelectOption {
                        id: opt.id,
                        label: opt.label.to_string_lossy(),
                        value: opt.value.to_string_lossy(),
                        selected: opt.selected,
                        disabled: opt.disabled,
                    })
                    .collect(),
            },
            Web_HTML_SelectItem::Separator(_) => SelectDropdownItem::Separator,
        })
        .collect();

    menu_state.open_select_dropdown(OpenSelectDropdown {
        position: window_pos,
        minimum_width: min_width,
        items: converted,
        tab_id,
    });
}

/// Opens the tab context menu for `tab_id` at `position`, built from the core's tab menu contributions.
pub fn open_tab_context_menu(menu_state: &MenuViewState, model: &BrowserModel, tab_id: TabId, position: (f32, f32)) {
    let key_table = zendia_browser_core::shortcuts::standard_key_table_shared(&model.shortcut_overrides);
    let items = build_tab_context_menu(model, tab_id, Some(key_table.as_ref()));
    if !items.is_empty() {
        menu_state.open_context_menu(OpenContextMenu {
            position,
            items,
            tab_id: Some(tab_id),
            open_submenu: None,
        });
    }
}

/// Opens the tab context menu for one or more selected tabs (`tab_ids`) at `position`.
pub fn open_tab_context_menu_for_tabs(
    menu_state: &MenuViewState,
    model: &BrowserModel,
    tab_ids: &[TabId],
    position: (f32, f32),
) {
    let key_table = zendia_browser_core::shortcuts::standard_key_table_shared(&model.shortcut_overrides);
    let items = build_tab_context_menu_for_tabs(model, tab_ids, Some(key_table.as_ref()));
    if !items.is_empty() {
        menu_state.open_context_menu(OpenContextMenu {
            position,
            items,
            tab_id: tab_ids.first().copied(),
            open_submenu: None,
        });
    }
}

/// Opens the folder context menu for `folder_id` at `position`, built from the core's folder menu contributions.
pub fn open_folder_context_menu(
    menu_state: &MenuViewState,
    model: &BrowserModel,
    folder_id: FolderId,
    position: (f32, f32),
) {
    let key_table = zendia_browser_core::shortcuts::standard_key_table_shared(&model.shortcut_overrides);
    let items = build_folder_context_menu(model, folder_id, Some(key_table.as_ref()));
    if !items.is_empty() {
        menu_state.open_context_menu(OpenContextMenu {
            position,
            items,
            tab_id: None,
            open_submenu: None,
        });
    }
}

/// Opens the space context menu for `space_id` at `position`, built from the core's space menu contributions.
pub fn open_space_context_menu(
    menu_state: &MenuViewState,
    model: &BrowserModel,
    space_id: SpaceId,
    position: (f32, f32),
) {
    let key_table = zendia_browser_core::shortcuts::standard_key_table_shared(&model.shortcut_overrides);
    let items = build_space_context_menu(model, space_id, Some(key_table.as_ref()));
    if !items.is_empty() {
        menu_state.open_context_menu(OpenContextMenu {
            position,
            items,
            tab_id: None,
            open_submenu: None,
        });
    }
}

/// Opens the sidebar/toolbar empty-space context menu at `position` (Compact Mode options, Tabs on Right, New Tab/Folder/Space).
pub fn open_sidebar_context_menu(menu_state: &MenuViewState, model: &BrowserModel, position: (f32, f32)) {
    let key_table = zendia_browser_core::shortcuts::standard_key_table_shared(&model.shortcut_overrides);
    let items = zendia_browser_core::shell_layout::build_sidebar_context_menu(model, Some(key_table.as_ref()));
    if !items.is_empty() {
        menu_state.open_context_menu(OpenContextMenu {
            position,
            items,
            tab_id: None,
            open_submenu: None,
        });
    }
}

/// Opens the right-click context menu for an extension button (Pin/Unpin from Toolbar, Manage Extension, Remove Extension).
pub fn open_extension_context_menu(
    menu_state: &MenuViewState,
    model: &BrowserModel,
    extension_id: &str,
    position: (f32, f32),
) {
    let Some(ext) = model.extensions.iter().find(|e| e.id.as_str() == extension_id) else {
        return;
    };
    let page_url = model.active_tab().map(|tab| tab.url.as_str()).unwrap_or_default();
    let items = zendia_browser_core::modules::build_extension_context_menu(ext, page_url);
    if !items.is_empty() {
        menu_state.open_context_menu(OpenContextMenu {
            position,
            items,
            tab_id: None,
            open_submenu: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_browser_core::contributions::MenuEntryKind;
    use zendia_browser_core::modules::{ExtensionContextMenuItem, ExtensionId};

    #[test]
    fn extension_context_menu_items_include_icons_and_checkable_state() {
        let single_group = ExtensionContextMenuItem {
            extension_id: ExtensionId::new("uBlock0@raymondhill.net"),
            item_id: String::new(),
            title: "uBlock Origin".into(),
            enabled: true,
            is_separator: false,
            kind: "group".into(),
            checked: false,
            children: vec![ExtensionContextMenuItem {
                extension_id: ExtensionId::new("uBlock0@raymondhill.net"),
                item_id: "\"uBlock0-blockElement\"".into(),
                title: "Block element...".into(),
                enabled: true,
                is_separator: false,
                kind: "normal".into(),
                checked: false,
                children: Vec::new(),
            }],
        };
        let multi_group = ExtensionContextMenuItem {
            extension_id: ExtensionId::new("adguard@example.test"),
            item_id: String::new(),
            title: "AdGuard AdBlocker".into(),
            enabled: true,
            is_separator: false,
            kind: "group".into(),
            checked: false,
            children: vec![
                ExtensionContextMenuItem {
                    extension_id: ExtensionId::new("adguard@example.test"),
                    item_id: "\"pause\"".into(),
                    title: "Pause protection".into(),
                    enabled: true,
                    is_separator: false,
                    kind: "checkbox".into(),
                    checked: true,
                    children: Vec::new(),
                },
                ExtensionContextMenuItem {
                    extension_id: ExtensionId::new("adguard@example.test"),
                    item_id: "\"block\"".into(),
                    title: "Block ads manually".into(),
                    enabled: true,
                    is_separator: false,
                    kind: "normal".into(),
                    checked: false,
                    children: Vec::new(),
                },
            ],
        };

        let resolved = convert_extension_menu_items(&[single_group, multi_group], r#"{"tabId":1}"#);
        assert_eq!(resolved.len(), 2);

        // Single-item group flattens and keeps the extension icon.
        assert_eq!(resolved[0].label, "Block element...");
        assert_eq!(resolved[0].icon.as_deref(), Some("ext-icon:uBlock0@raymondhill.net"));
        assert_eq!(resolved[0].command, "extension.context_menu_click");

        // Multi-item group becomes a submenu, whose rows have the extension icon as well.
        assert_eq!(resolved[1].label, "AdGuard AdBlocker");
        assert_eq!(resolved[1].icon.as_deref(), Some("ext-icon:adguard@example.test"));
        assert!(resolved[1].is_submenu());
        assert_eq!(resolved[1].children.len(), 2);
        assert_eq!(
            resolved[1].children[0].icon.as_deref(),
            Some("ext-icon:adguard@example.test")
        );
        assert_eq!(resolved[1].children[0].kind, MenuEntryKind::Checkable { checked: true });
        assert_eq!(
            resolved[1].children[1].icon.as_deref(),
            Some("ext-icon:adguard@example.test")
        );
    }
}
