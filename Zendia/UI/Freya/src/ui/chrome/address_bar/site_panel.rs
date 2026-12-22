/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Anchored Site Data Panel popover matching Zen's `#zen-unified-site-data-panel`:
//! top action row (Share, Screenshot, Bookmark — mirrored on left single-toolbar; no Boosts per user decision),
//! Extensions tile grid (`44x34px` tiles with badge counts, right-click Pin/Manage/Remove menu, `+` add tile last,
//! overflow scroll + bottom fade), Settings rows (Tracking Protection, site permissions, cookies/site data),
//! and footer (clickable security pill, optional Reader Mode button, and `...` actions popup menu).

use crate::ui::chrome::address_bar::state::use_address_bar_state;
use crate::ui::chrome::menus::AnchorRect;
use crate::ui::chrome::menus::state::clamp_popup_origin;
use crate::ui::core_view::use_core;
use crate::ui::kit::Pressable;
use crate::ui::kit::{
    AnimatedIcon, Icon, IconSize, KitTooltip, PopupContent, PopupHorizontalAlign, PopupPresence, StaggeredRow,
    anchor_popup_origin, focus_ring_border, use_last_some,
};
use crate::ui::kit::{MorphPopup, SelectionPlate, surface_glass};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, Rgba, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{ServiceId, ServiceStatus, SidebarSide};
use zendia_browser_core::modules::{ExtensionId, SAMPLE_EXTENSION_ID, service_status_in};
use zendia_browser_core::settings::SettingsGroupId;
use zendia_browser_core::site_info::{
    ContentBlockingStatus, ExtensionStore, PermissionState, SiteExtension, SiteInfo, SiteSecurityState,
};

/// Matches Zen's `#zen-unified-site-data-panel { --panel-width: 220px; }`.
const SITE_PANEL_WIDTH: f32 = 220.0;
/// Matches Zen's `#zen-site-data-addons[overflowing="true"] { max-height: 420px; }`.
const EXTENSIONS_MAX_HEIGHT: f32 = 420.0;
/// Exact tile dimensions from `#zen-site-data-addons > *`: `44px` wide × `34px` (`--size-item-large`) tall, `8px` gap.
/// Four tiles + three gaps = `44*4 + 8*3 = 200px`, fitting inside `220 - 2*9 = 202px`.
const EXT_TILE_WIDTH: f32 = 44.0;
const EXT_TILE_HEIGHT: f32 = 34.0;
const EXT_TILE_GAP: f32 = 8.0;
const SECTION_LINK_FADE: Duration = Duration::from_millis(150);
/// The fork's menus measure 203 px wide in its build (`#zenSiteDataActions`); the extension menu takes the same, and the
/// `...` menu the width of its icons more.
const EXT_MENU_WIDTH: f32 = 284.0;
const MORE_MENU_WIDTH: f32 = 224.0;

/// Computes the global `(x, y)` origin for the Site Data Panel anchored to `anchor`, clamped inside `window_size`.
pub fn compute_site_panel_origin(anchor: AnchorRect, panel_size: (f32, f32), window_size: (f32, f32)) -> (f32, f32) {
    let desired_x = if anchor.x > window_size.0 * 0.5 {
        // Right-side sidebar / trailing toolbar: right-align under the URL bar's site button.
        anchor.x + anchor.width + 6.0 - panel_size.0
    } else {
        // Left-side sidebar / leading toolbar: align panel left edge to the site button.
        anchor.x
    };
    let desired = (desired_x, anchor.y + anchor.height + 6.0);
    clamp_popup_origin(desired, panel_size, window_size, 8.0)
}

/// Window-root overlay rendering [`SiteDataPanelCard`] anchored to the LocationBar's identity/site-data button.
#[derive(Clone, PartialEq)]
pub struct SiteDataPanelOverlay;

impl Component for SiteDataPanelOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let state = use_address_bar_state();
        let is_open = *state.site_panel_open.read();
        let anchor = *state.site_panel_anchor.read();
        let mut open_seq = use_state(|| 0u64);
        let mut was_open = use_state(|| is_open);
        if *was_open.peek() != is_open {
            was_open.set(is_open);
            if is_open {
                let next = open_seq.peek().wrapping_add(1);
                open_seq.set(next);
            }
        }

        let (site_info, extensions) = {
            let model = core.model().read();
            let mut extensions = model.site_extensions.clone();
            extensions.retain(|item| item.extension_id().is_none_or(|id| model.extension_shows_here(&id)));
            (model.active_site_info(), extensions)
        };

        let root_size = *Platform::get().current_window().root_size.read();
        let window_size = (root_size.width.max(320.0), root_size.height.max(240.0));
        let ext_rows = ((extensions.len() + 1) as f32 / 4.0).ceil().max(1.0);
        let ext_h = (ext_rows * (EXT_TILE_HEIGHT + EXT_TILE_GAP)).min(EXTENSIONS_MAX_HEIGHT);
        let est_height = 200.0 + ext_h + site_info.visible_permissions().len() as f32 * 42.0;
        // The card's height as last laid out, so the morph lands on it.
        let mut card_height = use_state(|| None::<f32>);
        let panel_height = card_height.read().unwrap_or(est_height);
        let origin = compute_site_panel_origin(anchor, (SITE_PANEL_WIDTH, panel_height), window_size);
        let seq = *open_seq.read();
        // While one of the card's menus or its dialog is open, Escape closes that, not the panel.
        let mut menu_open = use_state(|| false);
        let reduce_motion = crate::ui::liquid_glass::use_glass_appearance().reduce_motion;

        // It morphs out of its button and back, as the gallery's menu does (LiquidGlassMotion.md §6.5).
        MorphPopup::new(
            is_open,
            (anchor.x, anchor.y, anchor.width, anchor.height),
            origin,
            (SITE_PANEL_WIDTH, panel_height),
        )
        .radius(16.0)
        .on_dismiss(move |_| state.close_site_panel())
        .on_escape(move |_| {
            if !*menu_open.peek() {
                state.close_site_panel();
            }
        })
        .content(
            PopupContent::new(seq).animate_on_mount(true).child(
                SiteDataPanelCard::new(site_info, extensions)
                    .pops_in(reduce_motion)
                    .stagger_trigger(seq)
                    .on_height(move |h: f32| {
                        if *card_height.peek() != Some(h) {
                            card_height.set(Some(h));
                        }
                    })
                    .on_menu_open_changed(move |open: bool| menu_open.set_if_modified(open))
                    .on_close(move |_| state.close_site_panel()),
            ),
        )
    }
}

/// Reusable Site Data Panel card rendered both inside [`SiteDataPanelOverlay`] and inline in the gallery.
#[derive(Clone, PartialEq)]
pub struct SiteDataPanelCard {
    site_info: SiteInfo,
    extensions: Vec<SiteExtension>,
    on_close: Option<EventHandler<()>>,
    /// Told whether one of the card's menus or its dialog is open.
    on_menu_open_changed: Option<EventHandler<bool>>,
    /// Each new value cascades the extension tiles in again (the panel's open count); `0` draws them at rest.
    stagger_trigger: u64,
    /// Whether its glass pops in when mounted; not when it lands from a morph out of its button.
    pops_in: bool,
    /// Told the card's height as laid out, so the morph lands on it.
    on_height: Option<EventHandler<f32>>,
    key: DiffKey,
}

impl KeyExt for SiteDataPanelCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SiteDataPanelCard {
    pub fn new(site_info: SiteInfo, extensions: Vec<SiteExtension>) -> Self {
        Self {
            site_info,
            extensions,
            on_close: None,
            on_menu_open_changed: None,
            stagger_trigger: 0,
            pops_in: true,
            on_height: None,
            key: DiffKey::None,
        }
    }

    pub fn pops_in(mut self, pops_in: bool) -> Self {
        self.pops_in = pops_in;
        self
    }

    pub fn on_height(mut self, handler: impl Into<EventHandler<f32>>) -> Self {
        self.on_height = Some(handler.into());
        self
    }

    pub fn stagger_trigger(mut self, trigger: u64) -> Self {
        self.stagger_trigger = trigger;
        self
    }

    pub fn on_close(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_close = Some(handler.into());
        self
    }

    pub fn on_menu_open_changed(mut self, handler: impl Into<EventHandler<bool>>) -> Self {
        self.on_menu_open_changed = Some(handler.into());
        self
    }
}

/// Computes Zen's `--zen-sidebar-themed-icon-fill` color (used on active bookmark tile and enabled setting circles).
fn themed_icon_fill(theme: &crate::ui::theme::ResolvedTheme) -> (Color, Color) {
    match theme.scheme {
        ResolvedScheme::Dark => {
            // color-mix(in srgb, var(--zen-colors-primary) 15%, #ebebeb) -> crisp light circle + dark ink glyph.
            (Color::from_rgb(235, 235, 238), Color::from_rgb(24, 26, 36))
        }
        ResolvedScheme::Light => {
            // color-mix(in srgb, var(--zen-primary-color) 50%, black) -> deep navy-blue circle + white glyph.
            let fill = theme.palette.blue.mix(Rgba::rgb(0, 0, 0), 0.50).to_color();
            (fill, Color::WHITE)
        }
    }
}

/// Returns the foreground icon color for an extension tile (uBlock uses its signature crimson shield).
fn extension_icon_color(ext: &SiteExtension, theme: &crate::ui::theme::ResolvedTheme) -> Color {
    let is_ublock = ext.extension_id().is_some_and(|id| id.as_str() == SAMPLE_EXTENSION_ID)
        || ext.name.to_ascii_lowercase().contains("ublock");
    if is_ublock {
        if theme.scheme.is_dark() {
            Color::from_rgb(212, 62, 62)
        } else {
            Color::from_rgb(138, 18, 22)
        }
    } else if theme.scheme.is_dark() {
        Color::from_argb(232, 255, 255, 255)
    } else {
        Color::from_argb(220, 24, 26, 36)
    }
}

impl Component for SiteDataPanelCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut more_open = use_state(|| false);
        let mut blocked_list_open = use_state(|| false);
        let mut more_hovered = use_state(|| false);
        let mut more_pressed = use_state(|| false);
        let mut more_anchor = use_state(AnchorRect::default);
        let mut security_hovered = use_state(|| false);
        let mut security_pressed = use_state(|| false);
        let mut reader_hovered = use_state(|| false);
        let mut reader_pressed = use_state(|| false);
        let mut ext_section_hovered = use_state(|| false);
        let mut settings_section_hovered = use_state(|| false);
        let mut manage_hovered = use_state(|| false);
        let mut settings_more_hovered = use_state(|| false);
        // The open tile menu: an extension's right-click menu or the `+` tile's store choice, as (menu key, anchor).
        // Its rows are in `ext_menu_entries`.
        let mut ext_ctx_menu = use_state(|| None::<(String, AnchorRect)>);
        let mut add_tile_anchor = use_state(AnchorRect::default);
        let sec_a11y = use_a11y();
        let reader_a11y = use_a11y();
        let more_a11y = use_a11y();
        let sec_focus = use_focus(sec_a11y);
        let reader_focus = use_focus(reader_a11y);
        let more_focus = use_focus(more_a11y);
        let mut vim_cursor = use_state(|| 0usize);
        let mut vim_kbd_active = use_state(|| false);
        let mut sub_cursor = use_state(|| 0usize);
        // The open extension menu's rows, asked from the extension when it opened.
        let mut ext_menu_entries = use_state(Vec::<SiteMenuEntry>::new);
        let mut remove_dialog = use_state(|| None::<(ExtensionId, String)>);
        let mut remove_report = use_state(|| false);
        let mut reported_menu_open = use_state(|| false);
        let any_menu_open = ext_ctx_menu.read().is_some() || *more_open.read() || remove_dialog.read().is_some();
        if *reported_menu_open.peek() != any_menu_open {
            reported_menu_open.set(any_menu_open);
            if let Some(handler) = &self.on_menu_open_changed {
                handler.call(any_menu_open);
            }
        }

        let ext_hover_state = *ext_section_hovered.read();
        let ext_link_anim = use_animation_with_dependencies(&ext_hover_state, move |conf, hovered| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *hovered { (0.0, 0.5) } else { (0.5, 0.0) };
            AnimNum::new(from, to)
                .duration(SECTION_LINK_FADE)
                .ease(Ease::InOut)
                .function(motion::ease_out_fn())
        });
        let settings_hover_state = *settings_section_hovered.read();
        let settings_link_anim = use_animation_with_dependencies(&settings_hover_state, move |conf, hovered| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *hovered { (0.0, 0.5) } else { (0.5, 0.0) };
            AnimNum::new(from, to)
                .duration(SECTION_LINK_FADE)
                .ease(Ease::InOut)
                .function(motion::ease_out_fn())
        });

        let (ext_service_status, reverse_header) = {
            let model = core.model().read();
            let status = service_status_in(&model.services, ServiceId::ExtensionServer);
            let reverse = model.layout.sidebar_side == SidebarSide::Left && !model.layout.has_top_toolbar();
            (status, reverse)
        };

        // Exact `--arrowpanel-background` from `zen-theme.css:260`: light `rgb(244, 244, 244)`, dark `rgb(31, 31, 31)`.
        let panel_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_rgb(31, 31, 31),
            ResolvedScheme::Light => Color::from_rgb(244, 244, 244),
        };
        let divider_color = match theme.scheme {
            ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.06).to_color(),
            ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.06).to_color(),
        };
        let primary_text = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(235, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(228, 22, 24, 34),
        };
        let link_hover_bg = match theme.scheme {
            ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color(),
            ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.10).to_color(),
        };

        // The fork's reader view is `about:reader`: no Share, no Settings section, and a "Not Secure" pill.
        let reader_active = self.site_info.reader_mode_active;
        let is_web = self.site_info.security.is_web_page() && !reader_active;
        // The fork enables Share only when the page's scheme starts with `http`.
        let can_share = self.site_info.origin.starts_with("http") && !reader_active;
        let pill_state = if reader_active {
            SiteSecurityState::NotSecure
        } else {
            self.site_info.security
        };
        // On secure internal pages the fork hides the whole footer, `...` included.
        let show_footer = self.site_info.security != SiteSecurityState::Internal;
        let origin = self.site_info.origin.clone();
        let root_size = *Platform::get().current_window().root_size.read();
        let window_size = (root_size.width.max(320.0), root_size.height.max(240.0));

        // Top action row (`#zen-site-data-header`): Share, Screenshot, Bookmark (Boosts omitted per user decision).
        // Mirrors order on left single-toolbar via `flex-direction: row-reverse` (`zen-single-components.css:570-572`).
        let share_core = core.clone();
        let shot_core = core.clone();
        let bookmark_core = core.clone();
        let close_share = self.on_close.clone();
        let close_shot = self.on_close.clone();

        let mut header_tiles = vec![
            SiteActionTile {
                icon: "share",
                label: "Share This Page",
                active: false,
                enabled: can_share,
                on_press: EventHandler::new(move |_| {
                    // Linux has no share sheet, so the fork copies the URL and says so in a toast.
                    share_core.invoke_or_log(Command::AddressBarCopyCurrentUrl);
                    if let Some(close) = &close_share {
                        close.call(());
                    }
                }),
                key: DiffKey::from(&"site-act-share"),
            }
            .into_element(),
            SiteActionTile {
                icon: "screenshot",
                label: "Take a Screenshot",
                active: false,
                enabled: true,
                on_press: EventHandler::new(move |_| {
                    shot_core.invoke_or_log(Command::SiteScreenshot { tab_id: None });
                    if let Some(close) = &close_shot {
                        close.call(());
                    }
                }),
                key: DiffKey::from(&"site-act-screenshot"),
            }
            .into_element(),
            SiteActionTile {
                // Bookmarked: the ribbon's star draws in (IconGuide.md, section 6).
                icon: if self.site_info.bookmarked {
                    "bookmarked"
                } else {
                    "bookmark"
                },
                label: "Bookmark This Page",
                active: self.site_info.bookmarked,
                enabled: true,
                on_press: EventHandler::new(move |_| {
                    // The fork's star: bookmark the page if needed and open the bookmark panel in place of this one.
                    bookmark_core.invoke_or_log(Command::SiteBookmarkEdit { tab_id: None });
                }),
                key: DiffKey::from(&"site-act-bookmark"),
            }
            .into_element(),
        ];
        if reverse_header {
            header_tiles.reverse();
        }

        let action_row = rect()
            .width(Size::fill())
            .padding(Gaps::new(10.0, 9.0, 8.0, 9.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .spacing(8.0)
            .children(header_tiles);

        // Extensions section (`#zen-site-data-section-addons`): wrapping row of 44x34px tiles, badge count on icon,
        // right-click context menu (Pin to Toolbar / Manage / Remove), and `+` tile always last.
        let manage_ext_core = core.clone();
        let close_manage_ext = self.on_close.clone();
        let extensions_paused = match &ext_service_status {
            ServiceStatus::Running => false,
            ServiceStatus::Stopped { reason } if reason.as_deref() == Some("stub mode") => false,
            _ => true,
        };

        let stagger_trigger = self.stagger_trigger;
        let tile_count = self.extensions.len();
        let ext_tiles: Vec<Element> = self
            .extensions
            .iter()
            .enumerate()
            .map(|(index, ext)| {
                let ext_core = core.clone();
                let ext_id = ext.extension_id();
                let ext_cmd = ext.command.clone();
                let close_ext = self.on_close.clone();
                let ctx_ext_id = ext_id.clone();
                let ctx_ext_name = ext.name.clone();
                let ctx_core = core.clone();
                let tile = SiteExtensionTile {
                    extension: ext.clone(),
                    paused: extensions_paused,
                    usable: ext.enabled && !extensions_paused,
                    on_press: EventHandler::new(move |_| {
                        if let Some(id) = &ext_id {
                            ext_core.invoke_or_log(Command::ExtensionInvokeAction {
                                extension_id: id.clone(),
                            });
                        } else if let Ok(parsed) = Command::from_name_and_args(&ext_cmd, &[]) {
                            ext_core.invoke_or_log(parsed);
                        }
                        if let Some(close) = &close_ext {
                            close.call(());
                        }
                    }),
                    on_context_menu: EventHandler::new(move |anchor: AnchorRect| {
                        if let Some(id) = &ctx_ext_id {
                            more_open.set_if_modified(false);
                            let removable = !ctx_core.model().peek().extension(id).is_some_and(|info| info.is_system);
                            let menu = ctx_core.extension_action_menu(id);
                            ext_menu_entries.set(extension_menu_entries(
                                id,
                                &ctx_ext_name,
                                removable,
                                &menu,
                                index,
                                tile_count,
                            ));
                            sub_cursor.set(0);
                            ext_ctx_menu.set(Some((id.0.clone(), anchor)));
                        }
                    }),
                    key: DiffKey::from(&ext.id.0),
                }
                .into_element();
                // The tiles cascade in after the panel settles, as menu rows do.
                if stagger_trigger > 0 {
                    StaggeredRow::new(index)
                        .trigger(stagger_trigger)
                        .shrink()
                        .key(("ext-stagger", ext.id.0.clone()))
                        .child(tile)
                        .into_element()
                } else {
                    tile
                }
            })
            .collect();

        let ext_grid_inner = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::wrap())
            .spacing(EXT_TILE_GAP)
            .children(ext_tiles)
            .child(SiteAddExtensionTile {
                open: ext_ctx_menu
                    .read()
                    .as_ref()
                    .is_some_and(|(key, _)| key == ADD_TILE_MENU_KEY),
                on_area: EventHandler::new(move |area: AnchorRect| add_tile_anchor.set_if_modified(area)),
                on_press: EventHandler::new(move |_| {
                    let already_open = ext_ctx_menu
                        .peek()
                        .as_ref()
                        .is_some_and(|(key, _)| key == ADD_TILE_MENU_KEY);
                    if already_open {
                        ext_ctx_menu.set(None);
                    } else {
                        more_open.set_if_modified(false);
                        ext_menu_entries.set(store_menu_entries());
                        sub_cursor.set(0);
                        ext_ctx_menu.set(Some((ADD_TILE_MENU_KEY.to_string(), *add_tile_anchor.peek())));
                    }
                }),
            });

        // `#zen-site-data-addons[overflowing="true"]`: cap at 420px with scrolling and subtle bottom fade mask.
        let estimated_ext_rows = ((self.extensions.len() + 1) as f32 / 4.0).ceil();
        let ext_overflows = estimated_ext_rows * (EXT_TILE_HEIGHT + EXT_TILE_GAP) > EXTENSIONS_MAX_HEIGHT;
        let ext_grid: Element = if ext_overflows {
            let fade_grad = LinearGradient::new()
                .angle(180.0)
                .stop((
                    Rgba::from_rgb_alpha(panel_bg.r(), panel_bg.g(), panel_bg.b(), 0.0).to_color(),
                    0.0,
                ))
                .stop((panel_bg, 100.0));
            rect()
                .width(Size::fill())
                .height(Size::px(EXTENSIONS_MAX_HEIGHT))
                .child(
                    ScrollView::new()
                        .width(Size::fill())
                        .height(Size::fill())
                        .child(ext_grid_inner),
                )
                .child(
                    rect()
                        .position(Position::new_absolute().bottom(0.0).left(0.0).right(0.0))
                        .width(Size::percent(100.0))
                        .height(Size::px(22.0))
                        .background(fade_grad)
                        .interactive(false),
                )
                .into_element()
        } else {
            ext_grid_inner.into_element()
        };

        // `.zen-site-data-section-header > label:nth-child(2)`: opacity 0, 0.5 while the section is hovered.
        let ext_manage_opacity = ext_link_anim.get().value().clamp(0.0, 0.5);
        let extensions_section = rect()
            .width(Size::fill())
            .padding(Gaps::new(9.0, 9.0, 8.0, 9.0))
            .spacing(8.0)
            .on_pointer_over(move |_| ext_section_hovered.set_if_modified(true))
            .on_pointer_out(move |_| ext_section_hovered.set_if_modified(false))
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .child(
                        label()
                            .text("Extensions")
                            .font_size(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(primary_text),
                    )
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(4.0)
                            .maybe_child(extensions_paused.then(|| {
                                let status_label = if matches!(ext_service_status, ServiceStatus::Restarting) {
                                    "Restarting"
                                } else {
                                    "Paused"
                                };
                                rect()
                                    .padding(Gaps::new(1.5, 6.0, 1.5, 6.0))
                                    .corner_radius(CornerRadius::new_all(999.0))
                                    .background(theme.rgba(ThemeRole::Warning).with_alpha(0.18).to_color())
                                    .child(
                                        label()
                                            .text(status_label)
                                            .font_size(10.0)
                                            .font_weight(FontWeight::SEMI_BOLD)
                                            .color(theme.color(ThemeRole::Warning)),
                                    )
                            }))
                            .maybe_child((ext_manage_opacity > 0.01).then(|| {
                                rect()
                                    .padding(Gaps::new(2.0, 6.0, 2.0, 6.0))
                                    .corner_radius(CornerRadius::new_all(6.0))
                                    .background(if *manage_hovered.read() {
                                        link_hover_bg
                                    } else {
                                        Color::TRANSPARENT
                                    })
                                    .opacity(ext_manage_opacity)
                                    .cursor(CursorIcon::Pointer)
                                    .a11y_role(AccessibilityRole::Button)
                                    .a11y_alt("Manage extensions")
                                    .on_pointer_over(move |_| manage_hovered.set_if_modified(true))
                                    .on_pointer_out(move |_| manage_hovered.set_if_modified(false))
                                    .on_press(move |e: Event<PressEventData>| {
                                        e.stop_propagation();
                                        manage_ext_core.invoke_or_log(Command::SettingsOpen {
                                            group: Some(SettingsGroupId::Extensions),
                                        });
                                        if let Some(close) = &close_manage_ext {
                                            close.call(());
                                        }
                                    })
                                    .child(
                                        label()
                                            .text("Manage")
                                            .font_size(11.0)
                                            .font_weight(FontWeight::MEDIUM)
                                            .color(primary_text),
                                    )
                            })),
                    ),
            )
            .child(ext_grid);

        // Settings section (`#zen-site-data-settings-list`): Tracking Protection + permissions + cookies/site data.
        let tp_core = core.clone();
        let tp_origin = origin.clone();
        let content_blocking = self.site_info.content_blocking.clone();
        let tp_row = is_web.then(|| {
            let enabled = content_blocking
                .as_ref()
                .map(|cb| cb.status.is_enabled())
                .unwrap_or(self.site_info.tracking_protection_enabled);
            let blocked_count = content_blocking
                .as_ref()
                .map(|cb| cb.blocked_resources.len())
                .unwrap_or(0);
            let subtitle = match &content_blocking {
                Some(cb) if !cb.status.is_enabled() => cb.status.label().to_string(),
                Some(_) if blocked_count > 0 => format!("Enabled · {blocked_count} blocked"),
                Some(cb) if cb.status == ContentBlockingStatus::NoRules => cb.status.label().to_string(),
                _ => {
                    if enabled {
                        "Enabled".to_string()
                    } else {
                        "Disabled".to_string()
                    }
                }
            };
            SiteSettingRow {
                icon: if enabled {
                    "tracking-protection"
                } else {
                    "tracking-protection-off"
                },
                title: "Tracking Protection".to_string(),
                subtitle,
                active: enabled,
                on_press: EventHandler::new(move |_| {
                    tp_core.invoke_or_log(Command::SiteTrackingProtectionToggle {
                        origin: Some(tp_origin.clone()),
                    });
                }),
                key: DiffKey::from(&"site-setting-tracking"),
            }
        });

        let blocked_disclosure: Option<Element> = content_blocking.as_ref().and_then(|cb| {
            if !is_web {
                return None;
            }
            let count = cb.blocked_resources.len();
            let expanded = *blocked_list_open.read();
            let header_label = if count == 0 {
                "Nothing blocked on this page".to_string()
            } else if count == 1 {
                "1 blocked resource".to_string()
            } else {
                format!("{count} blocked resources")
            };
            let list_rows: Vec<Element> = cb
                .blocked_resources
                .iter()
                .take(8)
                .enumerate()
                .map(|(idx, res)| {
                    rect()
                        .key(("blk", idx))
                        .width(Size::fill())
                        .padding(Gaps::new(2.0, 4.0, 2.0, 4.0))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(6.0)
                        .child(
                            label()
                                .text(res.host.clone())
                                .width(Size::flex(1.0))
                                .font_size(10.5)
                                .font_family("monospace")
                                .color(primary_text)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .child(
                            label()
                                .text(res.kind.clone())
                                .font_size(9.5)
                                .color(theme.color(ThemeRole::TextMuted))
                                .max_lines(1),
                        )
                        .into_element()
                })
                .collect();
            Some(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(2.0, 4.0, 4.0, 6.0))
                    .spacing(3.0)
                    .child(
                        Pressable::new(6.0).width(Size::fill()).child(
                            rect()
                                .width(Size::fill())
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::center())
                                .spacing(5.0)
                                .cursor(if count > 0 {
                                    CursorIcon::Pointer
                                } else {
                                    CursorIcon::Default
                                })
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    if count > 0 {
                                        let next = !*blocked_list_open.peek();
                                        blocked_list_open.set(next);
                                    }
                                })
                                .maybe_child((count > 0).then(|| {
                                    Icon::new(if expanded { "chevron-down" } else { "chevron-right" })
                                        .size(IconSize::Small)
                                        .role(ThemeRole::TextMuted)
                                }))
                                .child(
                                    label()
                                        .text(header_label)
                                        .font_size(10.5)
                                        .color(theme.color(ThemeRole::TextMuted))
                                        .max_lines(1),
                                ),
                        ),
                    )
                    .maybe_child((expanded && !list_rows.is_empty()).then(|| {
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(4.0, 4.0, 4.0, 8.0))
                            .corner_radius(CornerRadius::new_all(6.0))
                            .background(divider_color)
                            .spacing(2.0)
                            .children(list_rows)
                    }))
                    .into_element(),
            )
        });

        let perm_rows: Vec<Element> = self
            .site_info
            .visible_permissions()
            .into_iter()
            .map(|perm| {
                let perm_core = core.clone();
                let perm_origin = origin.clone();
                let kind = perm.kind;
                let current = perm.state;
                let next_state = current.toggled();
                SiteSettingRow {
                    icon: kind.icon_for(current),
                    title: kind.label().to_string(),
                    subtitle: current.label().to_string(),
                    active: current.is_allowing(),
                    on_press: EventHandler::new(move |_| {
                        // The fork leaves states other than allow and block (cookies for the session) as they are.
                        if next_state != current {
                            perm_core.invoke_or_log(Command::SitePermissionSet {
                                origin: Some(perm_origin.clone()),
                                permission: kind,
                                state: next_state,
                            });
                        }
                    }),
                    key: DiffKey::from(&kind.as_str()),
                }
                .into_element()
            })
            .collect();

        // The fork hides the Settings section when it has no rows.
        let has_settings_rows = tp_row.is_some() || !perm_rows.is_empty();

        let settings_more_core = core.clone();
        let settings_more_opacity = settings_link_anim.get().value().clamp(0.0, 0.5);
        let settings_section = rect()
            .width(Size::fill())
            .padding(Gaps::new(9.0, 9.0, 8.0, 9.0))
            // `.zen-site-data-section { gap: 2px }` between the header and the list; each row is 42 px tall.
            .spacing(2.0)
            .on_pointer_over(move |_| settings_section_hovered.set_if_modified(true))
            .on_pointer_out(move |_| settings_section_hovered.set_if_modified(false))
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .child(
                        label()
                            .text("Settings")
                            .font_size(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(primary_text),
                    )
                    .maybe_child((settings_more_opacity > 0.01).then(|| {
                        rect()
                            .padding(Gaps::new(2.0, 6.0, 2.0, 6.0))
                            .corner_radius(CornerRadius::new_all(6.0))
                            .background(if *settings_more_hovered.read() {
                                link_hover_bg
                            } else {
                                Color::TRANSPARENT
                            })
                            .opacity(settings_more_opacity)
                            .cursor(CursorIcon::Pointer)
                            .a11y_role(AccessibilityRole::Button)
                            .a11y_alt("More site settings")
                            .on_pointer_over(move |_| settings_more_hovered.set_if_modified(true))
                            .on_pointer_out(move |_| settings_more_hovered.set_if_modified(false))
                            .on_press(move |e: Event<PressEventData>| {
                                e.stop_propagation();
                                // The fork's "More" opens Page Info on Permissions and leaves the panel open.
                                settings_more_core.invoke_or_log(Command::PageInfoOpen {
                                    tab_id: None,
                                    section: zendia_browser_core::site_info::PageInfoSection::Permissions,
                                });
                            })
                            .child(
                                label()
                                    .text("More")
                                    .font_size(11.0)
                                    .font_weight(FontWeight::MEDIUM)
                                    .color(primary_text),
                            )
                    })),
            )
            // `#zen-site-data-settings-list`: no gap between rows (the section's 2 px gap is above the list). The fork
            // lists the site's permissions first and Tracking Protection last.
            .child(
                rect()
                    .width(Size::fill())
                    .children(perm_rows)
                    .maybe_child(tp_row)
                    .maybe_child(blocked_disclosure),
            );

        // Footer (`#zen-site-data-footer`): Security pill (hidden on internal pages) + optional Reader Mode + `...`.
        let show_security_badge = self.site_info.security != SiteSecurityState::Internal;
        // `#zen-site-data-security-info:not([identity="secure"]) *` is red in the fork, "Extension" included.
        let is_warning = pill_state != SiteSecurityState::Secure;
        let interactive_rest = match theme.scheme {
            ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.055).to_color(),
            ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.055).to_color(),
        };
        let interactive_hover = match theme.scheme {
            ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.105).to_color(),
            ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.105).to_color(),
        };
        let sec_fg = if is_warning {
            // `light-dark(var(--color-red-70), var(--color-red-30))` from the fork's build: #69172d / #ff8998.
            match theme.scheme {
                ResolvedScheme::Dark => Color::from_rgb(0xff, 0x89, 0x98),
                ResolvedScheme::Light => Color::from_rgb(0x69, 0x17, 0x2d),
            }
        } else {
            match theme.scheme {
                ResolvedScheme::Dark => Color::from_argb(215, 255, 255, 255),
                ResolvedScheme::Light => Color::from_argb(210, 22, 24, 34),
            }
        };

        let sec_icon: Element = Icon::new(pill_state.icon())
            .size(IconSize::Regular)
            .color(sec_fg)
            .into_element();

        let pill_core = core.clone();
        let pill_key_core = core.clone();
        let security_badge = show_security_badge.then(|| {
            rect()
                .a11y_id(sec_a11y)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(format!(
                    "Connection security: {}. Click for details.",
                    pill_state.label()
                ))
                .height(Size::px(30.0))
                .padding(Gaps::new(0.0, 10.0, 0.0, 8.0))
                .spacing(5.0)
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .corner_radius(CornerRadius::new_all(6.0))
                .background(if *security_hovered.read() {
                    interactive_hover
                } else {
                    interactive_rest
                })
                .scale(if *security_pressed.read() { 0.95 } else { 1.0 })
                .border(focus_ring_border(sec_focus() == Focus::Keyboard, &theme, Border::new()))
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(move |_| security_hovered.set_if_modified(true))
                .on_pointer_out(move |_| {
                    security_hovered.set_if_modified(false);
                    security_pressed.set_if_modified(false);
                })
                .on_pointer_down(move |_| security_pressed.set_if_modified(true))
                .on_global_pointer_up(move |_| security_pressed.set_if_modified(false))
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    pill_core.invoke_or_log(Command::SiteIdentityOpen);
                })
                .on_key_down(move |e: Event<KeyboardEventData>| {
                    if matches!(e.key, Key::Named(NamedKey::Enter)) || e.key == Key::Character(" ".into()) {
                        e.stop_propagation();
                        e.prevent_default();
                        pill_key_core.invoke_or_log(Command::SiteIdentityOpen);
                    }
                })
                .child(sec_icon)
                .child(
                    label()
                        .text(pill_state.label())
                        .font_size(12.5)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(sec_fg),
                )
        });

        let reader_core = core.clone();
        let close_reader = self.on_close.clone();
        // `#zen-site-data-reader-mode`: shown only on pages reader view can read, or while in it; when hidden it keeps
        // its 30 px slot (`visibility: hidden`). Active in reader view, with the icon in the theme's primary colour.
        let show_reader = (is_web || reader_active) && (self.site_info.reader_mode_available || reader_active);
        let reader_label = if reader_active {
            "Close Reader View"
        } else {
            "Enter Reader View"
        };
        let reader_button: Element = if show_reader {
            KitTooltip::new(reader_label)
                .child(
                    rect()
                        .a11y_id(reader_a11y)
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt(reader_label)
                        .width(Size::px(30.0))
                        .height(Size::px(30.0))
                        .corner_radius(CornerRadius::new_all(6.0))
                        .background(if *reader_hovered.read() {
                            interactive_hover
                        } else {
                            interactive_rest
                        })
                        .scale(if *reader_pressed.read() { 0.95 } else { 1.0 })
                        .border(focus_ring_border(
                            reader_focus() == Focus::Keyboard,
                            &theme,
                            Border::new(),
                        ))
                        .center()
                        .cursor(CursorIcon::Pointer)
                        .on_pointer_over(move |_| reader_hovered.set_if_modified(true))
                        .on_pointer_out(move |_| {
                            reader_hovered.set_if_modified(false);
                            reader_pressed.set_if_modified(false);
                        })
                        .on_pointer_down(move |_| reader_pressed.set_if_modified(true))
                        .on_global_pointer_up(move |_| reader_pressed.set_if_modified(false))
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            reader_core.invoke_or_log(Command::SiteReaderModeToggle { tab_id: None });
                            if let Some(close) = &close_reader {
                                close.call(());
                            }
                        })
                        .child(Icon::new("reader-mode").size(IconSize::Regular).role(if reader_active {
                            ThemeRole::Accent
                        } else {
                            ThemeRole::Text
                        })),
                )
                .into_element()
        } else {
            rect().width(Size::px(30.0)).height(Size::px(30.0)).into_element()
        };

        let more_button = rect()
            .a11y_id(more_a11y)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("More site actions")
            .width(Size::px(30.0))
            .height(Size::px(30.0))
            .corner_radius(CornerRadius::new_all(999.0))
            .background(if *more_hovered.read() || *more_open.read() {
                interactive_hover
            } else {
                interactive_rest
            })
            .scale(if *more_pressed.read() { 0.95 } else { 1.0 })
            .border(focus_ring_border(
                more_focus() == Focus::Keyboard,
                &theme,
                Border::new(),
            ))
            .center()
            .cursor(CursorIcon::Pointer)
            .on_sized(move |e: Event<SizedEventData>| {
                more_anchor.set_if_modified(AnchorRect::from_area(e.area));
            })
            .on_pointer_over(move |_| more_hovered.set_if_modified(true))
            .on_pointer_out(move |_| {
                more_hovered.set_if_modified(false);
                more_pressed.set_if_modified(false);
            })
            .on_pointer_down(move |_| more_pressed.set_if_modified(true))
            .on_global_pointer_up(move |_| more_pressed.set_if_modified(false))
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                let next = !*more_open.peek();
                more_open.set(next);
                if next {
                    ext_ctx_menu.set_if_modified(None);
                }
            })
            .on_key_down(move |e: Event<KeyboardEventData>| {
                if matches!(e.key, Key::Named(NamedKey::Enter)) || e.key == Key::Character(" ".into()) {
                    e.stop_propagation();
                    e.prevent_default();
                    let next = !*more_open.peek();
                    more_open.set(next);
                    if next {
                        ext_ctx_menu.set_if_modified(None);
                    }
                }
            })
            .child(Icon::new("menu").size(IconSize::Regular).role(ThemeRole::Text));

        let footer = rect()
            .width(Size::fill())
            .padding(Gaps::new(2.0, 8.0, 8.0, 8.0))
            .spacing(8.0)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(1.0))
                    .background(divider_color),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    // `#zen-site-data-footer { gap: 8px }`.
                    .spacing(8.0)
                    // The fork's order: the pill, the reader button beside it, then `...` at the far end.
                    .maybe_child(security_badge)
                    .child(reader_button)
                    .child(rect().width(Size::flex(1.0)))
                    .child(more_button),
            );

        // `#zenSiteDataActions`: opens below the `...` button, its left edge on the button's (`after_start`).
        let actions_entries = actions_menu_entries(&origin);
        // Mounted while it opens and closes: it grows out of the button on glass's spring and back (PopupPresence).
        let more_is_open = *more_open.read();
        let more_popup = Some({
            let anchor = *more_anchor.read();
            let height = site_menu_height(&actions_entries);
            let (ox, oy) = anchor_popup_origin(
                anchor,
                (MORE_MENU_WIDTH, height),
                window_size,
                PopupHorizontalAlign::Start,
                0.0,
                8.0,
            );
            let entries = actions_entries.clone();
            let run_core = core.clone();
            let run_close = self.on_close.clone();
            rect()
                .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL + 1))
                .position(Position::new_global().left(ox).top(oy))
                .child(
                    PopupPresence::inline(more_is_open)
                        .animate_on_mount(true)
                        .child(SiteMenuCard {
                            entries: actions_entries.clone(),
                            width: MORE_MENU_WIDTH,
                            cursor: (*vim_kbd_active.read()).then(|| *sub_cursor.read()),
                            on_activate: EventHandler::new(move |index: usize| {
                                more_open.set(false);
                                if let Some(SiteMenuEntry::Item { action, .. }) = entries.get(index) {
                                    run_site_menu_action(
                                        &run_core,
                                        &run_close,
                                        remove_dialog,
                                        remove_report,
                                        action.clone(),
                                    );
                                }
                            }),
                        }),
                )
                .interactive(more_is_open)
        });

        // `#unified-extensions-context-menu` for a tile: opens where the pointer was, as a context menu does. It stays
        // mounted for its exit motion, showing the extension it was opened for.
        let ctx_menu_now = ext_ctx_menu.read().clone();
        let ctx_menu_open = ctx_menu_now.is_some();
        let shown_ctx_menu = use_last_some(&ctx_menu_now);
        let ext_entries = ext_menu_entries.read().clone();
        let ext_menu_popup = shown_ctx_menu.map(|(menu_key, anchor)| {
            let menu_seq = menu_key.bytes().fold(u64::from(anchor.x.to_bits()), |h, b| {
                h.wrapping_mul(31).wrapping_add(u64::from(b))
            });
            let height = site_menu_height(&ext_entries);
            let (ox, oy) = anchor_popup_origin(
                anchor,
                (EXT_MENU_WIDTH, height),
                window_size,
                PopupHorizontalAlign::Start,
                0.0,
                8.0,
            );
            let entries = ext_entries.clone();
            let run_core = core.clone();
            let run_close = self.on_close.clone();
            rect()
                .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL + 1))
                .position(Position::new_global().left(ox).top(oy))
                .child(
                    PopupPresence::inline(ctx_menu_open)
                        .open_seq(menu_seq)
                        .animate_on_mount(true)
                        .child(SiteMenuCard {
                            entries: ext_entries.clone(),
                            width: EXT_MENU_WIDTH,
                            cursor: (*vim_kbd_active.read()).then(|| *sub_cursor.read()),
                            on_activate: EventHandler::new(move |index: usize| {
                                ext_ctx_menu.set(None);
                                if let Some(SiteMenuEntry::Item { action, .. }) = entries.get(index) {
                                    run_site_menu_action(
                                        &run_core,
                                        &run_close,
                                        remove_dialog,
                                        remove_report,
                                        action.clone(),
                                    );
                                }
                            }),
                        }),
                )
        });

        // "Remove <name>?" (`BrowserAddonUI.removeAddon`), modal over the window.
        let remove_popup = remove_dialog.read().clone().map(|(ext_id, name)| {
            let confirm_core = core.clone();
            let confirm_close = self.on_close.clone();
            let report = *remove_report.read();
            RemoveExtensionDialog {
                name,
                report,
                on_toggle_report: EventHandler::new(move |_| {
                    let next = !*remove_report.peek();
                    remove_report.set(next);
                }),
                on_cancel: EventHandler::new(move |_| remove_dialog.set(None)),
                on_remove: EventHandler::new(move |_| {
                    remove_dialog.set(None);
                    confirm_core.invoke_or_log(Command::ExtensionUninstall {
                        extension_id: ext_id.clone(),
                        report: *remove_report.peek(),
                    });
                    if let Some(close) = &confirm_close {
                        close.call(());
                    }
                }),
            }
        });

        let core_vim = core.clone();
        let close_vim = self.on_close.clone();
        let vim_origin = self.site_info.origin.clone();
        let vim_perms: Vec<(zendia_browser_core::site_info::SitePermissionKind, PermissionState)> = self
            .site_info
            .visible_permissions()
            .into_iter()
            .map(|p| (p.kind, p.state))
            .collect();
        let vim_exts: Vec<SiteExtension> = self.extensions.clone();
        let vim_reader_avail = show_reader;

        let on_height = self.on_height.clone();
        surface_glass(16.0).pops_in(self.pops_in).child(
            rect()
                .on_sized(move |e: Event<SizedEventData>| {
                    if let Some(cb) = &on_height {
                        cb.call(e.area.height());
                    }
                })
                .a11y_role(AccessibilityRole::Dialog)
                .a11y_alt("Site Data Panel")
                .width(Size::px(SITE_PANEL_WIDTH))
                .corner_radius(CornerRadius::new_all(10.0))
                .on_mouse_down(move |e: Event<MouseEventData>| {
                    e.stop_propagation();
                    vim_kbd_active.set_if_modified(false);
                    if e.button != Some(MouseButton::Right) {
                        ext_ctx_menu.set_if_modified(None);
                        more_open.set_if_modified(false);
                    }
                })
                .on_global_key_down(move |e: Event<KeyboardEventData>| {
                    let vim_enabled = core_vim.model().peek().vim_mode_enabled;
                    if e.key == Key::Named(NamedKey::Escape) {
                        if ext_ctx_menu.peek().is_some() {
                            e.stop_propagation();
                            ext_ctx_menu.set(None);
                            return;
                        }
                        if *more_open.peek() {
                            e.stop_propagation();
                            more_open.set(false);
                            return;
                        }
                        if vim_enabled {
                            e.stop_propagation();
                            e.prevent_default();
                            if let Some(close) = &close_vim {
                                close.call(());
                            }
                            return;
                        }
                    }
                    if !vim_enabled {
                        return;
                    }

                    let nav = crate::ui::kit::list_nav::classify_list_key(
                        &e,
                        crate::ui::kit::list_nav::ListNavConfig::menu().with_vim_keys(true),
                    );
                    // Sub-popup navigation (`ext_ctx_menu` or `more_open`, `MN-01`): the cursor walks the rows that can
                    // be chosen, skipping separators, headers and disabled rows.
                    let open_menu: Option<(Vec<SiteMenuEntry>, bool)> = if ext_ctx_menu.peek().is_some() {
                        Some((ext_menu_entries.peek().clone(), true))
                    } else if *more_open.peek() {
                        Some((actions_menu_entries(&vim_origin), false))
                    } else {
                        None
                    };
                    if let Some((entries, is_ext)) = open_menu {
                        e.stop_propagation();
                        e.prevent_default();
                        vim_kbd_active.set_if_modified(true);
                        let actionable: Vec<usize> = entries
                            .iter()
                            .enumerate()
                            .filter(|(_, entry)| entry.is_actionable())
                            .map(|(index, _)| index)
                            .collect();
                        if actionable.is_empty() {
                            return;
                        }
                        let current = *sub_cursor.peek();
                        let at = actionable.iter().position(|&index| index == current);
                        let close_menu = |mut ext_ctx_menu: State<Option<(String, AnchorRect)>>,
                                          mut more_open: State<bool>| {
                            if is_ext {
                                ext_ctx_menu.set(None);
                            } else {
                                more_open.set(false);
                            }
                        };
                        match nav {
                            Some(crate::ui::kit::list_nav::ListNavAction::MoveNext) => {
                                let next = at.map(|i| (i + 1) % actionable.len()).unwrap_or(0);
                                sub_cursor.set(actionable[next]);
                            }
                            Some(crate::ui::kit::list_nav::ListNavAction::MovePrev) => {
                                let prev = at
                                    .map(|i| (i + actionable.len() - 1) % actionable.len())
                                    .unwrap_or(actionable.len() - 1);
                                sub_cursor.set(actionable[prev]);
                            }
                            Some(
                                crate::ui::kit::list_nav::ListNavAction::Dismiss
                                | crate::ui::kit::list_nav::ListNavAction::CloseSubmenu,
                            ) => close_menu(ext_ctx_menu, more_open),
                            Some(crate::ui::kit::list_nav::ListNavAction::Activate) => {
                                let index = at.map(|i| actionable[i]).unwrap_or(actionable[0]);
                                close_menu(ext_ctx_menu, more_open);
                                if let Some(SiteMenuEntry::Item { action, .. }) = entries.get(index) {
                                    run_site_menu_action(
                                        &core_vim,
                                        &close_vim,
                                        remove_dialog,
                                        remove_report,
                                        action.clone(),
                                    );
                                }
                            }
                            _ => {}
                        }
                        return;
                    }

                    // Main Site Data Panel items in reading order (`MN-01`).
                    #[derive(Clone)]
                    enum PanelSlot {
                        Share,
                        Screenshot,
                        Bookmark,
                        Extension(SiteExtension),
                        AddExtension,
                        TrackingProtection,
                        Permission(zendia_browser_core::site_info::SitePermissionKind, PermissionState),
                        Security,
                        ReaderMode,
                        MoreMenu,
                    }
                    let mut slots = Vec::new();
                    let mut hdr = Vec::new();
                    if can_share {
                        hdr.push(PanelSlot::Share);
                    }
                    hdr.push(PanelSlot::Screenshot);
                    hdr.push(PanelSlot::Bookmark);
                    if reverse_header {
                        hdr.reverse();
                    }
                    slots.extend(hdr);
                    for ext in &vim_exts {
                        if ext.enabled && !extensions_paused {
                            slots.push(PanelSlot::Extension(ext.clone()));
                        }
                    }
                    slots.push(PanelSlot::AddExtension);
                    for &(kind, st) in &vim_perms {
                        slots.push(PanelSlot::Permission(kind, st));
                    }
                    if is_web {
                        slots.push(PanelSlot::TrackingProtection);
                    }
                    if show_footer {
                        slots.push(PanelSlot::Security);
                        if vim_reader_avail {
                            slots.push(PanelSlot::ReaderMode);
                        }
                        slots.push(PanelSlot::MoreMenu);
                    }

                    let total = slots.len();
                    if total == 0 {
                        return;
                    }
                    e.stop_propagation();
                    e.prevent_default();
                    vim_kbd_active.set_if_modified(true);

                    match nav {
                        Some(
                            crate::ui::kit::list_nav::ListNavAction::MoveNext
                            | crate::ui::kit::list_nav::ListNavAction::OpenSubmenu,
                        ) => {
                            let c = *vim_cursor.peek();
                            vim_cursor.set((c + 1) % total);
                        }
                        Some(
                            crate::ui::kit::list_nav::ListNavAction::MovePrev
                            | crate::ui::kit::list_nav::ListNavAction::CloseSubmenu,
                        ) => {
                            let c = *vim_cursor.peek();
                            vim_cursor.set((c + total - 1) % total);
                        }
                        Some(crate::ui::kit::list_nav::ListNavAction::First) => {
                            vim_cursor.set(0);
                        }
                        Some(crate::ui::kit::list_nav::ListNavAction::Last) => {
                            vim_cursor.set(total - 1);
                        }
                        Some(crate::ui::kit::list_nav::ListNavAction::Dismiss) => {
                            if let Some(close) = &close_vim {
                                close.call(());
                            }
                        }
                        Some(crate::ui::kit::list_nav::ListNavAction::Activate) => {
                            let idx = (*vim_cursor.peek()).min(total - 1);
                            match &slots[idx] {
                                PanelSlot::Share => {
                                    core_vim.invoke_or_log(Command::AddressBarCopyCurrentUrl);
                                    if let Some(close) = &close_vim {
                                        close.call(());
                                    }
                                }
                                PanelSlot::Screenshot => {
                                    core_vim.invoke_or_log(Command::SiteScreenshot { tab_id: None });
                                    if let Some(close) = &close_vim {
                                        close.call(());
                                    }
                                }
                                PanelSlot::Bookmark => {
                                    core_vim.invoke_or_log(Command::SiteBookmarkEdit { tab_id: None });
                                }
                                PanelSlot::Extension(ext) => {
                                    if let Some(id) = ext.extension_id() {
                                        core_vim.invoke_or_log(Command::ExtensionInvokeActionFromKeyboard {
                                            extension_id: id,
                                        });
                                    } else if let Ok(parsed) = Command::from_name_and_args(&ext.command, &[]) {
                                        core_vim.invoke_or_log(parsed);
                                    }
                                    if let Some(close) = &close_vim {
                                        close.call(());
                                    }
                                }
                                PanelSlot::AddExtension => {
                                    ext_menu_entries.set(store_menu_entries());
                                    sub_cursor.set(0);
                                    ext_ctx_menu.set(Some((ADD_TILE_MENU_KEY.to_string(), *add_tile_anchor.peek())));
                                }
                                PanelSlot::TrackingProtection => {
                                    core_vim.invoke_or_log(Command::SiteTrackingProtectionToggle {
                                        origin: Some(vim_origin.clone()),
                                    });
                                }
                                PanelSlot::Permission(kind, state) => {
                                    let next_state = match state {
                                        PermissionState::Allow => PermissionState::Block,
                                        _ => PermissionState::Allow,
                                    };
                                    core_vim.invoke_or_log(Command::SitePermissionSet {
                                        origin: Some(vim_origin.clone()),
                                        permission: *kind,
                                        state: next_state,
                                    });
                                }
                                PanelSlot::Security => {
                                    core_vim.invoke_or_log(Command::SiteIdentityOpen);
                                }
                                PanelSlot::ReaderMode => {
                                    core_vim.invoke_or_log(Command::SiteReaderModeToggle { tab_id: None });
                                    if let Some(close) = &close_vim {
                                        close.call(());
                                    }
                                }
                                PanelSlot::MoreMenu => {
                                    sub_cursor.set(0);
                                    more_open.set(true);
                                }
                            }
                        }
                        _ => {}
                    }
                })
                .child(action_row)
                .child(extensions_section)
                .maybe_child(has_settings_rows.then_some(settings_section))
                .maybe_child(show_footer.then_some(footer))
                .maybe_child(more_popup)
                .maybe_child(ext_menu_popup)
                .maybe_child(remove_popup),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// A menu row's checkbox or radio mark, as Firefox draws them in the fork's menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuMark {
    None,
    Check(bool),
    Radio(bool),
}

/// What choosing a menu row does.
#[derive(Clone, Debug, PartialEq)]
enum SiteMenuAction {
    /// Runs the command; the site panel stays open.
    Invoke(Command),
    /// Runs the command and closes the site panel.
    InvokeAndClose(Command),
    /// Asks "Remove <name>?" first.
    ConfirmRemove { extension_id: ExtensionId, name: String },
}

#[derive(Clone, Debug, PartialEq)]
enum SiteMenuEntry {
    Item {
        label: String,
        /// Its icon, in the place of a mark. An extension's own rows have none.
        icon: Option<&'static str>,
        enabled: bool,
        mark: MenuMark,
        action: SiteMenuAction,
    },
    /// How something is and stays: a marked label with nothing to choose.
    State {
        label: String,
        mark: MenuMark,
    },
    /// A disabled label heading a group (origin controls).
    Header(String),
    Separator,
}

impl SiteMenuEntry {
    fn item(icon: &'static str, label: impl Into<String>, action: SiteMenuAction) -> Self {
        Self::Item {
            label: label.into(),
            icon: Some(icon),
            enabled: true,
            mark: MenuMark::None,
            action,
        }
    }

    fn is_actionable(&self) -> bool {
        matches!(self, Self::Item { enabled: true, .. })
    }
}

/// `#zenSiteDataActions` (`popups.inc:65-72`), in Firefox's wording.
fn actions_menu_entries(origin: &str) -> Vec<SiteMenuEntry> {
    vec![
        SiteMenuEntry::item(
            "cookies",
            "Clear cookies and site data\u{2026}",
            SiteMenuAction::Invoke(Command::SiteClearData {
                origin: Some(origin.to_string()),
            }),
        ),
        SiteMenuEntry::Separator,
        SiteMenuEntry::item(
            "extension",
            "Manage Extensions",
            SiteMenuAction::InvokeAndClose(Command::SettingsOpen {
                group: Some(SettingsGroupId::Extensions),
            }),
        ),
        SiteMenuEntry::item(
            "add",
            "Add Extensions",
            SiteMenuAction::InvokeAndClose(Command::SiteGetExtensions {
                store: ExtensionStore::Firefox,
            }),
        ),
        SiteMenuEntry::Separator,
        SiteMenuEntry::item(
            "settings",
            "All Site Settings",
            SiteMenuAction::Invoke(Command::PageInfoOpen {
                tab_id: None,
                section: zendia_browser_core::site_info::PageInfoSection::Permissions,
            }),
        ),
    ]
}

/// The `+` tile's menu key in `ext_ctx_menu`; extension menus use the extension's id.
const ADD_TILE_MENU_KEY: &str = "\u{0}add-extensions";

/// The `+` tile's menu: which store to get extensions from. The ExtensionServer installs from both.
fn store_menu_entries() -> Vec<SiteMenuEntry> {
    vec![
        SiteMenuEntry::item(
            "extension",
            "Firefox Add-ons",
            SiteMenuAction::InvokeAndClose(Command::SiteGetExtensions {
                store: ExtensionStore::Firefox,
            }),
        ),
        SiteMenuEntry::item(
            "globe",
            "Chrome Web Store",
            SiteMenuAction::InvokeAndClose(Command::SiteGetExtensions {
                store: ExtensionStore::Chrome,
            }),
        ),
    ]
}

/// `#unified-extensions-context-menu` as `gUnifiedExtensions.updateContextMenu` fills it for a tile in the panel:
/// the extension's own items, its site access, Pin to Toolbar, Move Up/Down, then Manage, Remove and Report.
/// `index` is the tile's place among `count` tiles. Every row but Move Up and Move Down closes the site panel.
fn extension_menu_entries(
    ext_id: &ExtensionId,
    name: &str,
    removable: bool,
    menu: &zendia_browser_core::modules::ExtensionActionMenu,
    index: usize,
    count: usize,
) -> Vec<SiteMenuEntry> {
    let mut entries = Vec::new();
    for item in &menu.items {
        if item.kind == "separator" {
            entries.push(SiteMenuEntry::Separator);
            continue;
        }
        entries.push(SiteMenuEntry::Item {
            label: item.title.clone(),
            icon: Some("extension"),
            enabled: item.enabled,
            mark: match item.kind.as_str() {
                "checkbox" => MenuMark::Check(item.checked),
                "radio" => MenuMark::Radio(item.checked),
                _ => MenuMark::None,
            },
            action: SiteMenuAction::InvokeAndClose(Command::ExtensionContextMenuClick {
                extension_id: ext_id.clone(),
                item_id: item.item_id.clone(),
                target_json: menu.target_json.clone(),
            }),
        });
    }
    if !menu.items.is_empty() {
        entries.push(SiteMenuEntry::Separator);
    }
    if let Some(controls) = &menu.origin_controls {
        entries.push(SiteMenuEntry::Header(if controls.no_access {
            "Extension Can\u{2019}t Read and Change Data".to_string()
        } else {
            "Extension Can Read and Change Data:".to_string()
        }));
        if !controls.no_access {
            if controls.all_domains {
                // Granted when it was installed, so there is nothing to choose here.
                entries.push(SiteMenuEntry::State {
                    label: "On All Sites".to_string(),
                    mark: MenuMark::Radio(controls.has_access),
                });
            }
            if controls.when_clicked {
                entries.push(SiteMenuEntry::Item {
                    label: "Only When Clicked".to_string(),
                    icon: Some("pointer"),
                    enabled: true,
                    mark: MenuMark::Radio(!controls.has_access),
                    action: SiteMenuAction::InvokeAndClose(Command::ExtensionSetSiteAccess {
                        extension_id: ext_id.clone(),
                        always: false,
                    }),
                });
            }
            if controls.always_on {
                entries.push(SiteMenuEntry::Item {
                    label: format!("Always Allow on {}", controls.host),
                    icon: Some("permissions"),
                    enabled: true,
                    mark: MenuMark::Radio(controls.has_access),
                    action: SiteMenuAction::InvokeAndClose(Command::ExtensionSetSiteAccess {
                        extension_id: ext_id.clone(),
                        always: true,
                    }),
                });
            }
        }
        entries.push(SiteMenuEntry::Separator);
    }
    // Only the extensions that are not pinned have a tile here.
    entries.push(SiteMenuEntry::item(
        "pin",
        "Pin to Toolbar",
        SiteMenuAction::InvokeAndClose(Command::ExtensionSetToolbarPinned {
            extension_id: ext_id.clone(),
            pinned: true,
        }),
    ));
    if index > 0 {
        entries.push(SiteMenuEntry::item(
            "arrow-up",
            "Move Up",
            SiteMenuAction::Invoke(Command::ExtensionMove {
                extension_id: ext_id.clone(),
                delta: -1,
            }),
        ));
    }
    if index + 1 < count {
        entries.push(SiteMenuEntry::item(
            "arrow-down",
            "Move Down",
            SiteMenuAction::Invoke(Command::ExtensionMove {
                extension_id: ext_id.clone(),
                delta: 1,
            }),
        ));
    }
    entries.push(SiteMenuEntry::Separator);
    entries.push(SiteMenuEntry::item(
        "sliders",
        "Manage Extension",
        SiteMenuAction::InvokeAndClose(Command::SettingsOpen {
            group: Some(SettingsGroupId::Extensions),
        }),
    ));
    entries.push(SiteMenuEntry::Item {
        label: "Remove Extension".to_string(),
        icon: Some("delete"),
        enabled: removable,
        mark: MenuMark::None,
        action: SiteMenuAction::ConfirmRemove {
            extension_id: ext_id.clone(),
            name: name.to_string(),
        },
    });
    entries.push(SiteMenuEntry::item(
        "report",
        "Report Extension",
        SiteMenuAction::InvokeAndClose(Command::ExtensionReport {
            extension_id: ext_id.clone(),
        }),
    ));
    entries
}

/// Runs a menu row's action for the panel.
fn run_site_menu_action(
    core: &crate::ui::core_view::CoreView,
    on_close: &Option<EventHandler<()>>,
    mut remove_dialog: State<Option<(ExtensionId, String)>>,
    mut remove_report: State<bool>,
    action: SiteMenuAction,
) {
    match action {
        SiteMenuAction::Invoke(command) => {
            core.invoke_or_log(command);
        }
        SiteMenuAction::InvokeAndClose(command) => {
            core.invoke_or_log(command);
            if let Some(close) = on_close {
                close.call(());
            }
        }
        SiteMenuAction::ConfirmRemove { extension_id, name } => {
            remove_report.set(false);
            remove_dialog.set(Some((extension_id, name)));
        }
    }
}

/// "Remove <name>?" with "Report this extension to Planckify Labs", Cancel and Remove, centred in the window as the
/// fork's prompt is (`25-ext-remove-prompt-dark.png`).
#[derive(Clone, PartialEq)]
struct RemoveExtensionDialog {
    name: String,
    report: bool,
    on_toggle_report: EventHandler<()>,
    on_cancel: EventHandler<()>,
    on_remove: EventHandler<()>,
}

impl Component for RemoveExtensionDialog {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let dark = theme.scheme.is_dark();
        let (_bg, border, text, button_bg, primary_bg, primary_text) = if dark {
            (
                Color::from_rgb(31, 31, 31),
                Rgba::from_rgb_alpha(255, 255, 255, 0.18).to_color(),
                Color::from_rgb(238, 238, 236),
                Color::from_rgb(59, 59, 59),
                Color::from_rgb(232, 232, 232),
                Color::from_rgb(21, 20, 26),
            )
        } else {
            (
                Color::from_rgb(249, 249, 251),
                Rgba::from_rgb_alpha(0, 0, 0, 0.18).to_color(),
                Color::from_rgb(21, 20, 26),
                Color::from_rgb(230, 230, 232),
                Color::from_rgb(21, 20, 26),
                Color::WHITE,
            )
        };
        let toggle = self.on_toggle_report.clone();
        let cancel = self.on_cancel.clone();
        let cancel_key = self.on_cancel.clone();
        let remove = self.on_remove.clone();
        let remove_key = self.on_remove.clone();
        let button = |text_label: &'static str, fill: Color, ink: Color, handler: EventHandler<()>| {
            rect()
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(text_label)
                .padding(Gaps::new(8.0, 14.0, 8.0, 14.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(fill)
                .cursor(CursorIcon::Pointer)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    handler.call(());
                })
                .child(
                    label()
                        .text(text_label)
                        .font_size(13.333)
                        .font_weight(FontWeight::MEDIUM)
                        .color(ink),
                )
        };
        rect()
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL + 2))
            .position(Position::new_global().left(0.0).top(0.0))
            .width(Size::window_percent(100.0))
            .height(Size::window_percent(100.0))
            .center()
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_global_key_down(move |e: Event<KeyboardEventData>| match e.key {
                Key::Named(NamedKey::Escape) => {
                    e.stop_propagation();
                    cancel_key.call(());
                }
                Key::Named(NamedKey::Enter) => {
                    e.stop_propagation();
                    remove_key.call(());
                }
                _ => {}
            })
            .child(
                surface_glass(16.0).child(
                    rect()
                        .a11y_role(AccessibilityRole::Dialog)
                        .a11y_alt(format!("Remove {}?", self.name))
                        .width(Size::px(425.0))
                        .padding(Gaps::new(28.0, 28.0, 24.0, 28.0))
                        .spacing(16.0)
                        .corner_radius(CornerRadius::new_all(12.0))
                        .child(
                            label()
                                .text(format!("Remove {}?", self.name))
                                .font_size(14.0)
                                .font_weight(FontWeight::BOLD)
                                .color(text),
                        )
                        .child(
                            rect()
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::center())
                                .spacing(9.0)
                                .cursor(CursorIcon::Pointer)
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    toggle.call(());
                                })
                                .child(
                                    rect()
                                        .width(Size::px(14.0))
                                        .height(Size::px(14.0))
                                        .corner_radius(CornerRadius::new_all(3.0))
                                        .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border))
                                        .background(if self.report {
                                            theme.color(ThemeRole::Accent)
                                        } else {
                                            button_bg
                                        })
                                        .center()
                                        .maybe_child(
                                            self.report
                                                .then(|| Icon::new("check").size(IconSize::Small).color(primary_text)),
                                        ),
                                )
                                .child(
                                    label()
                                        .text("Report this extension to Planckify Labs")
                                        .font_size(13.333)
                                        .color(text),
                                ),
                        )
                        .child(
                            rect()
                                .width(Size::fill())
                                .direction(Direction::Horizontal)
                                .main_align(Alignment::End)
                                .spacing(12.0)
                                .child(button("Cancel", button_bg, text, cancel))
                                .child(button("Remove", primary_bg, primary_text, remove)),
                        ),
                ),
            )
    }
}

const MENU_ROW_HEIGHT: f32 = 25.0;
const MENU_SEPARATOR_HEIGHT: f32 = 8.0;
const MENU_PADDING: f32 = 5.0;

/// The height `entries` take in a [`SiteMenuCard`], for placing the menu before it is drawn.
fn site_menu_height(entries: &[SiteMenuEntry]) -> f32 {
    entries
        .iter()
        .map(|entry| match entry {
            SiteMenuEntry::Separator => MENU_SEPARATOR_HEIGHT,
            _ => MENU_ROW_HEIGHT,
        })
        .sum::<f32>()
        + MENU_PADDING * 2.0
        + 2.0
}

/// A menu with the fork's Firefox entries and metrics (25 px rows of 13.3 px text, 8 px separators, a mark column when
/// any row has a checkbox or radio), on liquid glass as every menu.
#[derive(Clone, PartialEq)]
struct SiteMenuCard {
    entries: Vec<SiteMenuEntry>,
    width: f32,
    /// The row the keyboard cursor is on, if any.
    cursor: Option<usize>,
    on_activate: EventHandler<usize>,
}

impl Component for SiteMenuCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut hovered = use_state(|| None::<usize>);
        let (bg, border, separator, text, disabled_text, hover_bg) = match theme.scheme {
            ResolvedScheme::Dark => (
                Color::from_rgb(31, 31, 31),
                Color::from_rgb(81, 81, 80),
                Color::from_rgb(62, 62, 62),
                Color::from_rgb(238, 238, 236),
                Color::from_argb(110, 238, 238, 236),
                Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color(),
            ),
            ResolvedScheme::Light => (
                Color::from_rgb(249, 249, 251),
                Color::from_rgb(205, 205, 207),
                Color::from_rgb(224, 224, 226),
                Color::from_rgb(21, 20, 26),
                Color::from_argb(110, 21, 20, 26),
                Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color(),
            ),
        };
        let has_marks = self.entries.iter().any(|entry| match entry {
            SiteMenuEntry::Item { icon, mark, .. } => icon.is_some() || *mark != MenuMark::None,
            SiteMenuEntry::State { mark, .. } => *mark != MenuMark::None,
            SiteMenuEntry::Header(_) | SiteMenuEntry::Separator => false,
        });
        let text_left = if has_marks { 32.0 } else { 12.0 };
        // Absolute children are placed from the row's content box, which is inside its padding.
        let draw_icon = |icon: &'static str, enabled: bool| {
            rect()
                .position(Position::new_absolute().left(8.0 - text_left).top(4.5))
                .width(Size::px(16.0))
                .height(Size::px(16.0))
                .child(Icon::new(icon).size(IconSize::Regular).role(ThemeRole::TextMuted))
                .opacity(if enabled { 1.0 } else { 0.5 })
        };
        let hovered_row = *hovered.read();
        let cursor = self.cursor;
        let draw_mark = |mark: MenuMark| -> Option<Element> {
            match mark {
                MenuMark::None => None,
                MenuMark::Check(checked) => Some(
                    rect()
                        .position(Position::new_absolute().right(0.0).top(6.0))
                        .width(Size::px(13.0))
                        .height(Size::px(13.0))
                        .corner_radius(CornerRadius::new_all(2.0))
                        .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border))
                        .background(if checked {
                            theme.color(ThemeRole::Accent)
                        } else {
                            Color::TRANSPARENT
                        })
                        .into_element(),
                ),
                MenuMark::Radio(checked) => Some(
                    rect()
                        .position(Position::new_absolute().right(0.0).top(6.0))
                        .width(Size::px(13.0))
                        .height(Size::px(13.0))
                        .corner_radius(CornerRadius::new_all(999.0))
                        .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border))
                        .center()
                        .maybe_child(checked.then(|| {
                            rect()
                                .width(Size::px(7.0))
                                .height(Size::px(7.0))
                                .corner_radius(CornerRadius::new_all(999.0))
                                .background(text)
                        }))
                        .into_element(),
                ),
            }
        };
        let rows: Vec<Element> = self
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| match entry {
                SiteMenuEntry::State {
                    label: label_text,
                    mark,
                } => rect()
                    .key(index)
                    .width(Size::fill())
                    .height(Size::px(MENU_ROW_HEIGHT))
                    .padding(Gaps::new(0.0, 12.0, 0.0, text_left))
                    .main_align(Alignment::center())
                    .child(
                        label()
                            .text(label_text.clone())
                            .font_size(13.333)
                            .color(text)
                            .max_lines(1),
                    )
                    .child(draw_icon("globe", true))
                    .maybe_child(draw_mark(*mark))
                    .into_element(),
                SiteMenuEntry::Separator => rect()
                    .key(index)
                    .width(Size::fill())
                    .height(Size::px(MENU_SEPARATOR_HEIGHT))
                    .padding(Gaps::new(0.0, 0.0, 0.0, 8.0))
                    .main_align(Alignment::center())
                    .child(rect().width(Size::fill()).height(Size::px(1.0)).background(separator))
                    .into_element(),
                SiteMenuEntry::Header(label_text) => rect()
                    .key(index)
                    .width(Size::fill())
                    .height(Size::px(MENU_ROW_HEIGHT))
                    .padding(Gaps::new(0.0, 12.0, 0.0, text_left))
                    .main_align(Alignment::center())
                    .child(
                        label()
                            .text(label_text.clone())
                            .font_size(13.333)
                            .color(disabled_text)
                            .max_lines(1),
                    )
                    .into_element(),
                SiteMenuEntry::Item {
                    label: label_text,
                    icon,
                    enabled,
                    mark,
                    ..
                } => {
                    let enabled = *enabled;
                    let on_activate = self.on_activate.clone();
                    rect()
                        .key(index)
                        .a11y_role(AccessibilityRole::MenuItem)
                        .a11y_alt(label_text.clone())
                        .width(Size::fill())
                        .height(Size::px(MENU_ROW_HEIGHT))
                        .padding(Gaps::new(0.0, 12.0, 0.0, text_left))
                        .main_align(Alignment::center())
                        // The card's gliding plate draws the highlight.
                        .on_pointer_over(move |_| hovered.set_if_modified(Some(index)))
                        .on_pointer_out(move |_| {
                            if *hovered.peek() == Some(index) {
                                hovered.set(None);
                            }
                        })
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            if enabled {
                                on_activate.call(index);
                            }
                        })
                        .child(
                            label()
                                .text(label_text.clone())
                                .font_size(13.333)
                                .color(if enabled { text } else { disabled_text })
                                .max_lines(1),
                        )
                        .maybe_child(icon.map(|icon| draw_icon(icon, enabled)))
                        .maybe_child(draw_mark(*mark))
                        .into_element()
                }
            })
            .collect();
        // Liquid glass, as every menu (LiquidGlassEverywhere.md), with the highlight gliding between rows.
        let highlighted = hovered_row
            .or(cursor)
            .filter(|index| self.entries.get(*index).is_some_and(SiteMenuEntry::is_actionable));
        let plate = SelectionPlate::new(
            highlighted.map(|index| {
                // `site_menu_height` counts the card's padding and border too.
                (
                    site_menu_height(&self.entries[..index]) - MENU_PADDING * 2.0 - 2.0,
                    MENU_ROW_HEIGHT,
                )
            }),
            hover_bg,
        )
        .corner_radius(6.0)
        .key("site-menu-plate");
        let _ = (bg, border);
        rect()
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .child(
                surface_glass(12.0)
                    .width(Size::px(self.width))
                    .padding(Gaps::new_all(MENU_PADDING + 1.0))
                    .child(rect().width(Size::fill()).child(plate).children(rows)),
            )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TileMotion {
    Rest,
    Hover,
    Pressed,
}

#[derive(Clone, PartialEq)]
struct SiteActionTile {
    icon: &'static str,
    label: &'static str,
    active: bool,
    enabled: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for SiteActionTile {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SiteActionTile {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut hovered = use_state(|| false);
        let mut pressed = use_state(|| false);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let motion_state = if !self.enabled {
            TileMotion::Rest
        } else if *pressed.read() {
            TileMotion::Pressed
        } else if *hovered.read() {
            TileMotion::Hover
        } else {
            TileMotion::Rest
        };
        let target_scale = match motion_state {
            TileMotion::Rest => 1.0f32,
            TileMotion::Hover => 1.03,
            TileMotion::Pressed => 0.97,
        };
        let mut prev_scale = use_state(|| 1.0f32);
        let scale_anim = use_animation_with_dependencies(&motion_state, move |conf, state| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let to = match state {
                TileMotion::Rest => 1.0f32,
                TileMotion::Hover => 1.03,
                TileMotion::Pressed => 0.97,
            };
            let from = *prev_scale.peek();
            prev_scale.set(to);
            AnimNum::new(from, to)
                .duration(motion::SITE_TILE_SCALE)
                .ease(Ease::InOut)
                .function(motion::ease_out_fn())
        });
        let tile_scale = if self.enabled {
            scale_anim.get().value()
        } else {
            target_scale
        };

        let (themed_bg, themed_fg) = themed_icon_fill(&theme);
        let bg = if self.active {
            themed_bg
        } else if *pressed.read() && self.enabled {
            match theme.scheme {
                ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.11).to_color(),
                ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.10).to_color(),
            }
        } else if hovered() && self.enabled {
            match theme.scheme {
                ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.09).to_color(),
                ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color(),
            }
        } else {
            match theme.scheme {
                ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.06).to_color(),
                ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.06).to_color(),
            }
        };

        let icon_color = if self.active {
            themed_fg
        } else if theme.scheme.is_dark() {
            Color::from_argb(204, 255, 255, 255)
        } else {
            Color::from_argb(204, 0, 0, 0)
        };

        let glyph: Element = AnimatedIcon::new(self.icon)
            .size(IconSize::Large)
            .color(icon_color)
            .into_element();

        let border = focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new());
        let enabled = self.enabled;
        let on_press = self.on_press.clone();

        rect().width(Size::flex(1.0)).child(
            KitTooltip::new(self.label).fill_width(true).enabled(enabled).child(
                rect()
                    .a11y_id(a11y_id)
                    .a11y_focusable(enabled)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(self.label)
                    .width(Size::fill())
                    .height(Size::px(EXT_TILE_HEIGHT))
                    .corner_radius(CornerRadius::new_all(6.0))
                    .background(bg)
                    .border(border)
                    .scale(tile_scale)
                    .opacity(if enabled { 1.0 } else { 0.5 })
                    .center()
                    .cursor(if enabled {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    })
                    .on_pointer_over(move |_| hovered.set_if_modified(true))
                    .on_pointer_out(move |_| {
                        hovered.set_if_modified(false);
                        pressed.set_if_modified(false);
                    })
                    .on_pointer_down(move |_| {
                        if enabled {
                            pressed.set_if_modified(true);
                        }
                    })
                    .on_global_pointer_up(move |_| pressed.set_if_modified(false))
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        if enabled {
                            on_press.call(());
                        }
                    })
                    .child(glyph),
            ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct SiteExtensionTile {
    extension: SiteExtension,
    paused: bool,
    usable: bool,
    on_press: EventHandler<()>,
    on_context_menu: EventHandler<AnchorRect>,
    key: DiffKey,
}

impl KeyExt for SiteExtensionTile {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SiteExtensionTile {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut hovered = use_state(|| false);
        let mut pressed = use_state(|| false);
        let mut tile_area = use_state(AnchorRect::default);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let motion_state = if !self.usable {
            TileMotion::Rest
        } else if *pressed.read() {
            TileMotion::Pressed
        } else if *hovered.read() {
            TileMotion::Hover
        } else {
            TileMotion::Rest
        };
        let mut prev_scale = use_state(|| 1.0f32);
        let scale_anim = use_animation_with_dependencies(&motion_state, move |conf, state| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let to = match state {
                TileMotion::Rest => 1.0f32,
                TileMotion::Hover => 1.05,
                TileMotion::Pressed => 0.95,
            };
            let from = *prev_scale.peek();
            prev_scale.set(to);
            AnimNum::new(from, to)
                .duration(motion::SITE_TILE_SCALE)
                .ease(Ease::InOut)
                .function(motion::ease_out_fn())
        });
        let tile_scale = if self.usable { scale_anim.get().value() } else { 1.0 };

        // Exact `#zen-site-data-addons > *` fills: resting 6%, active/press 10%.
        let bg = if *pressed.read() && self.usable {
            match theme.scheme {
                ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color(),
                ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.10).to_color(),
            }
        } else if hovered() && self.usable {
            match theme.scheme {
                ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.085).to_color(),
                ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color(),
            }
        } else {
            match theme.scheme {
                ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.06).to_color(),
                ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.06).to_color(),
            }
        };

        let core = use_core();
        let ext_info = self
            .extension
            .extension_id()
            .and_then(|id| core.model().read().extension(&id).cloned());
        let icon_color = extension_icon_color(&self.extension, &theme);
        let glyph: Element = if let Some(ext) = &ext_info
            && ext.icon_data.is_some()
        {
            crate::ui::extensions::ExtensionIconView::new(
                format!("site-ext-{}", ext.id.as_str()),
                self.extension.icon.clone(),
                ext.icon_data.clone(),
                16.0,
                ThemeRole::Text,
            )
            .into_element()
        } else {
            Icon::new(&self.extension.icon)
                .size(IconSize::Regular)
                .color(icon_color)
                .into_element()
        };

        // Badge count rendered on the icon's top-right corner, matching Firefox/Zen's `.toolbarbutton-badge`.
        let badge: Option<Element> = if self.paused && self.extension.enabled {
            Some(
                rect()
                    .position(Position::new_absolute().top(2.0).right(4.0))
                    .min_width(Size::px(14.0))
                    .height(Size::px(13.0))
                    .padding(Gaps::new(0.0, 2.5, 0.0, 2.5))
                    .corner_radius(CornerRadius::new_all(3.0))
                    .background(theme.color(ThemeRole::Warning))
                    .center()
                    .child(
                        label()
                            .text("II")
                            .font_size(8.5)
                            .font_weight(FontWeight::BOLD)
                            .color(theme.color(ThemeRole::Ink)),
                    )
                    .into_element(),
            )
        } else if self.usable
            && let Some(text) = self.extension.badge_text.as_ref().filter(|t| !t.is_empty())
        {
            let badge_bg = ext_info
                .as_ref()
                .and_then(|e| e.badge_bg)
                .map(|[r, g, b, a]| Color::from_argb(a, r, g, b))
                .unwrap_or_else(|| Color::from_rgb(96, 96, 102));
            let badge_fg = ext_info
                .as_ref()
                .and_then(|e| e.badge_fg)
                .map(|[r, g, b, a]| Color::from_argb(a, r, g, b))
                .unwrap_or(Color::WHITE);
            Some(
                rect()
                    .position(Position::new_absolute().top(2.0).right(4.0))
                    .min_width(Size::px(14.0))
                    .height(Size::px(13.0))
                    .padding(Gaps::new(0.0, 3.0, 0.0, 3.0))
                    .corner_radius(CornerRadius::new_all(3.0))
                    .background(badge_bg)
                    .center()
                    .child(
                        label()
                            .text(text.clone())
                            .font_size(9.0)
                            .font_weight(FontWeight::BOLD)
                            .color(badge_fg),
                    )
                    .into_element(),
            )
        } else {
            None
        };

        let tooltip = if !self.extension.enabled {
            format!("{} (Disabled)", self.extension.name)
        } else if self.paused {
            format!("{} (Paused — ExtensionServer unavailable)", self.extension.name)
        } else {
            self.extension.name.clone()
        };

        let border = focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new());
        let usable = self.usable;
        let on_press = self.on_press.clone();
        let on_context_menu = self.on_context_menu.clone();

        KitTooltip::new(tooltip).child(
            rect()
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.extension.name.clone())
                .width(Size::px(EXT_TILE_WIDTH))
                .height(Size::px(EXT_TILE_HEIGHT))
                .corner_radius(CornerRadius::new_all(6.0))
                .background(bg)
                .border(border)
                .scale(tile_scale)
                .opacity(if usable { 1.0 } else { 0.48 })
                .center()
                .cursor(if usable {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_sized(move |e: Event<SizedEventData>| {
                    tile_area.set_if_modified(AnchorRect::from_area(e.area));
                })
                .on_pointer_over(move |_| hovered.set_if_modified(true))
                .on_pointer_out(move |_| {
                    hovered.set_if_modified(false);
                    pressed.set_if_modified(false);
                })
                .on_pointer_down(move |e: Event<PointerEventData>| {
                    if usable && e.button() == Some(MouseButton::Left) {
                        pressed.set_if_modified(true);
                    }
                })
                .on_global_pointer_up(move |_| pressed.set_if_modified(false))
                .on_mouse_down(move |e: Event<MouseEventData>| {
                    if e.button == Some(MouseButton::Right) {
                        e.stop_propagation();
                        // A context menu opens at the pointer, as the fork's does.
                        on_context_menu.call(AnchorRect {
                            x: e.global_location.x as f32,
                            y: e.global_location.y as f32,
                            width: 0.0,
                            height: 0.0,
                        });
                    }
                })
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if usable {
                        on_press.call(());
                    }
                })
                .child(glyph)
                .maybe_child(badge),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct SiteAddExtensionTile {
    /// Its store menu is open: the tile keeps its hover look.
    open: bool,
    /// The tile's area on screen, for the store menu's anchor.
    on_area: EventHandler<AnchorRect>,
    on_press: EventHandler<()>,
}

impl Component for SiteAddExtensionTile {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut hovered = use_state(|| false);
        let mut pressed = use_state(|| false);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let open = self.open;
        let motion_state = if *pressed.read() {
            TileMotion::Pressed
        } else if *hovered.read() || open {
            TileMotion::Hover
        } else {
            TileMotion::Rest
        };
        let mut prev_scale = use_state(|| 1.0f32);
        let scale_anim = use_animation_with_dependencies(&motion_state, move |conf, state| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let to = match state {
                TileMotion::Rest => 1.0f32,
                TileMotion::Hover => 1.05,
                TileMotion::Pressed => 0.95,
            };
            let from = *prev_scale.peek();
            prev_scale.set(to);
            AnimNum::new(from, to)
                .duration(motion::SITE_TILE_SCALE)
                .ease(Ease::InOut)
                .function(motion::ease_out_fn())
        });
        let tile_scale = scale_anim.get().value();

        let bg = if *pressed.read() {
            match theme.scheme {
                ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color(),
                ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.10).to_color(),
            }
        } else if hovered() || open {
            match theme.scheme {
                ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.085).to_color(),
                ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color(),
            }
        } else {
            match theme.scheme {
                ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.06).to_color(),
                ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.06).to_color(),
            }
        };

        let border = focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new());
        let on_press = self.on_press.clone();
        let on_area = self.on_area.clone();

        rect()
            .a11y_id(a11y_id)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("Add Extensions")
            .width(Size::px(EXT_TILE_WIDTH))
            .height(Size::px(EXT_TILE_HEIGHT))
            .corner_radius(CornerRadius::new_all(6.0))
            .background(bg)
            .border(border)
            .scale(tile_scale)
            .center()
            .cursor(CursorIcon::Pointer)
            .on_sized(move |e: Event<SizedEventData>| on_area.call(AnchorRect::from_area(e.area)))
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| {
                hovered.set_if_modified(false);
                pressed.set_if_modified(false);
            })
            .on_pointer_down(move |_| pressed.set_if_modified(true))
            .on_global_pointer_up(move |_| pressed.set_if_modified(false))
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
            .child(Icon::new("add").size(IconSize::Regular).role(ThemeRole::Text))
    }
}

#[derive(Clone, PartialEq)]
struct SiteSettingRow {
    icon: &'static str,
    title: String,
    subtitle: String,
    active: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for SiteSettingRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SiteSettingRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut hovered = use_state(|| false);
        let mut pressed = use_state(|| false);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let motion_state = if *pressed.read() {
            TileMotion::Pressed
        } else if *hovered.read() {
            TileMotion::Hover
        } else {
            TileMotion::Rest
        };
        let mut prev_scale = use_state(|| 1.0f32);
        let circle_scale_anim = use_animation_with_dependencies(&motion_state, move |conf, state| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let to = match state {
                TileMotion::Rest => 1.0f32,
                TileMotion::Hover => 1.05,
                TileMotion::Pressed => 0.95,
            };
            let from = *prev_scale.peek();
            prev_scale.set(to);
            AnimNum::new(from, to)
                .duration(motion::SITE_TILE_SCALE)
                .ease(Ease::InOut)
                .function(motion::ease_out_fn())
        });
        let circle_scale = circle_scale_anim.get().value();

        // `--zen-sidebar-themed-icon-fill` on the circle (`::before`), at full opacity when allowed or enabled and 60 %
        // otherwise. The glyph stays at full opacity and does not scale.
        let (circle_bg, glyph_color) = themed_icon_fill(&theme);
        let circle_opacity = if self.active { 1.0f32 } else { 0.6f32 };

        let title_color = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(235, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(228, 22, 24, 34),
        };
        let sub_color = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(153, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(153, 22, 24, 34),
        };

        // A permission changing to blocked draws its slash on (IconGuide.md, section 6).
        let glyph: Element = AnimatedIcon::new(self.icon)
            .size(IconSize::Regular)
            .color(glyph_color)
            .into_element();

        let border = focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new());
        let on_press = self.on_press.clone();

        rect()
            .a11y_id(a11y_id)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(format!("{}: {}", self.title, self.subtitle))
            .width(Size::fill())
            // 42 px rows: the 34 px icon box with 4 px above and below, as `18-permissions-dark.png` measures.
            .padding(Gaps::new(4.0, 0.0, 4.0, 0.0))
            .spacing(8.0)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .corner_radius(CornerRadius::new_all(8.0))
            .border(border)
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| {
                hovered.set_if_modified(false);
                pressed.set_if_modified(false);
            })
            .on_pointer_down(move |_| pressed.set_if_modified(true))
            .on_global_pointer_up(move |_| pressed.set_if_modified(false))
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
            .child(
                rect()
                    .width(Size::px(34.0))
                    .height(Size::px(34.0))
                    .center()
                    .child(
                        // `::before { inset: 1px; width/height: var(--size-item-large) }`: a 32 px circle.
                        rect()
                            .position(Position::new_absolute().top(1.0).left(1.0))
                            .width(Size::px(32.0))
                            .height(Size::px(32.0))
                            .corner_radius(CornerRadius::new_all(999.0))
                            .background(circle_bg)
                            .opacity(circle_opacity)
                            .scale(circle_scale)
                            .interactive(false),
                    )
                    .child(
                        // Absolute too, so it paints above the circle rather than under it.
                        rect()
                            .position(Position::new_absolute().top(0.0).left(0.0))
                            .width(Size::px(34.0))
                            .height(Size::px(34.0))
                            .center()
                            .interactive(false)
                            .child(glyph),
                    ),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(1.0)
                    .child(
                        label()
                            .text(self.title.clone())
                            .font_size(12.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(title_color)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(
                        label()
                            .text(self.subtitle.clone())
                            .font_size(10.0)
                            .color(sub_color)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    ),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_panel_origin_aligns_left_and_right_and_clamps_inside_window() {
        let left_anchor = AnchorRect {
            x: 152.0,
            y: 44.0,
            width: 24.0,
            height: 24.0,
        };
        let (x, y) = compute_site_panel_origin(left_anchor, (SITE_PANEL_WIDTH, 260.0), (1600.0, 1000.0));
        assert_eq!((x, y), (152.0, 74.0));

        // Right-side sidebar: right-aligns beneath the right URL bar and stays clamped inside window.
        let right_anchor = AnchorRect {
            x: 1550.0,
            y: 44.0,
            width: 24.0,
            height: 24.0,
        };
        let (rx, ry) = compute_site_panel_origin(right_anchor, (SITE_PANEL_WIDTH, 260.0), (1600.0, 1000.0));
        assert_eq!(ry, 74.0);
        assert!(rx + SITE_PANEL_WIDTH <= 1600.0 - 8.0);
    }
}
