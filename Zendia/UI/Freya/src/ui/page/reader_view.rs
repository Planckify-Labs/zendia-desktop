/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia's native Reader View page: Firefox 160 / old Zendia's typography, colour themes (Default presets + Custom),
//! Read Aloud (Narrate) playback with paragraph highlighting, RTL layout, images, and Print → "Simplify page",
//! styled as Zendia's own Liquid Glass surface.

use crate::ui::core_view::{CoreView, use_core};
use crate::ui::kit::Pressable;
use crate::ui::kit::{
    Icon, IconSize, KitSlider, KitTooltip, PopupPresence, PressLift, Spinner, TextField, focus_ring_border, mix_color,
    surface_glass, use_interactive_feedback, use_liquid_press,
};
use crate::ui::liquid_glass::Corners;
use crate::ui::panels::try_use_dock_state;
use crate::ui::theme::{ResolvedTheme, ThemeRole, use_theme};
use base64::Engine as _;
use freya::prelude::*;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::{Duration, Instant};
use zendia_automation::{ReaderExtractedBlock, ReaderExtractedRun};
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::TabId;
use zendia_browser_core::reader::{
    CustomColorSlot, FONT_SIZE_MAX, FONT_SIZE_MIN, NARRATE_RATE_MAX, NARRATE_RATE_MIN, NARRATE_RATE_STEP,
    NarratePlaybackState, ReaderAction, ReaderArticle, ReaderColorScheme, ReaderFontType, ReaderFontWeight,
    ReaderSessionStatus, ReaderSettings, ReaderTabSession, ReaderTextAlignment, ResolvedReaderPalette, SLIDER_MAX,
    SLIDER_MIN, ZOOM_WHEEL_THROTTLE_MS, normalize_hex_color, parse_hex_rgb, resolve_reader_palette,
};
use zendia_browser_core::tts::TtsVoice;

type BlockOffsetsMap = Rc<RefCell<HashMap<Option<(usize, usize)>, f32>>>;

/// Which floating toolbar popover is open inside [`ReaderView`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReaderPopover {
    Typography,
    Theme,
    Narrate,
}

/// Curated quick-pick colour swatches offered inside the Custom Theme editor alongside direct `#RRGGBB` entry.
const CUSTOM_SWATCHES: &[&str] = &[
    "#FFFFFF", "#F4ECD8", "#BAC2CA", "#1C1B22", "#000000", "#15141A", "#5B4636", "#0060DF", "#00DDFF", "#B5007F",
    "#E675FD", "#FFFFCC", "#FFEE32", "#1B5E20",
];

/// Converts `(r, g, b)` tuple into a Freya [`Color`].
fn rgb(c: (u8, u8, u8)) -> Color {
    Color::from_rgb(c.0, c.1, c.2)
}

/// Converts `(r, g, b, a)` tuple into a Freya [`Color`].
fn rgba(c: (u8, u8, u8, u8)) -> Color {
    Color::from_argb(c.3, c.0, c.1, c.2)
}

/// Maps [`ReaderFontWeight`] to Freya's [`FontWeight`].
fn map_font_weight(weight: ReaderFontWeight, bold_override: bool) -> FontWeight {
    if bold_override {
        return FontWeight::BOLD;
    }
    match weight {
        ReaderFontWeight::Light => FontWeight::LIGHT,
        ReaderFontWeight::Regular => FontWeight::NORMAL,
        ReaderFontWeight::Bold => FontWeight::BOLD,
    }
}

/// Maps [`ReaderTextAlignment`] + article direction to Freya's [`TextAlign`].
fn map_text_align(align: ReaderTextAlignment, is_rtl: bool) -> TextAlign {
    match align {
        ReaderTextAlignment::Start => {
            if is_rtl {
                TextAlign::Right
            } else {
                TextAlign::Left
            }
        }
        ReaderTextAlignment::Left => TextAlign::Left,
        ReaderTextAlignment::Center => TextAlign::Center,
        ReaderTextAlignment::Right => TextAlign::Right,
        ReaderTextAlignment::Justify => TextAlign::Justify,
    }
}

/// Applies word spacing step (`1..=9`) by expanding spaces with proportional Unicode space characters so Skia renders
/// Firefox's `word-spacing` steps visibly without modifying the underlying Narrate plain text.
fn apply_word_spacing(text: &str, step: u8) -> String {
    let clamped = step.clamp(SLIDER_MIN, SLIDER_MAX);
    if clamped <= 1 || !text.contains(' ') {
        return text.to_string();
    }
    let spacer = match clamped {
        2 => " \u{200A}",
        3 => " \u{2009}",
        4 => " \u{2006}",
        5 => " \u{2005}",
        6 => " \u{2004}",
        7 => " \u{2002}",
        8 => " \u{2002}\u{2009}",
        _ => " \u{2003}",
    };
    text.replace(' ', spacer)
}

/// Decodes a `data:` URI (base64 or percent-encoded SVG) into `(mime, bytes)` for [`ImageViewer`]/[`SvgViewer`].
fn decode_data_uri(uri: &str) -> Option<(String, Vec<u8>)> {
    let rest = uri.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    let is_base64 = meta.ends_with(";base64");
    let mime_raw = meta.split(';').next().unwrap_or("application/octet-stream").trim();
    let mime = if mime_raw.is_empty() {
        "application/octet-stream".to_string()
    } else {
        mime_raw.to_ascii_lowercase()
    };
    let bytes = if is_base64 {
        let cleaned: String = payload.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        base64::engine::general_purpose::STANDARD.decode(cleaned).ok()?
    } else {
        percent_decode(payload)
    };
    if bytes.is_empty() { None } else { Some((mime, bytes)) }
}

fn percent_decode(input: &str) -> Vec<u8> {
    let raw = input.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%'
            && i + 2 < raw.len()
            && let Ok(hex) = std::str::from_utf8(&raw[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(raw[i]);
        i += 1;
    }
    out
}

/// Applies the selected [`ReaderFontType`] (plus monospace override for inline code) onto a [`Span`].
fn apply_font_family_span(sp: Span<'static>, font_type: ReaderFontType, force_mono: bool) -> Span<'static> {
    if force_mono || font_type == ReaderFontType::Monospace {
        sp.font_family("Noto Sans Mono").font_family("monospace")
    } else if font_type == ReaderFontType::Serif {
        sp.font_family("Noto Serif").font_family("serif")
    } else {
        sp.font_family("Noto Sans").font_family("sans-serif")
    }
}

/// Applies the selected [`ReaderFontType`] onto a [`Paragraph`].
fn apply_font_family_para(p: Paragraph, font_type: ReaderFontType) -> Paragraph {
    match font_type {
        ReaderFontType::Monospace => p.font_family("Noto Sans Mono").font_family("monospace"),
        ReaderFontType::Serif => p.font_family("Noto Serif").font_family("serif"),
        ReaderFontType::SansSerif => p.font_family("Noto Sans").font_family("sans-serif"),
    }
}

/// Zendia's native Reader View page for `tab_id`.
#[derive(Clone, PartialEq)]
pub struct ReaderView {
    tab_id: TabId,
    initial_popover: Option<ReaderPopover>,
    initial_advanced_open: bool,
    initial_color_tab_custom: Option<bool>,
    width: Size,
    height: Size,
    key: DiffKey,
}

impl KeyExt for ReaderView {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl ReaderView {
    pub fn for_tab(tab_id: TabId) -> Self {
        Self {
            tab_id,
            initial_popover: None,
            initial_advanced_open: false,
            initial_color_tab_custom: None,
            width: Size::fill(),
            height: Size::fill(),
            key: DiffKey::None,
        }
    }

    /// Pre-opens a toolbar popover on creation (used by `zendia-gallery`).
    pub fn initial_popover(mut self, popover: Option<ReaderPopover>) -> Self {
        self.initial_popover = popover;
        self
    }

    /// Pre-expands the "Advanced" text layout accordion on creation (used by `zendia-gallery`).
    pub fn initial_advanced_open(mut self, open: bool) -> Self {
        self.initial_advanced_open = open;
        self
    }

    /// Pre-selects the Theme popover's Default (`false`) or Custom (`true`) tab (used by `zendia-gallery`).
    pub fn initial_color_tab_custom(mut self, custom: bool) -> Self {
        self.initial_color_tab_custom = Some(custom);
        self
    }

    pub fn width(mut self, width: Size) -> Self {
        self.width = width;
        self
    }

    pub fn height(mut self, height: Size) -> Self {
        self.height = height;
        self
    }
}

impl Component for ReaderView {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let tab_id = self.tab_id;
        let root_a11y = use_a11y();

        let mut open_popover = use_state(|| self.initial_popover);
        let mut advanced_open = use_state(|| self.initial_advanced_open);
        let mut editing_custom_slot = use_state(|| None::<CustomColorSlot>);
        let custom_hex_draft = use_state(String::new);
        let mut voice_list_open = use_state(|| false);
        let mut ctrl_held = use_state(|| false);
        let last_wheel_zoom = use_hook(|| Rc::new(RefCell::new(None::<Instant>)));
        let mut scroll_controller = use_scroll_controller(ScrollConfig::default);
        let mut restored_scroll_for = use_state(|| None::<String>);
        let mut last_narrate_seg = use_state(|| None::<usize>);
        let scroll_viewport_top = use_hook(|| Rc::new(RefCell::new(0.0f32)));
        let scroll_viewport_height = use_hook(|| Rc::new(RefCell::new(600.0f32)));
        let block_offsets: BlockOffsetsMap = use_hook(|| Rc::new(RefCell::new(HashMap::new())));

        let (session, settings, voices) = {
            let model =
                core.read_slices(crate::ui::core_view::SliceMask::PAGE | crate::ui::core_view::SliceMask::SETTINGS);
            (
                model.reader_sessions.get(&tab_id).cloned(),
                model.settings.reader.clone(),
                model.reader_voices.clone(),
            )
        };

        let app_is_dark = theme.scheme.is_dark();
        let palette = resolve_reader_palette(settings.color_scheme, app_is_dark, &settings.custom_colors);
        let is_rtl = session
            .as_ref()
            .and_then(|s| s.article.as_ref())
            .is_some_and(ReaderArticle::is_rtl);

        // Restore saved reader scroll position once per article URL.
        if let Some(ref sess) = session
            && let Some(ref article) = sess.article
            && restored_scroll_for.peek().as_deref() != Some(article.url.as_str())
        {
            restored_scroll_for.set(Some(article.url.clone()));
            if sess.reader_scroll_y > 1.0 {
                scroll_controller.scroll_to_y(-(sess.reader_scroll_y.round() as i32));
            }
        }

        // Auto-scroll the highlighted spoken paragraph into the upper third of the viewport when Read Aloud advances.
        let current_seg = session
            .as_ref()
            .filter(|s| s.narrate.state != NarratePlaybackState::Stopped)
            .and_then(|s| s.narrate.current_segment);
        if *last_narrate_seg.peek() != current_seg {
            last_narrate_seg.set(current_seg);
            if let Some(target_block) = session.as_ref().and_then(ReaderTabSession::highlighted_target)
                && let Some(&content_y) = block_offsets.borrow().get(&target_block)
            {
                let vh = *scroll_viewport_height.borrow();
                let desired = (content_y - vh * 0.28).max(0.0).round() as i32;
                scroll_controller.scroll_to_y(-desired);
            }
        }

        // Record latest reader scroll position in core whenever scrolled.
        let scroll_y_now = (-scroll_controller.position().y).max(0.0);
        let scroll_core_for_wheel = core.clone();
        let last_wheel_for_cb = Rc::clone(&last_wheel_zoom);

        let popover_open = *open_popover.read();
        let custom_tab_active = self
            .initial_color_tab_custom
            .filter(|_| popover_open == Some(ReaderPopover::Theme))
            .unwrap_or(settings.color_scheme == ReaderColorScheme::Custom);

        let page_bg = rgb(palette.background);
        let fg_col = rgb(palette.foreground);
        let muted_col = rgb(palette.muted);
        let link_col = rgb(palette.link);
        let border_col = rgb(palette.border);

        // Build main scrollable article / loading / error content.
        let body_element: Element = match session.as_ref().map(|s| &s.status) {
            None | Some(ReaderSessionStatus::Loading) => rect()
                .width(Size::fill())
                .height(Size::fill())
                .center()
                .spacing(12.0)
                .child(Spinner::new(24.0, muted_col))
                .child(label().text("Loading…").font_size(theme.font_sizes.md).color(muted_col))
                .into_element(),
            Some(ReaderSessionStatus::Error(err_msg)) => {
                let close_core = core.clone();
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .center()
                    .padding(Gaps::new_all(32.0))
                    .spacing(16.0)
                    .child(Icon::new("reader-mode").size(IconSize::Display(36)).color(muted_col))
                    .child(
                        label()
                            .width(Size::fill())
                            .text(err_msg.clone())
                            .font_size(20.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(fg_col)
                            .text_align(TextAlign::Center),
                    )
                    .child(ReaderActionButton {
                        label: "Close Reader View".to_string(),
                        icon: Some("close".to_string()),
                        primary: true,
                        on_press: EventHandler::new(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            close_core.invoke_or_log(Command::Reader(ReaderAction::Close { tab_id: Some(tab_id) }));
                        }),
                        key: DiffKey::from(&"reader-error-close"),
                    })
                    .into_element()
            }
            Some(ReaderSessionStatus::Ready) => {
                let sess = session.as_ref().expect("checked Ready");
                let article = sess.article.as_ref().expect("Ready session has article");
                let highlighted = sess.highlighted_target();
                let column_w = settings.content_width_px();
                let pad_left = if is_rtl { 48.0 } else { 88.0 };
                let pad_right = if is_rtl { 88.0 } else { 48.0 };

                let article_col = render_article_column(
                    tab_id,
                    article,
                    &sess.visited_links,
                    highlighted,
                    &settings,
                    &palette,
                    &core,
                    column_w,
                    Rc::clone(&scroll_viewport_top),
                    scroll_y_now,
                    Rc::clone(&block_offsets),
                );

                let sv_top = Rc::clone(&scroll_viewport_top);
                let sv_h = Rc::clone(&scroll_viewport_height);
                ScrollView::new_controlled(scroll_controller)
                    .width(Size::fill())
                    .height(Size::fill())
                    .show_scrollbar(true)
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(44.0, pad_right, 96.0, pad_left))
                            .cross_align(Alignment::center())
                            .on_sized(move |e: Event<SizedEventData>| {
                                *sv_top.borrow_mut() = e.area.min_y();
                                if e.area.height() > 100.0 {
                                    *sv_h.borrow_mut() = e.area.height().min(900.0);
                                }
                            })
                            .child(article_col),
                    )
                    .into_element()
            }
        };

        // Floating vertical Liquid Glass toolbar (left edge in LTR, right edge in RTL).
        let narrate_active = session
            .as_ref()
            .is_some_and(|s| s.narrate.state != NarratePlaybackState::Stopped);
        let can_simplify = session
            .as_ref()
            .is_some_and(|s| matches!(s.status, ReaderSessionStatus::Ready));

        let toolbar_pos = if is_rtl {
            Position::new_absolute().right(16.0).top(20.0)
        } else {
            Position::new_absolute().left(16.0).top(20.0)
        };
        let popover_pos = if is_rtl {
            Position::new_absolute().right(72.0).top(20.0)
        } else {
            Position::new_absolute().left(72.0).top(20.0)
        };

        let close_core = core.clone();
        let simplify_core = core.clone();
        let toolbar = rect().position(toolbar_pos).layer(Layer::Relative(12)).child(
            surface_glass(14.0).pops_in(false).child(
                rect()
                    .a11y_role(AccessibilityRole::Toolbar)
                    .a11y_alt("Reader View toolbar")
                    .width(Size::px(44.0))
                    .padding(Gaps::new(6.0, 5.0, 6.0, 5.0))
                    .spacing(4.0)
                    .cross_align(Alignment::center())
                    .corner_radius(CornerRadius::new_all(14.0))
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(theme.color(ThemeRole::BorderSubtle)),
                    )
                    .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                    .child(ReaderToolButton {
                        icon: "close",
                        tooltip: "Close Reader View",
                        active: false,
                        accent: false,
                        disabled: false,
                        on_press: EventHandler::new(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            open_popover.set(None);
                            close_core.invoke_or_log(Command::Reader(ReaderAction::Close { tab_id: Some(tab_id) }));
                        }),
                        key: DiffKey::from(&"reader-tool-close"),
                    })
                    .child(
                        rect()
                            .width(Size::px(24.0))
                            .height(Size::px(1.0))
                            .margin(Gaps::new(2.0, 0.0, 2.0, 0.0))
                            .background(theme.color(ThemeRole::BorderSubtle)),
                    )
                    .child(ReaderToolButton {
                        icon: "text-layout",
                        tooltip: "Text and layout",
                        active: popover_open == Some(ReaderPopover::Typography),
                        accent: popover_open == Some(ReaderPopover::Typography),
                        disabled: false,
                        on_press: EventHandler::new(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            let next = if *open_popover.peek() == Some(ReaderPopover::Typography) {
                                None
                            } else {
                                Some(ReaderPopover::Typography)
                            };
                            open_popover.set(next);
                        }),
                        key: DiffKey::from(&"reader-tool-typography"),
                    })
                    .child(ReaderToolButton {
                        icon: "palette",
                        tooltip: "Theme",
                        active: popover_open == Some(ReaderPopover::Theme),
                        accent: popover_open == Some(ReaderPopover::Theme),
                        disabled: false,
                        on_press: EventHandler::new(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            let next = if *open_popover.peek() == Some(ReaderPopover::Theme) {
                                None
                            } else {
                                Some(ReaderPopover::Theme)
                            };
                            open_popover.set(next);
                        }),
                        key: DiffKey::from(&"reader-tool-theme"),
                    })
                    .child(ReaderToolButton {
                        icon: "read-aloud",
                        tooltip: "Listen (N)",
                        active: popover_open == Some(ReaderPopover::Narrate) || narrate_active,
                        accent: narrate_active || popover_open == Some(ReaderPopover::Narrate),
                        disabled: !can_simplify,
                        on_press: EventHandler::new(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            let next = if *open_popover.peek() == Some(ReaderPopover::Narrate) {
                                None
                            } else {
                                Some(ReaderPopover::Narrate)
                            };
                            open_popover.set(next);
                        }),
                        key: DiffKey::from(&"reader-tool-narrate"),
                    })
                    .child(ReaderToolButton {
                        icon: "save",
                        tooltip: "Save Simplified Page…",
                        active: false,
                        accent: false,
                        disabled: !can_simplify,
                        on_press: EventHandler::new(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            open_popover.set(None);
                            simplify_core
                                .invoke_or_log(Command::Reader(ReaderAction::SimplifyPage { tab_id: Some(tab_id) }));
                        }),
                        key: DiffKey::from(&"reader-tool-simplify"),
                    }),
            ),
        );

        // Popover content (kept alive via PopupPresence during exit animation).
        let last_popover = crate::ui::kit::use_last_some(&popover_open);
        let popover_body: Option<Element> = last_popover.map(|kind| match kind {
            ReaderPopover::Typography => build_typography_popover(
                &settings,
                *advanced_open.read(),
                EventHandler::new(move |_: Event<PressEventData>| {
                    let cur = *advanced_open.peek();
                    advanced_open.set(!cur);
                }),
                &core,
                &theme,
            ),
            ReaderPopover::Theme => build_theme_popover(
                &settings,
                custom_tab_active,
                app_is_dark,
                editing_custom_slot,
                custom_hex_draft,
                &core,
                &theme,
            ),
            ReaderPopover::Narrate => build_narrate_popover(
                tab_id,
                session.as_ref(),
                &settings,
                &voices,
                voice_list_open,
                &core,
                &theme,
            ),
        });

        let popover_overlay = rect().position(popover_pos).layer(Layer::Relative(14)).child(
            PopupPresence::inline(popover_open.is_some()).child(
                surface_glass(16.0).child(
                    rect()
                        .a11y_role(AccessibilityRole::Dialog)
                        .a11y_alt("Reader View controls")
                        .corner_radius(CornerRadius::new_all(16.0))
                        .border(
                            Border::new()
                                .width(1.0)
                                .alignment(BorderAlignment::Inner)
                                .fill(theme.color(ThemeRole::BorderSubtle)),
                        )
                        .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                        .maybe_child(popover_body),
                ),
            ),
        );

        // Click-away backdrop covering the article pane while any toolbar popover is open.
        let click_away = popover_open.is_some().then(|| {
            rect()
                .position(Position::new_absolute().left(0.0).top(0.0))
                .width(Size::percent(100.0))
                .height(Size::percent(100.0))
                .layer(Layer::Relative(11))
                .on_mouse_down(move |e: Event<MouseEventData>| {
                    e.stop_propagation();
                    open_popover.set(None);
                    editing_custom_slot.set(None);
                    voice_list_open.set(false);
                })
        });

        let key_core = core.clone();
        let scroll_core_record = core.clone();
        let alt_wheel_core = core.clone();
        let sidebar_state = crate::ui::chrome::sidebar::try_use_sidebar_state();
        let on_wheel = move |e: Event<WheelEventData>| {
            if sidebar_state.is_some_and(|s| s.handle_alt_space_scroll(&e, &alt_wheel_core)) {
                e.stop_propagation();
                e.prevent_default();
                return;
            }
            let ctrl_or_meta = crate::ui::page::surface_store::current_os_window_modifiers(Platform::window_id())
                .map_or_else(
                    || *ctrl_held.peek(),
                    |mods| mods.intersects(Modifiers::CONTROL | Modifiers::META),
                );
            if ctrl_or_meta {
                e.stop_propagation();
                let mut guard = last_wheel_for_cb.borrow_mut();
                let now = Instant::now();
                let throttled = guard
                    .as_ref()
                    .is_some_and(|prev| now.duration_since(*prev) < Duration::from_millis(ZOOM_WHEEL_THROTTLE_MS));
                if !throttled && e.delta_y.abs() > 0.01 {
                    *guard = Some(now);
                    let delta = if e.delta_y > 0.0 { 1 } else { -1 };
                    scroll_core_for_wheel.invoke_or_log(Command::Reader(ReaderAction::ChangeFontSize { delta }));
                }
            } else {
                // Persist reader scroll position in core memory (for re-entering the same article).
                let current_y = f64::from((-scroll_controller.position().y).max(0.0));
                scroll_core_record.invoke_or_log(Command::Reader(ReaderAction::SetScroll {
                    tab_id: Some(tab_id),
                    scroll_y: current_y,
                }));
            }
        };

        let on_key_down = move |e: Event<KeyboardEventData>| {
            if e.modifiers.intersects(Modifiers::CONTROL | Modifiers::META) {
                ctrl_held.set_if_modified(true);
            }
            if matches!(e.key, Key::Named(NamedKey::Escape)) && e.modifiers.is_empty() {
                if open_popover.peek().is_some() {
                    e.stop_propagation();
                    e.prevent_default();
                    open_popover.set(None);
                    editing_custom_slot.set(None);
                    voice_list_open.set(false);
                }
                return;
            }
            // Do not hijack keys while editing a custom hex TextField.
            if crate::ui::kit::try_use_text_focus().is_some_and(|tf| tf.is_any_focused()) {
                return;
            }
            if e.modifiers.is_empty() {
                match &e.key {
                    Key::Character(ch) if ch.eq_ignore_ascii_case("n") => {
                        e.stop_propagation();
                        e.prevent_default();
                        key_core.invoke_or_log(Command::Reader(ReaderAction::NarrateToggle { tab_id: Some(tab_id) }));
                    }
                    Key::Named(NamedKey::ArrowLeft) if narrate_active => {
                        e.stop_propagation();
                        e.prevent_default();
                        key_core.invoke_or_log(Command::Reader(ReaderAction::NarratePrev { tab_id: Some(tab_id) }));
                    }
                    Key::Named(NamedKey::ArrowRight) if narrate_active => {
                        e.stop_propagation();
                        e.prevent_default();
                        key_core.invoke_or_log(Command::Reader(ReaderAction::NarrateNext { tab_id: Some(tab_id) }));
                    }
                    _ => {}
                }
            }
        };

        let _ = (link_col, border_col);

        rect()
            .a11y_id(root_a11y)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Document)
            .a11y_alt("Reader View")
            .width(self.width.clone())
            .height(self.height.clone())
            .background(page_bg)
            .overflow(Overflow::Clip)
            .on_wheel(on_wheel)
            .on_key_down(on_key_down)
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if e.modifiers.intersects(Modifiers::CONTROL | Modifiers::META)
                    || matches!(e.key, Key::Named(NamedKey::Control | NamedKey::Meta))
                {
                    ctrl_held.set_if_modified(true);
                }
                if matches!(e.key, Key::Named(NamedKey::Escape))
                    && e.modifiers.is_empty()
                    && open_popover.peek().is_some()
                {
                    e.stop_propagation();
                    e.prevent_default();
                    open_popover.set(None);
                    editing_custom_slot.set(None);
                    voice_list_open.set(false);
                }
            })
            .on_global_key_up(move |e: Event<KeyboardEventData>| {
                let mods = crate::input::modifiers_after_key(false, &e.key, e.modifiers);
                if !mods.intersects(Modifiers::CONTROL | Modifiers::META) {
                    ctrl_held.set_if_modified(false);
                }
            })
            .child(body_element)
            .maybe_child(click_away)
            .child(toolbar)
            .child(popover_overlay)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Renders the centered article header + structured Readability blocks.
#[allow(clippy::too_many_arguments)]
fn render_article_column(
    tab_id: TabId,
    article: &ReaderArticle,
    visited_links: &BTreeSet<String>,
    highlighted: Option<Option<(usize, usize)>>,
    settings: &ReaderSettings,
    palette: &ResolvedReaderPalette,
    core: &CoreView,
    column_w: f32,
    scroll_top: Rc<RefCell<f32>>,
    scroll_y_now: f32,
    block_offsets: BlockOffsetsMap,
) -> Element {
    let is_rtl = article.is_rtl();
    let base_size = settings.font_size_px();
    let letter_sp = settings.letter_spacing_em() * base_size;
    let align = map_text_align(settings.text_alignment, is_rtl);
    let cross_align = if is_rtl { Alignment::end() } else { Alignment::start() };

    let fg = rgb(palette.foreground);
    let muted = rgb(palette.muted);
    let link_col = rgb(palette.link);
    let visited_col = rgb(palette.visited_link);
    let border = rgb(palette.border);
    let code_bg = rgb(palette.code_bg);
    let hl_bg = rgba(palette.highlight_bg);
    let hl_accent = rgb(palette.highlight_accent);

    let title_highlighted = highlighted == Some(None);
    let dock_state = try_use_dock_state();
    let domain_core = core.clone();
    let domain_url = article.url.clone();
    let domain_link = Pressable::new(6.0).child(
        rect()
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Link)
            .a11y_alt(article.display_domain.clone())
            .cursor(CursorIcon::Pointer)
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                if dock_state.is_some_and(|ds| ds.is_page_press_held()) {
                    return;
                }
                domain_core.invoke_or_log(Command::Reader(ReaderAction::OpenLink {
                    tab_id: Some(tab_id),
                    url: domain_url.clone(),
                    new_tab: false,
                }));
            })
            .child(
                apply_font_family_para(
                    paragraph()
                        .width(Size::fill())
                        .text_align(if is_rtl { TextAlign::Right } else { TextAlign::Left })
                        .span(
                            Span::new(article.display_domain.clone())
                                .font_size((base_size * 0.78).clamp(12.0, 22.0))
                                .font_weight(FontWeight::MEDIUM)
                                .color(link_col)
                                .text_decoration(TextDecoration::Underline),
                        ),
                    settings.font_type,
                )
                .letter_spacing(letter_sp),
            ),
    );

    let title_text = apply_word_spacing(&article.title, settings.word_spacing);
    let title_para = apply_font_family_para(
        paragraph()
            .width(Size::fill())
            .line_height(1.22)
            .text_align(align)
            .letter_spacing(letter_sp)
            .span(
                Span::new(title_text)
                    .font_size((base_size * 1.65).clamp(22.0, 96.0))
                    .font_weight(FontWeight::BOLD)
                    .color(fg),
            ),
        settings.font_type,
    );
    let title_el = wrap_speakable(
        title_para.into_element(),
        None,
        title_highlighted,
        is_rtl,
        hl_bg,
        hl_accent,
        Rc::clone(&scroll_top),
        scroll_y_now,
        Rc::clone(&block_offsets),
    );

    let meta_size = (base_size * 0.80).clamp(12.0, 22.0);
    let byline_el = article.byline.as_deref().filter(|b| !b.trim().is_empty()).map(|b| {
        apply_font_family_para(
            paragraph()
                .width(Size::fill())
                .text_align(if is_rtl { TextAlign::Right } else { TextAlign::Left })
                .span(
                    Span::new(b.trim().to_string())
                        .font_size(meta_size)
                        .font_weight(FontWeight::MEDIUM)
                        .color(muted),
                ),
            settings.font_type,
        )
    });
    let read_time_el = apply_font_family_para(
        paragraph()
            .width(Size::fill())
            .text_align(if is_rtl { TextAlign::Right } else { TextAlign::Left })
            .span(
                Span::new(article.reading_time_label.clone())
                    .font_size(meta_size)
                    .color(muted),
            ),
        settings.font_type,
    );

    let header = rect()
        .width(Size::fill())
        .cross_align(cross_align.clone())
        .spacing(8.0)
        .padding(Gaps::new(0.0, 0.0, 20.0, 0.0))
        .child(domain_link)
        .child(title_el)
        .maybe_child(byline_el)
        .child(read_time_el)
        .child(
            rect()
                .width(Size::fill())
                .height(Size::px(1.0))
                .margin(Gaps::new(12.0, 0.0, 0.0, 0.0))
                .background(border),
        );

    let mut col = rect()
        .width(Size::fill())
        .max_width(Size::px(column_w))
        .cross_align(cross_align)
        .spacing((base_size * 0.85).clamp(12.0, 32.0))
        .child(header);

    for (block_idx, block) in article.blocks.iter().enumerate() {
        let block_el = render_block(
            tab_id,
            block_idx,
            block,
            visited_links,
            highlighted,
            settings,
            palette,
            is_rtl,
            column_w,
            core,
            Rc::clone(&scroll_top),
            scroll_y_now,
            Rc::clone(&block_offsets),
            (fg, muted, link_col, visited_col, border, code_bg, hl_bg, hl_accent),
        );
        col = col.child(block_el);
    }

    col.into_element()
}

#[allow(clippy::too_many_arguments)]
fn wrap_speakable(
    child: Element,
    block_ref: Option<(usize, usize)>,
    highlighted: bool,
    is_rtl: bool,
    hl_bg: Color,
    hl_accent: Color,
    scroll_top: Rc<RefCell<f32>>,
    scroll_y_now: f32,
    block_offsets: BlockOffsetsMap,
) -> Element {
    let mut box_el = rect().width(Size::fill()).on_sized(move |e: Event<SizedEventData>| {
        let content_y = (e.area.min_y() - *scroll_top.borrow() + scroll_y_now).max(0.0);
        block_offsets.borrow_mut().insert(block_ref, content_y);
    });

    if highlighted {
        let bar_pos = if is_rtl {
            Position::new_absolute().right(0.0).top(0.0)
        } else {
            Position::new_absolute().left(0.0).top(0.0)
        };
        let accent_bar = rect()
            .position(bar_pos)
            .width(Size::px(4.0))
            .height(Size::px(2000.0))
            .background(hl_accent);
        let pad = if is_rtl {
            Gaps::new(8.0, 16.0, 8.0, 12.0)
        } else {
            Gaps::new(8.0, 12.0, 8.0, 16.0)
        };
        box_el = box_el
            .corner_radius(CornerRadius::new_all(8.0))
            .overflow(Overflow::Clip)
            .background(hl_bg)
            .child(accent_bar)
            .child(rect().width(Size::fill()).padding(pad).child(child));
    } else {
        box_el = box_el.child(child);
    }
    box_el.into_element()
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn render_runs_element(
    tab_id: TabId,
    runs: &[ReaderExtractedRun],
    font_size: f32,
    line_height: f32,
    force_bold: bool,
    base_color: Color,
    link_col: Color,
    visited_col: Color,
    code_bg: Color,
    visited_links: &BTreeSet<String>,
    settings: &ReaderSettings,
    is_rtl: bool,
    core: &CoreView,
) -> Element {
    let letter_sp = settings.letter_spacing_em() * font_size;
    let align = map_text_align(settings.text_alignment, is_rtl);
    let mut p = apply_font_family_para(
        paragraph()
            .width(Size::fill())
            .line_height(line_height)
            .text_align(align)
            .letter_spacing(letter_sp),
        settings.font_type,
    );

    let mut code_highlights: Vec<(usize, usize)> = Vec::new();
    let mut utf16_offset = 0usize;
    let mut links: Vec<(String, String, bool)> = Vec::new();
    let mut single_link_only = !runs.is_empty();

    for run in runs {
        let display_text = apply_word_spacing(&run.text, settings.word_spacing);
        let start = utf16_offset;
        utf16_offset += display_text.encode_utf16().count();
        if run.code {
            code_highlights.push((start, utf16_offset));
        }

        let is_link = run.link.as_deref().is_some_and(|u| !u.trim().is_empty());
        if !is_link && !run.text.trim().is_empty() {
            single_link_only = false;
        }
        let is_visited = run.link.as_deref().is_some_and(|u| visited_links.contains(u.trim()));
        if let Some(href) = run.link.as_deref().filter(|u| !u.trim().is_empty()) {
            let label_clean = run.text.trim();
            if !label_clean.is_empty() && !links.iter().any(|(_, u, _)| u == href.trim()) {
                links.push((label_clean.to_string(), href.trim().to_string(), is_visited));
            }
        }

        let color = if is_link {
            if is_visited { visited_col } else { link_col }
        } else {
            base_color
        };
        let weight = map_font_weight(settings.font_weight, force_bold || run.bold);
        let slant = if run.italic {
            FontSlant::Italic
        } else {
            FontSlant::Upright
        };
        let run_size = if run.code { font_size * 0.90 } else { font_size };

        let mut sp = Span::new(display_text)
            .font_size(run_size)
            .font_weight(weight)
            .font_slant(slant)
            .color(color);
        sp = apply_font_family_span(sp, settings.font_type, run.code);
        if run.strike {
            sp = sp.text_decoration(TextDecoration::LineThrough);
        } else if is_link {
            sp = sp.text_decoration(TextDecoration::Underline);
        }
        p = p.span(sp);
    }

    if !code_highlights.is_empty() {
        p = p.highlight_color(code_bg).highlights(Some(code_highlights));
    }

    let dock_state = try_use_dock_state();
    if single_link_only && links.len() == 1 {
        let (_, href, _) = links.remove(0);
        let open_core = core.clone();
        return Pressable::new(6.0)
            .width(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        if dock_state.is_some_and(|ds| ds.is_page_press_held()) {
                            return;
                        }
                        open_core.invoke_or_log(Command::Reader(ReaderAction::OpenLink {
                            tab_id: Some(tab_id),
                            url: href.clone(),
                            new_tab: false,
                        }));
                    })
                    .child(p),
            )
            .into_element();
    }

    if links.is_empty() {
        return p.into_element();
    }

    // Offer clickable link chips below prose paragraphs that contain inline links so every hyperlink can be opened
    // and marked visited cleanly in Freya.
    let mut chips = rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .main_align(if is_rtl { Alignment::end() } else { Alignment::start() })
        .spacing(8.0)
        .padding(Gaps::new(4.0, 0.0, 0.0, 0.0));
    for (idx, (text, href, is_visited)) in links.into_iter().take(6).enumerate() {
        let chip_col = if is_visited { visited_col } else { link_col };
        let open_core = core.clone();
        let short: String = if text.chars().count() > 36 {
            format!("{}…", text.chars().take(35).collect::<String>())
        } else {
            text
        };
        chips = chips.child(
            Pressable::new(6.0).key(format!("reader-link-{idx}-{href}")).child(
                rect()
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Link)
                    .a11y_alt(href.clone())
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(4.0)
                    .padding(Gaps::new(2.0, 7.0, 2.0, 7.0))
                    .corner_radius(CornerRadius::new_all(6.0))
                    .background(code_bg)
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        if dock_state.is_some_and(|ds| ds.is_page_press_held()) {
                            return;
                        }
                        open_core.invoke_or_log(Command::Reader(ReaderAction::OpenLink {
                            tab_id: Some(tab_id),
                            url: href.clone(),
                            new_tab: true,
                        }));
                    })
                    .child(Icon::new("link").size(IconSize::Small).color(chip_col))
                    .child(
                        label()
                            .text(short)
                            .font_size(12.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(chip_col),
                    ),
            ),
        );
    }

    rect().width(Size::fill()).child(p).child(chips).into_element()
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn render_block(
    tab_id: TabId,
    block_idx: usize,
    block: &ReaderExtractedBlock,
    visited_links: &BTreeSet<String>,
    highlighted: Option<Option<(usize, usize)>>,
    settings: &ReaderSettings,
    palette: &ResolvedReaderPalette,
    is_rtl: bool,
    column_w: f32,
    core: &CoreView,
    scroll_top: Rc<RefCell<f32>>,
    scroll_y_now: f32,
    block_offsets: BlockOffsetsMap,
    colors: (Color, Color, Color, Color, Color, Color, Color, Color),
) -> Element {
    let (fg, muted, link_col, visited_col, border, code_bg, hl_bg, hl_accent) = colors;
    let base_size = settings.font_size_px();
    let line_height = settings.line_height_ratio();

    match block {
        ReaderExtractedBlock::Heading { level, runs } => {
            let scale = match level {
                1 => 1.50,
                2 => 1.32,
                3 => 1.18,
                _ => 1.06,
            };
            let content = render_runs_element(
                tab_id,
                runs,
                (base_size * scale).clamp(16.0, 96.0),
                1.28,
                true,
                fg,
                link_col,
                visited_col,
                code_bg,
                visited_links,
                settings,
                is_rtl,
                core,
            );
            let wrapped = wrap_speakable(
                content,
                Some((block_idx, 0)),
                highlighted == Some(Some((block_idx, 0))),
                is_rtl,
                hl_bg,
                hl_accent,
                scroll_top,
                scroll_y_now,
                block_offsets,
            );
            rect()
                .width(Size::fill())
                .padding(Gaps::new(10.0, 0.0, 0.0, 0.0))
                .child(wrapped)
                .into_element()
        }
        ReaderExtractedBlock::Paragraph { runs } => {
            let content = render_runs_element(
                tab_id,
                runs,
                base_size,
                line_height,
                false,
                fg,
                link_col,
                visited_col,
                code_bg,
                visited_links,
                settings,
                is_rtl,
                core,
            );
            wrap_speakable(
                content,
                Some((block_idx, 0)),
                highlighted == Some(Some((block_idx, 0))),
                is_rtl,
                hl_bg,
                hl_accent,
                scroll_top,
                scroll_y_now,
                block_offsets,
            )
        }
        ReaderExtractedBlock::Blockquote { paragraphs } => {
            let mut inner = rect().width(Size::fill()).spacing(8.0);
            for (sub_idx, runs) in paragraphs.iter().enumerate() {
                let p_el = render_runs_element(
                    tab_id,
                    runs,
                    base_size,
                    line_height,
                    false,
                    muted,
                    link_col,
                    visited_col,
                    code_bg,
                    visited_links,
                    settings,
                    is_rtl,
                    core,
                );
                inner = inner.child(wrap_speakable(
                    p_el,
                    Some((block_idx, sub_idx)),
                    highlighted == Some(Some((block_idx, sub_idx))),
                    is_rtl,
                    hl_bg,
                    hl_accent,
                    Rc::clone(&scroll_top),
                    scroll_y_now,
                    Rc::clone(&block_offsets),
                ));
            }
            let bar_pos = if is_rtl {
                Position::new_absolute().right(0.0).top(0.0)
            } else {
                Position::new_absolute().left(0.0).top(0.0)
            };
            let quote_bar = rect()
                .position(bar_pos)
                .width(Size::px(3.0))
                .height(Size::px(2000.0))
                .corner_radius(CornerRadius::new_all(2.0))
                .background(border);
            let pad = if is_rtl {
                Gaps::new(4.0, 16.0, 4.0, 0.0)
            } else {
                Gaps::new(4.0, 0.0, 4.0, 16.0)
            };
            rect()
                .width(Size::fill())
                .overflow(Overflow::Clip)
                .child(quote_bar)
                .child(rect().width(Size::fill()).padding(pad).child(inner))
                .into_element()
        }
        ReaderExtractedBlock::List { ordered, start, items } => {
            let mut list = rect().width(Size::fill()).spacing(8.0);
            for (sub_idx, runs) in items.iter().enumerate() {
                let marker = if *ordered {
                    format!("{}.", start + sub_idx as u32)
                } else {
                    "•".to_string()
                };
                let item_p = render_runs_element(
                    tab_id,
                    runs,
                    base_size,
                    line_height,
                    false,
                    fg,
                    link_col,
                    visited_col,
                    code_bg,
                    visited_links,
                    settings,
                    is_rtl,
                    core,
                );
                let marker_el = label()
                    .text(marker)
                    .font_size(base_size)
                    .font_weight(FontWeight::MEDIUM)
                    .color(muted);
                let row = if is_rtl {
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .spacing(10.0)
                        .child(rect().width(Size::flex(1.0)).child(item_p))
                        .child(marker_el)
                } else {
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .spacing(10.0)
                        .child(marker_el)
                        .child(rect().width(Size::flex(1.0)).child(item_p))
                };
                list = list.child(wrap_speakable(
                    row.into_element(),
                    Some((block_idx, sub_idx)),
                    highlighted == Some(Some((block_idx, sub_idx))),
                    is_rtl,
                    hl_bg,
                    hl_accent,
                    Rc::clone(&scroll_top),
                    scroll_y_now,
                    Rc::clone(&block_offsets),
                ));
            }
            list.into_element()
        }
        ReaderExtractedBlock::CodeBlock { code, .. } => rect()
            .width(Size::fill())
            .padding(Gaps::new(14.0, 16.0, 14.0, 16.0))
            .corner_radius(CornerRadius::new_all(10.0))
            .background(code_bg)
            .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border))
            .child(
                paragraph().width(Size::fill()).line_height(1.45).span(
                    Span::new(code.clone())
                        .font_size((base_size * 0.85).clamp(12.0, 28.0))
                        .font_family("Noto Sans Mono")
                        .font_family("monospace")
                        .color(fg),
                ),
            )
            .into_element(),
        ReaderExtractedBlock::Image {
            src,
            alt,
            caption,
            data_base64,
            mime,
            width,
            height,
        } => {
            let max_w = column_w.clamp(240.0, 960.0);
            let max_h = 440.0f32;
            let (disp_w, disp_h) = if *width > 0 && *height > 0 {
                let wf = *width as f32;
                let hf = *height as f32;
                let scale = (max_w / wf).min(max_h / hf).min(1.0);
                ((wf * scale).max(64.0), (hf * scale).max(48.0))
            } else {
                (max_w.min(540.0), 260.0)
            };

            let decoded = data_base64
                .as_deref()
                .and_then(|b64| {
                    let cleaned: String = b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
                    let bytes = base64::engine::general_purpose::STANDARD.decode(cleaned).ok()?;
                    if bytes.is_empty() {
                        return None;
                    }
                    let m = mime
                        .clone()
                        .unwrap_or_else(|| "image/png".to_string())
                        .to_ascii_lowercase();
                    Some((m, bytes))
                })
                .or_else(|| src.starts_with("data:").then(|| decode_data_uri(src)).flatten());

            let media_el: Element = match decoded {
                Some((mime, bytes)) if mime.contains("svg") => rect()
                    .width(Size::px(disp_w))
                    .height(Size::px(disp_h))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .overflow(Overflow::Clip)
                    .opacity(if palette.dim_images { 0.88 } else { 1.0 })
                    .child(
                        SvgViewer::new((format!("reader-svg-{block_idx}-{src}"), Bytes::from(bytes)))
                            .width(Size::fill())
                            .height(Size::fill()),
                    )
                    .into_element(),
                Some((_, bytes)) => rect()
                    .width(Size::px(disp_w))
                    .height(Size::px(disp_h))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .overflow(Overflow::Clip)
                    .opacity(if palette.dim_images { 0.88 } else { 1.0 })
                    .child(
                        ImageViewer::new((format!("reader-img-{block_idx}-{src}"), Bytes::from(bytes)))
                            .width(Size::px(disp_w))
                            .height(Size::px(disp_h))
                            .aspect_ratio(AspectRatio::Min)
                            .image_cover(ImageCover::Center),
                    )
                    .into_element(),
                None => {
                    let fallback = if !alt.trim().is_empty() {
                        alt.trim().to_string()
                    } else {
                        "Image".to_string()
                    };
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(14.0, 16.0, 14.0, 16.0))
                        .corner_radius(CornerRadius::new_all(8.0))
                        .background(code_bg)
                        .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border))
                        .child(
                            label()
                                .text(fallback)
                                .font_size((base_size * 0.82).clamp(12.0, 20.0))
                                .color(muted),
                        )
                        .into_element()
                }
            };

            let cap_el = caption.as_deref().filter(|c| !c.trim().is_empty()).map(|cap| {
                let p = apply_font_family_para(
                    paragraph()
                        .width(Size::fill())
                        .text_align(TextAlign::Center)
                        .line_height(1.4)
                        .span(
                            Span::new(cap.trim().to_string())
                                .font_size((base_size * 0.80).clamp(12.0, 20.0))
                                .font_slant(FontSlant::Italic)
                                .color(muted),
                        ),
                    settings.font_type,
                );
                wrap_speakable(
                    p.into_element(),
                    Some((block_idx, 0)),
                    highlighted == Some(Some((block_idx, 0))),
                    is_rtl,
                    hl_bg,
                    hl_accent,
                    scroll_top,
                    scroll_y_now,
                    block_offsets,
                )
            });

            rect()
                .width(Size::fill())
                .cross_align(Alignment::center())
                .spacing(8.0)
                .padding(Gaps::new(4.0, 0.0, 4.0, 0.0))
                .child(media_el)
                .maybe_child(cap_el)
                .into_element()
        }
        ReaderExtractedBlock::Table { headers, rows } => {
            let cell_size = (base_size * 0.85).clamp(12.0, 22.0);
            let mut tbl = rect()
                .width(Size::fill())
                .corner_radius(CornerRadius::new_all(8.0))
                .overflow(Overflow::Clip)
                .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border));
            if !headers.is_empty() {
                let mut hrow = rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .background(code_bg);
                for h in headers {
                    hrow = hrow.child(
                        rect()
                            .width(Size::flex(1.0))
                            .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                            .child(
                                label()
                                    .text(h.clone())
                                    .font_size(cell_size)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(fg),
                            ),
                    );
                }
                tbl = tbl.child(hrow);
            }
            for r in rows {
                let mut row_el = rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .border(Border::new().width(0.5).alignment(BorderAlignment::Inner).fill(border));
                for cell in r {
                    row_el = row_el.child(
                        rect()
                            .width(Size::flex(1.0))
                            .padding(Gaps::new(7.0, 10.0, 7.0, 10.0))
                            .child(label().text(cell.clone()).font_size(cell_size).color(fg)),
                    );
                }
                tbl = tbl.child(row_el);
            }
            tbl.into_element()
        }
        ReaderExtractedBlock::HorizontalRule => rect()
            .width(Size::fill())
            .height(Size::px(1.0))
            .margin(Gaps::new(8.0, 0.0, 8.0, 0.0))
            .background(border)
            .into_element(),
    }
}

/// Builds the "Text and layout" Liquid Glass popover matching Firefox 160 (`aboutReader.ftl`).
fn build_typography_popover(
    settings: &ReaderSettings,
    advanced_open: bool,
    on_toggle_advanced: EventHandler<Event<PressEventData>>,
    core: &CoreView,
    theme: &ResolvedTheme,
) -> Element {
    let text_col = theme.color(ThemeRole::Text);
    let muted_col = theme.color(ThemeRole::TextMuted);
    let border_col = theme.color(ThemeRole::BorderSubtle);

    let dec_core = core.clone();
    let inc_core = core.clone();
    let can_dec = settings.font_size > FONT_SIZE_MIN;
    let can_inc = settings.font_size < FONT_SIZE_MAX;

    let size_row = rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(8.0)
        .child(
            label()
                .text("Text size")
                .font_size(theme.font_sizes.sm)
                .font_weight(FontWeight::MEDIUM)
                .color(text_col),
        )
        .child(rect().width(Size::flex(1.0)))
        .child(ReaderCompactIconBtn {
            icon: "zoom-out",
            tooltip: "Decrease text size",
            active: false,
            disabled: !can_dec,
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                dec_core.invoke_or_log(Command::Reader(ReaderAction::ChangeFontSize { delta: -1 }));
            }),
            key: DiffKey::from(&"reader-font-dec"),
        })
        .child(
            rect().width(Size::px(48.0)).center().child(
                label()
                    .text(format!("{:.0}px", settings.font_size_px()))
                    .font_size(theme.font_sizes.sm)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(text_col),
            ),
        )
        .child(ReaderCompactIconBtn {
            icon: "zoom-in",
            tooltip: "Increase text size",
            active: false,
            disabled: !can_inc,
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                inc_core.invoke_or_log(Command::Reader(ReaderAction::ChangeFontSize { delta: 1 }));
            }),
            key: DiffKey::from(&"reader-font-inc"),
        });

    let mut font_row = rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .spacing(6.0);
    for &ft in ReaderFontType::ALL {
        let c = core.clone();
        let preview_family = match ft {
            ReaderFontType::SansSerif => "Noto Sans",
            ReaderFontType::Serif => "Noto Serif",
            ReaderFontType::Monospace => "Noto Sans Mono",
        };
        font_row = font_row.child(ReaderSegmentChip {
            label: ft.label().to_string(),
            selected: settings.font_type == ft,
            font_family: Some(preview_family),
            font_weight: FontWeight::MEDIUM,
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                c.invoke_or_log(Command::Reader(ReaderAction::SetFontType { font_type: ft }));
            }),
            key: DiffKey::from(&format!("reader-ft-{}", ft.as_str())),
        });
    }

    let mut weight_row = rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .spacing(6.0);
    for &fw in ReaderFontWeight::ALL {
        let c = core.clone();
        let preview_weight = map_font_weight(fw, false);
        weight_row = weight_row.child(ReaderSegmentChip {
            label: fw.label().to_string(),
            selected: settings.font_weight == fw,
            font_family: None,
            font_weight: preview_weight,
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                c.invoke_or_log(Command::Reader(ReaderAction::SetFontWeight { font_weight: fw }));
            }),
            key: DiffKey::from(&format!("reader-fw-{}", fw.as_str())),
        });
    }

    let width_core = core.clone();
    let width_slider = labeled_slider(
        "Content width",
        "Narrow",
        "Wide",
        f32::from(settings.content_width),
        f32::from(SLIDER_MIN),
        f32::from(SLIDER_MAX),
        1.0,
        None,
        EventHandler::new(move |v: f32| {
            width_core.invoke_or_log(Command::Reader(ReaderAction::SetContentWidth {
                width: v.round().clamp(1.0, 9.0) as u8,
            }));
        }),
        theme,
        "reader-slider-width",
    );

    let lh_core = core.clone();
    let line_slider = labeled_slider(
        "Line spacing",
        "Narrow",
        "Wide",
        f32::from(settings.line_height),
        f32::from(SLIDER_MIN),
        f32::from(SLIDER_MAX),
        1.0,
        None,
        EventHandler::new(move |v: f32| {
            lh_core.invoke_or_log(Command::Reader(ReaderAction::SetLineHeight {
                line_height: v.round().clamp(1.0, 9.0) as u8,
            }));
        }),
        theme,
        "reader-slider-lh",
    );

    let adv_header = Pressable::new(8.0).width(Size::fill()).child(
        rect()
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("Advanced")
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .padding(Gaps::new(4.0, 4.0, 4.0, 4.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .cursor(CursorIcon::Pointer)
            .on_press(on_toggle_advanced)
            .child(
                label()
                    .text("Advanced")
                    .font_size(theme.font_sizes.sm)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(text_col),
            )
            .child(rect().width(Size::flex(1.0)))
            .child(
                Icon::new(if advanced_open { "chevron-down" } else { "chevron-right" })
                    .size(IconSize::Regular)
                    .role(ThemeRole::TextMuted),
            ),
    );

    let advanced_section = advanced_open.then(|| {
        let cs_core = core.clone();
        let ws_core = core.clone();
        let cs_slider = labeled_slider(
            "Character spacing",
            "Standard",
            "Wide",
            f32::from(settings.character_spacing),
            f32::from(SLIDER_MIN),
            f32::from(SLIDER_MAX),
            1.0,
            None,
            EventHandler::new(move |v: f32| {
                cs_core.invoke_or_log(Command::Reader(ReaderAction::SetCharacterSpacing {
                    spacing: v.round().clamp(1.0, 9.0) as u8,
                }));
            }),
            theme,
            "reader-slider-cs",
        );
        let ws_slider = labeled_slider(
            "Word spacing",
            "Standard",
            "Wide",
            f32::from(settings.word_spacing),
            f32::from(SLIDER_MIN),
            f32::from(SLIDER_MAX),
            1.0,
            None,
            EventHandler::new(move |v: f32| {
                ws_core.invoke_or_log(Command::Reader(ReaderAction::SetWordSpacing {
                    spacing: v.round().clamp(1.0, 9.0) as u8,
                }));
            }),
            theme,
            "reader-slider-ws",
        );

        let align_choices = [
            (ReaderTextAlignment::Left, "align-left", "Align left"),
            (ReaderTextAlignment::Center, "align-center", "Align center"),
            (ReaderTextAlignment::Right, "align-right", "Align right"),
            (ReaderTextAlignment::Justify, "align-justify", "Justify"),
        ];
        let mut align_row = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .spacing(6.0);
        for (choice, icon_name, tip) in align_choices {
            let c = core.clone();
            let active = settings.text_alignment == choice;
            align_row = align_row.child(rect().width(Size::flex(1.0)).center().child(ReaderCompactIconBtn {
                icon: icon_name,
                tooltip: tip,
                active,
                disabled: false,
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    c.invoke_or_log(Command::Reader(ReaderAction::SetTextAlignment { alignment: choice }));
                }),
                key: DiffKey::from(&format!("reader-align-{icon_name}")),
            }));
        }

        rect()
            .width(Size::fill())
            .spacing(8.0)
            .padding(Gaps::new(2.0, 0.0, 2.0, 0.0))
            .child(cs_slider)
            .child(ws_slider)
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(4.0)
                    .child(
                        label()
                            .text("Text alignment")
                            .font_size(theme.font_sizes.sm)
                            .font_weight(FontWeight::MEDIUM)
                            .color(text_col),
                    )
                    .child(align_row),
            )
    });

    let reset_core = core.clone();
    rect()
        .width(Size::px(312.0))
        .padding(Gaps::new(14.0, 14.0, 12.0, 14.0))
        .spacing(9.0)
        .child(
            label()
                .text("Text and layout")
                .font_size(theme.font_sizes.md)
                .font_weight(FontWeight::SEMI_BOLD)
                .color(text_col),
        )
        .child(size_row)
        .child(
            rect()
                .width(Size::fill())
                .spacing(6.0)
                .child(label().text("Font").font_size(theme.font_sizes.xs).color(muted_col))
                .child(font_row),
        )
        .child(
            rect()
                .width(Size::fill())
                .spacing(6.0)
                .child(
                    label()
                        .text("Font weight")
                        .font_size(theme.font_sizes.xs)
                        .color(muted_col),
                )
                .child(weight_row),
        )
        .child(width_slider)
        .child(line_slider)
        .child(rect().width(Size::fill()).height(Size::px(1.0)).background(border_col))
        .child(adv_header)
        .maybe_child(advanced_section)
        .child(rect().width(Size::fill()).height(Size::px(1.0)).background(border_col))
        .child(ReaderActionButton {
            label: "Reset defaults".to_string(),
            icon: Some("reset".to_string()),
            primary: false,
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                reset_core.invoke_or_log(Command::Reader(ReaderAction::ResetTextLayout));
            }),
            key: DiffKey::from(&"reader-reset-layout"),
        })
        .into_element()
}

/// Builds the "Theme" Liquid Glass popover with Default (Auto/Light/Dark/Sepia/Contrast/Gray) and Custom tabs.
fn build_theme_popover(
    settings: &ReaderSettings,
    custom_tab: bool,
    app_is_dark: bool,
    mut editing_slot: State<Option<CustomColorSlot>>,
    mut hex_draft: State<String>,
    core: &CoreView,
    theme: &ResolvedTheme,
) -> Element {
    let text_col = theme.color(ThemeRole::Text);
    let muted_col = theme.color(ThemeRole::TextMuted);
    let border_col = theme.color(ThemeRole::BorderSubtle);

    let def_core = core.clone();
    let cus_core = core.clone();
    let tabs = rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .spacing(6.0)
        .child(ReaderSegmentChip {
            label: "Default".to_string(),
            selected: !custom_tab,
            font_family: None,
            font_weight: FontWeight::SEMI_BOLD,
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                editing_slot.set(None);
                def_core.invoke_or_log(Command::Reader(ReaderAction::SelectColorTab { custom: false }));
            }),
            key: DiffKey::from(&"reader-theme-tab-default"),
        })
        .child(ReaderSegmentChip {
            label: "Custom".to_string(),
            selected: custom_tab,
            font_family: None,
            font_weight: FontWeight::SEMI_BOLD,
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                cus_core.invoke_or_log(Command::Reader(ReaderAction::SelectColorTab { custom: true }));
            }),
            key: DiffKey::from(&"reader-theme-tab-custom"),
        });

    let body: Element = if !custom_tab {
        let mut grid = rect().width(Size::fill()).spacing(8.0);
        for chunk in ReaderColorScheme::PRESETS.chunks(2) {
            let mut row = rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .spacing(8.0);
            for &scheme in chunk {
                let c = core.clone();
                let preview = resolve_reader_palette(scheme, app_is_dark, &settings.custom_colors);
                row = row.child(ReaderThemeSwatchCard {
                    label: scheme.label(),
                    selected: settings.color_scheme == scheme,
                    bg: rgb(preview.background),
                    fg: rgb(preview.foreground),
                    link: rgb(preview.link),
                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        c.invoke_or_log(Command::Reader(ReaderAction::SetColorScheme { scheme }));
                    }),
                    key: DiffKey::from(&format!("reader-scheme-{}", scheme.as_str())),
                });
            }
            grid = grid.child(row);
        }
        grid.into_element()
    } else {
        let active_slot = *editing_slot.read();
        let mut list = rect().width(Size::fill()).spacing(8.0);
        for &slot in CustomColorSlot::ALL {
            let current_hex = settings.custom_colors.get(slot).to_string();
            let swatch_rgb = parse_hex_rgb(&current_hex).unwrap_or((255, 255, 255));
            let is_open = active_slot == Some(slot);
            let cur_hex_for_click = current_hex.clone();

            let row = Pressable::new(8.0)
                .width(Size::fill())
                .key(format!("reader-custom-row-{}", slot.as_str()))
                .child(
                    rect()
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt(slot.label())
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
                        .corner_radius(CornerRadius::new_all(8.0))
                        .background(if is_open {
                            theme.rgba(ThemeRole::Accent).with_alpha(0.14).to_color()
                        } else {
                            theme.color(ThemeRole::SurfaceRaised)
                        })
                        .border(
                            Border::new()
                                .width(1.0)
                                .alignment(BorderAlignment::Inner)
                                .fill(if is_open {
                                    theme.color(ThemeRole::Accent)
                                } else {
                                    border_col
                                }),
                        )
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            if *editing_slot.peek() == Some(slot) {
                                editing_slot.set(None);
                            } else {
                                hex_draft.set(cur_hex_for_click.clone());
                                editing_slot.set(Some(slot));
                            }
                        })
                        .child(
                            label()
                                .text(slot.label())
                                .font_size(theme.font_sizes.sm)
                                .color(text_col),
                        )
                        .child(rect().width(Size::flex(1.0)))
                        .child(
                            label()
                                .text(current_hex.clone())
                                .font_size(theme.font_sizes.xs)
                                .font_family("monospace")
                                .color(muted_col),
                        )
                        .child(
                            rect()
                                .width(Size::px(20.0))
                                .height(Size::px(20.0))
                                .margin(Gaps::new(0.0, 0.0, 0.0, 8.0))
                                .corner_radius(CornerRadius::new_all(5.0))
                                .background(rgb(swatch_rgb))
                                .border(
                                    Border::new()
                                        .width(1.0)
                                        .alignment(BorderAlignment::Inner)
                                        .fill(border_col),
                                ),
                        ),
                );
            list = list.child(row);

            if is_open {
                let mut sw_grid = rect().width(Size::fill()).spacing(6.0);
                for chunk in CUSTOM_SWATCHES.chunks(7) {
                    let mut srow = rect().width(Size::fill()).direction(Direction::Horizontal).spacing(6.0);
                    for &hex in chunk {
                        let c = core.clone();
                        let col_rgb = parse_hex_rgb(hex).unwrap_or((128, 128, 128));
                        let hex_s = hex.to_string();
                        let selected = current_hex.eq_ignore_ascii_case(hex);
                        srow = srow.child(
                            Pressable::new(5.0).key(format!("sw-{}-{hex}", slot.as_str())).child(
                                rect()
                                    .a11y_focusable(true)
                                    .a11y_role(AccessibilityRole::Button)
                                    .a11y_alt(hex)
                                    .width(Size::px(28.0))
                                    .height(Size::px(22.0))
                                    .corner_radius(CornerRadius::new_all(5.0))
                                    .background(rgb(col_rgb))
                                    .border(
                                        Border::new()
                                            .width(if selected { 2.0 } else { 1.0 })
                                            .alignment(BorderAlignment::Inner)
                                            .fill(if selected {
                                                theme.color(ThemeRole::Accent)
                                            } else {
                                                border_col
                                            }),
                                    )
                                    .cursor(CursorIcon::Pointer)
                                    .on_press(move |e: Event<PressEventData>| {
                                        e.stop_propagation();
                                        hex_draft.set(hex_s.clone());
                                        c.invoke_or_log(Command::Reader(ReaderAction::SetCustomColor {
                                            slot,
                                            hex: hex_s.clone(),
                                        }));
                                    }),
                            ),
                        );
                    }
                    sw_grid = sw_grid.child(srow);
                }

                let submit_core = core.clone();
                let apply_core = core.clone();
                let valid_draft = normalize_hex_color(&hex_draft.read()).is_some();
                let hex_row = rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .child(
                        TextField::new(hex_draft)
                            .width(Size::flex(1.0))
                            .placeholder("#RRGGBB")
                            .padding(Gaps::new(5.0, 8.0, 5.0, 8.0))
                            .corner_radius(CornerRadius::new_all(6.0))
                            .background(theme.color(ThemeRole::Surface))
                            .border(border_col, 1.0)
                            .focus_border(theme.color(ThemeRole::Accent), 1.5)
                            .on_submit(move |val: String| {
                                if let Some(norm) = normalize_hex_color(&val) {
                                    hex_draft.set(norm.clone());
                                    submit_core.invoke_or_log(Command::Reader(ReaderAction::SetCustomColor {
                                        slot,
                                        hex: norm,
                                    }));
                                }
                            }),
                    )
                    .child(ReaderActionButton {
                        label: "Apply".to_string(),
                        icon: None,
                        primary: valid_draft,
                        on_press: EventHandler::new(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            let raw = hex_draft.peek().clone();
                            if let Some(norm) = normalize_hex_color(&raw) {
                                hex_draft.set(norm.clone());
                                apply_core
                                    .invoke_or_log(Command::Reader(ReaderAction::SetCustomColor { slot, hex: norm }));
                            }
                        }),
                        key: DiffKey::from(&format!("reader-apply-{}", slot.as_str())),
                    });

                list = list.child(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(8.0, 8.0, 8.0, 8.0))
                        .spacing(8.0)
                        .corner_radius(CornerRadius::new_all(8.0))
                        .background(theme.color(ThemeRole::Surface))
                        .child(sw_grid)
                        .child(hex_row),
                );
            }
        }

        let reset_btn = settings.custom_colors.is_modified().then(|| {
            let rc = core.clone();
            ReaderActionButton {
                label: "Reset defaults".to_string(),
                icon: Some("reset".to_string()),
                primary: false,
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    editing_slot.set(None);
                    rc.invoke_or_log(Command::Reader(ReaderAction::ResetCustomColors));
                }),
                key: DiffKey::from(&"reader-reset-custom-colors"),
            }
        });

        rect()
            .width(Size::fill())
            .spacing(10.0)
            .child(list)
            .maybe_child(reset_btn)
            .into_element()
    };

    rect()
        .width(Size::px(312.0))
        .padding(Gaps::new(16.0, 16.0, 14.0, 16.0))
        .spacing(12.0)
        .child(
            label()
                .text("Theme")
                .font_size(theme.font_sizes.md)
                .font_weight(FontWeight::SEMI_BOLD)
                .color(text_col),
        )
        .child(tabs)
        .child(body)
        .into_element()
}

/// Builds the "Listen" (Read Aloud / Narrate) Liquid Glass popover matching Firefox 160 (`narrate.properties`).
fn build_narrate_popover(
    tab_id: TabId,
    session: Option<&ReaderTabSession>,
    settings: &ReaderSettings,
    voices: &[TtsVoice],
    mut voice_list_open: State<bool>,
    core: &CoreView,
    theme: &ResolvedTheme,
) -> Element {
    let text_col = theme.color(ThemeRole::Text);
    let muted_col = theme.color(ThemeRole::TextMuted);
    let border_col = theme.color(ThemeRole::BorderSubtle);

    let playback = session.map_or(NarratePlaybackState::Stopped, |s| s.narrate.state);
    let is_speaking = playback == NarratePlaybackState::Speaking;
    let is_paused = playback == NarratePlaybackState::Paused;
    let total_segs = session
        .and_then(|s| s.article.as_ref())
        .map_or(0, |a| a.narrate_segments.len());
    let current_seg = session.and_then(|s| s.narrate.current_segment);
    let article_lang = session.and_then(|s| s.article.as_ref()).and_then(|a| a.lang.clone());
    let narrate_err = session.and_then(|s| s.narrate.error.clone());

    let status_text = match (playback, current_seg) {
        (NarratePlaybackState::Speaking, Some(i)) => format!("Reading {} of {}", i + 1, total_segs.max(1)),
        (NarratePlaybackState::Paused, Some(i)) => format!("Paused · {} of {}", i + 1, total_segs.max(1)),
        _ => format!("{total_segs} paragraphs"),
    };

    let prev_core = core.clone();
    let toggle_core = core.clone();
    let stop_core = core.clone();
    let next_core = core.clone();
    let can_prev = current_seg.is_some_and(|i| i > 0) || is_speaking;
    let can_next = current_seg.is_some_and(|i| i + 1 < total_segs) || (!is_speaking && total_segs > 0);

    let transport = rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .main_align(Alignment::center())
        .cross_align(Alignment::center())
        .spacing(10.0)
        .padding(Gaps::new(4.0, 0.0, 4.0, 0.0))
        .child(ReaderCompactIconBtn {
            icon: "media-previous",
            tooltip: "Back (Left arrow)",
            active: false,
            disabled: !can_prev || total_segs == 0,
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                prev_core.invoke_or_log(Command::Reader(ReaderAction::NarratePrev { tab_id: Some(tab_id) }));
            }),
            key: DiffKey::from(&"reader-narrate-prev"),
        })
        .child(ReaderPlayPauseButton {
            speaking: is_speaking,
            disabled: total_segs == 0,
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                toggle_core.invoke_or_log(Command::Reader(ReaderAction::NarrateToggle { tab_id: Some(tab_id) }));
            }),
            key: DiffKey::from(&"reader-narrate-toggle"),
        })
        .child(ReaderCompactIconBtn {
            icon: "stop",
            tooltip: "Stop",
            active: false,
            disabled: !is_speaking && !is_paused,
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                stop_core.invoke_or_log(Command::Reader(ReaderAction::NarrateStop { tab_id: Some(tab_id) }));
            }),
            key: DiffKey::from(&"reader-narrate-stop"),
        })
        .child(ReaderCompactIconBtn {
            icon: "media-next",
            tooltip: "Forward (Right arrow)",
            active: false,
            disabled: !can_next || total_segs == 0,
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                next_core.invoke_or_log(Command::Reader(ReaderAction::NarrateNext { tab_id: Some(tab_id) }));
            }),
            key: DiffKey::from(&"reader-narrate-next"),
        });

    let rate_core = core.clone();
    let mult = settings.narrate_speed_multiplier();
    let speed_badge = if ((mult * 100.0).round() as i32) % 10 == 0 {
        format!("{mult:.1}×")
    } else {
        format!("{mult:.2}×")
    };
    let speed_slider = labeled_slider(
        "Speed",
        "Slower",
        "Faster",
        settings.narrate_rate as f32,
        NARRATE_RATE_MIN as f32,
        NARRATE_RATE_MAX as f32,
        NARRATE_RATE_STEP as f32,
        Some(speed_badge),
        EventHandler::new(move |v: f32| {
            let snapped = ((v / NARRATE_RATE_STEP as f32).round() as i32 * NARRATE_RATE_STEP)
                .clamp(NARRATE_RATE_MIN, NARRATE_RATE_MAX);
            rate_core.invoke_or_log(Command::Reader(ReaderAction::NarrateSetRate { rate: snapped }));
        }),
        theme,
        "reader-slider-speed",
    );

    // Order voices with matching language first (Firefox `VoiceSelect` behaviour).
    let primary_lang = article_lang
        .as_deref()
        .and_then(|l| l.split(['-', '_']).next())
        .map(str::to_ascii_lowercase);
    let mut ordered_voices: Vec<&TtsVoice> = voices.iter().collect();
    ordered_voices.sort_by_key(|v| {
        let same = primary_lang
            .as_deref()
            .is_some_and(|p| !p.is_empty() && v.primary_lang() == p);
        (!same, v.name.to_ascii_lowercase())
    });

    let selected_voice_id = settings.voice_for_language(article_lang.as_deref());
    let selected_voice_label = if selected_voice_id == "automatic" {
        "Default".to_string()
    } else {
        voices
            .iter()
            .find(|v| v.id == selected_voice_id)
            .map(TtsVoice::display_label)
            .unwrap_or_else(|| selected_voice_id.clone())
    };

    let list_open = *voice_list_open.read();
    let voice_toggle = Pressable::new(8.0).width(Size::fill()).child(
        rect()
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::ComboBox)
            .a11y_alt("Voice")
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .padding(Gaps::new(7.0, 10.0, 7.0, 10.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .background(theme.color(ThemeRole::SurfaceRaised))
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(border_col),
            )
            .cursor(CursorIcon::Pointer)
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                let cur = *voice_list_open.peek();
                voice_list_open.set(!cur);
            })
            .child(
                label()
                    .text(selected_voice_label)
                    .font_size(theme.font_sizes.sm)
                    .color(text_col)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis),
            )
            .child(rect().width(Size::flex(1.0)))
            .child(
                Icon::new(if list_open { "chevron-down" } else { "chevron-right" })
                    .size(IconSize::Regular)
                    .role(ThemeRole::TextMuted),
            ),
    );

    let voice_dropdown = list_open.then(|| {
        let mut opts = rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 4.0, 4.0, 4.0))
            .spacing(2.0)
            .corner_radius(CornerRadius::new_all(8.0))
            .background(theme.color(ThemeRole::Surface))
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(border_col),
            );
        let auto_core = core.clone();
        let auto_lang = article_lang.clone();
        opts = opts.child(voice_option_row(
            "Default".to_string(),
            selected_voice_id == "automatic",
            theme,
            EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                voice_list_open.set(false);
                auto_core.invoke_or_log(Command::Reader(ReaderAction::NarrateSetVoice {
                    voice_id: "automatic".to_string(),
                    lang: auto_lang.clone(),
                }));
            }),
            "reader-voice-auto",
        ));
        for (idx, v) in ordered_voices.iter().take(12).enumerate() {
            let vc = core.clone();
            let vid = v.id.clone();
            let vlang = article_lang.clone();
            opts = opts.child(voice_option_row(
                v.display_label(),
                selected_voice_id == v.id,
                theme,
                EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    voice_list_open.set(false);
                    vc.invoke_or_log(Command::Reader(ReaderAction::NarrateSetVoice {
                        voice_id: vid.clone(),
                        lang: vlang.clone(),
                    }));
                }),
                &format!("reader-voice-{idx}"),
            ));
        }
        opts
    });

    let no_voices_hint = voices.is_empty().then(|| {
        label()
            .text("No system voices detected (install speech-dispatcher or espeak-ng).")
            .font_size(theme.font_sizes.xs)
            .color(muted_col)
    });

    let err_banner = narrate_err.map(|msg| {
        rect()
            .width(Size::fill())
            .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .background(theme.rgba(ThemeRole::Warning).with_alpha(0.16).to_color())
            .child(
                label()
                    .text(msg)
                    .font_size(theme.font_sizes.xs)
                    .color(theme.color(ThemeRole::Warning)),
            )
    });

    rect()
        .width(Size::px(300.0))
        .padding(Gaps::new(16.0, 16.0, 14.0, 16.0))
        .spacing(12.0)
        .child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .child(
                    label()
                        .text("Listen")
                        .font_size(theme.font_sizes.md)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(text_col),
                )
                .child(rect().width(Size::flex(1.0)))
                .child(
                    label()
                        .text(status_text)
                        .font_size(theme.font_sizes.xs)
                        .color(muted_col),
                ),
        )
        .child(transport)
        .child(rect().width(Size::fill()).height(Size::px(1.0)).background(border_col))
        .child(speed_slider)
        .child(
            rect()
                .width(Size::fill())
                .spacing(6.0)
                .child(label().text("Voice").font_size(theme.font_sizes.xs).color(muted_col))
                .child(voice_toggle)
                .maybe_child(voice_dropdown)
                .maybe_child(no_voices_hint),
        )
        .maybe_child(err_banner)
        .into_element()
}

fn voice_option_row(
    name: String,
    selected: bool,
    theme: &ResolvedTheme,
    on_press: EventHandler<Event<PressEventData>>,
    key: &str,
) -> Element {
    let accent = theme.rgba(ThemeRole::Accent);
    Pressable::new(6.0)
        .width(Size::fill())
        .key(key.to_string())
        .child(
            rect()
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(name.clone())
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .padding(Gaps::new(5.0, 8.0, 5.0, 8.0))
                .corner_radius(CornerRadius::new_all(6.0))
                .background(if selected {
                    accent.with_alpha(0.18).to_color()
                } else {
                    Color::TRANSPARENT
                })
                .cursor(CursorIcon::Pointer)
                .on_press(on_press)
                .child(
                    label()
                        .text(name)
                        .font_size(theme.font_sizes.sm)
                        .color(if selected {
                            theme.color(ThemeRole::Accent)
                        } else {
                            theme.color(ThemeRole::Text)
                        })
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis),
                )
                .child(rect().width(Size::flex(1.0)))
                .maybe_child(selected.then(|| Icon::new("check").size(IconSize::Small).role(ThemeRole::Accent))),
        )
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn labeled_slider(
    title: &str,
    min_label: &str,
    max_label: &str,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    badge: Option<String>,
    on_change: EventHandler<f32>,
    theme: &ResolvedTheme,
    key: &str,
) -> Element {
    let text_col = theme.color(ThemeRole::Text);
    let muted_col = theme.color(ThemeRole::TextMuted);
    rect()
        .width(Size::fill())
        .spacing(4.0)
        .child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .child(
                    label()
                        .text(title.to_string())
                        .font_size(theme.font_sizes.sm)
                        .font_weight(FontWeight::MEDIUM)
                        .color(text_col),
                )
                .child(rect().width(Size::flex(1.0)))
                .maybe_child(badge.map(|b| {
                    label()
                        .text(b)
                        .font_size(theme.font_sizes.xs)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(theme.color(ThemeRole::Accent))
                })),
        )
        .child(
            KitSlider::new(value)
                .key(key.to_string())
                .range(min, max)
                .step(Some(step))
                .on_change(on_change),
        )
        .child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .child(label().text(min_label.to_string()).font_size(11.0).color(muted_col))
                .child(rect().width(Size::flex(1.0)))
                .child(label().text(max_label.to_string()).font_size(11.0).color(muted_col)),
        )
        .into_element()
}

/// Vertical floating toolbar icon button with Liquid Glass press physics and tooltip.
#[derive(Clone, PartialEq)]
struct ReaderToolButton {
    icon: &'static str,
    tooltip: &'static str,
    active: bool,
    accent: bool,
    disabled: bool,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for ReaderToolButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ReaderToolButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let liquid = use_liquid_press(enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let accent = theme.rgba(ThemeRole::Accent);
        let rest_bg = if self.active {
            accent.with_alpha(0.20).to_color()
        } else {
            Color::TRANSPARENT
        };
        let hover_bg = if self.active {
            accent.with_alpha(0.28).to_color()
        } else {
            theme.color(ThemeRole::Hover)
        };
        let press_bg = accent.with_alpha(0.32).to_color();
        let bg = feedback.background(rest_bg, hover_bg, press_bg);

        let on_press = self.on_press.clone();
        let icon_role = if self.accent {
            ThemeRole::Accent
        } else {
            ThemeRole::Text
        };

        KitTooltip::new(self.tooltip).child(
            liquid.attach(
                rect()
                    .child(liquid.lift(Corners::Fixed(10.0)))
                    .a11y_id(a11y_id)
                    .a11y_enabled(enabled)
                    .a11y_focusable(enabled)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(self.tooltip)
                    .width(Size::px(34.0))
                    .height(Size::px(34.0))
                    .corner_radius(CornerRadius::new_all(10.0))
                    .background(bg)
                    .border(focus_ring_border(
                        focus() == Focus::Keyboard && enabled,
                        &theme,
                        Border::new(),
                    ))
                    .opacity(if enabled { 1.0 } else { 0.40 })
                    .center()
                    .cursor(if enabled {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    })
                    .on_pointer_over(feedback.on_pointer_over())
                    .on_pointer_out(feedback.on_pointer_out())
                    .on_press(move |e: Event<PressEventData>| {
                        if enabled {
                            on_press.call(e);
                        }
                    })
                    .child(Icon::new(self.icon).size(IconSize::Regular).role(icon_role)),
                Some(feedback),
            ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Compact square icon button used inside Reader View popovers (text size +/-, alignment, transport prev/stop/next).
#[derive(Clone, PartialEq)]
struct ReaderCompactIconBtn {
    icon: &'static str,
    tooltip: &'static str,
    active: bool,
    disabled: bool,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for ReaderCompactIconBtn {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ReaderCompactIconBtn {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let accent = theme.rgba(ThemeRole::Accent);
        let rest_bg = if self.active {
            accent.with_alpha(0.22).to_color()
        } else {
            theme.color(ThemeRole::SurfaceRaised)
        };
        let hover_bg = if self.active {
            accent.with_alpha(0.30).to_color()
        } else {
            theme.color(ThemeRole::Hover)
        };
        let bg = feedback.background(rest_bg, hover_bg, accent.with_alpha(0.34).to_color());
        let border_col = if self.active {
            accent.with_alpha(0.75).to_color()
        } else {
            theme.color(ThemeRole::BorderSubtle)
        };
        let on_press = self.on_press.clone();

        KitTooltip::new(self.tooltip).child(
            rect()
                .child(PressLift::new(Corners::Fixed(8.0)))
                .a11y_id(a11y_id)
                .a11y_enabled(enabled)
                .a11y_focusable(enabled)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.tooltip)
                .width(Size::px(34.0))
                .height(Size::px(30.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(bg)
                .border(focus_ring_border(
                    focus() == Focus::Keyboard && enabled,
                    &theme,
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(border_col),
                ))
                .opacity(if enabled { 1.0 } else { 0.42 })
                .center()
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    if enabled {
                        on_press.call(e);
                    }
                })
                .child(Icon::new(self.icon).size(IconSize::Regular).role(if self.active {
                    ThemeRole::Accent
                } else {
                    ThemeRole::Text
                })),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Primary accent circular Play/Pause button for Read Aloud.
#[derive(Clone, PartialEq)]
struct ReaderPlayPauseButton {
    speaking: bool,
    disabled: bool,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for ReaderPlayPauseButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ReaderPlayPauseButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let liquid = use_liquid_press(enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let accent = theme.rgba(ThemeRole::Accent);
        let bg = feedback.background(
            accent.to_color(),
            accent.with_alpha(0.90).to_color(),
            accent.with_alpha(0.78).to_color(),
        );
        let tip = if self.speaking { "Pause (N)" } else { "Start (N)" };
        let icon = if self.speaking { "pause" } else { "play" };
        let on_press = self.on_press.clone();

        KitTooltip::new(tip).child(
            liquid.attach(
                rect()
                    .child(liquid.lift(Corners::Capsule))
                    .a11y_id(a11y_id)
                    .a11y_enabled(enabled)
                    .a11y_focusable(enabled)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(tip)
                    .width(Size::px(42.0))
                    .height(Size::px(42.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(bg)
                    .border(focus_ring_border(
                        focus() == Focus::Keyboard && enabled,
                        &theme,
                        Border::new(),
                    ))
                    .opacity(if enabled { 1.0 } else { 0.45 })
                    .center()
                    .cursor(if enabled {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    })
                    .on_pointer_over(feedback.on_pointer_over())
                    .on_pointer_out(feedback.on_pointer_out())
                    .on_press(move |e: Event<PressEventData>| {
                        if enabled {
                            on_press.call(e);
                        }
                    })
                    .child(Icon::new(icon).size(IconSize::Large).role(ThemeRole::TextOnAccent)),
                Some(feedback),
            ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Flex-equal segmented option button (Font family, Font weight, Default/Custom Theme tab).
#[derive(Clone, PartialEq)]
struct ReaderSegmentChip {
    label: String,
    selected: bool,
    font_family: Option<&'static str>,
    font_weight: FontWeight,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for ReaderSegmentChip {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ReaderSegmentChip {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let accent = theme.rgba(ThemeRole::Accent);
        let rest_bg = if self.selected {
            accent.with_alpha(0.20).to_color()
        } else {
            theme.color(ThemeRole::SurfaceRaised)
        };
        let hover_bg = if self.selected {
            accent.with_alpha(0.28).to_color()
        } else {
            theme.color(ThemeRole::Hover)
        };
        let bg = feedback.background(rest_bg, hover_bg, accent.with_alpha(0.32).to_color());
        let border_col = if self.selected {
            accent.with_alpha(0.75).to_color()
        } else {
            mix_color(
                theme.color(ThemeRole::BorderSubtle),
                accent.with_alpha(0.45).to_color(),
                feedback.hover_progress(),
            )
        };
        let on_press = self.on_press.clone();

        let mut lbl = label()
            .text(self.label.clone())
            .font_size(theme.font_sizes.sm)
            .font_weight(self.font_weight)
            .color(if self.selected {
                theme.color(ThemeRole::Accent)
            } else {
                theme.color(ThemeRole::Text)
            })
            .max_lines(1);
        if let Some(ff) = self.font_family {
            lbl = lbl.font_family(ff);
        }

        rect()
            .child(PressLift::new(Corners::Fixed(8.0)))
            .a11y_id(a11y_id)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(self.label.clone())
            .width(Size::flex(1.0))
            .height(Size::px(30.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .background(bg)
            .border(focus_ring_border(
                focus() == Focus::Keyboard,
                &theme,
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(border_col),
            ))
            .center()
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_press(move |e: Event<PressEventData>| on_press.call(e))
            .child(lbl)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Theme preset swatch card (Auto, Light, Dark, Sepia, Contrast, Gray).
#[derive(Clone, PartialEq)]
struct ReaderThemeSwatchCard {
    label: &'static str,
    selected: bool,
    bg: Color,
    fg: Color,
    link: Color,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for ReaderThemeSwatchCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ReaderThemeSwatchCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let accent = theme.color(ThemeRole::Accent);
        let border_col = if self.selected {
            accent
        } else {
            mix_color(
                theme.color(ThemeRole::BorderSubtle),
                accent,
                feedback.hover_progress() * 0.5,
            )
        };
        let on_press = self.on_press.clone();

        rect()
            .child(PressLift::new(Corners::Fixed(10.0)))
            .a11y_id(a11y_id)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(self.label)
            .width(Size::flex(1.0))
            .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(10.0)
            .corner_radius(CornerRadius::new_all(10.0))
            .background(if self.selected {
                theme.rgba(ThemeRole::Accent).with_alpha(0.14).to_color()
            } else {
                theme.color(ThemeRole::SurfaceRaised)
            })
            .border(focus_ring_border(
                focus() == Focus::Keyboard,
                &theme,
                Border::new()
                    .width(if self.selected { 1.5 } else { 1.0 })
                    .alignment(BorderAlignment::Inner)
                    .fill(border_col),
            ))
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_press(move |e: Event<PressEventData>| on_press.call(e))
            .child(
                // Mini page-swatch preview showing background, foreground bar, and link dot.
                rect()
                    .width(Size::px(30.0))
                    .height(Size::px(22.0))
                    .padding(Gaps::new(4.0, 5.0, 4.0, 5.0))
                    .spacing(3.0)
                    .corner_radius(CornerRadius::new_all(6.0))
                    .background(self.bg)
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(theme.color(ThemeRole::BorderSubtle)),
                    )
                    .child(
                        rect()
                            .width(Size::px(18.0))
                            .height(Size::px(3.0))
                            .corner_radius(CornerRadius::new_all(1.5))
                            .background(self.fg),
                    )
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .spacing(3.0)
                            .child(
                                rect()
                                    .width(Size::px(10.0))
                                    .height(Size::px(2.5))
                                    .corner_radius(CornerRadius::new_all(1.5))
                                    .background(self.fg),
                            )
                            .child(
                                rect()
                                    .width(Size::px(5.0))
                                    .height(Size::px(2.5))
                                    .corner_radius(CornerRadius::new_all(1.5))
                                    .background(self.link),
                            ),
                    ),
            )
            .child(
                label()
                    .text(self.label)
                    .font_size(theme.font_sizes.sm)
                    .font_weight(if self.selected {
                        FontWeight::SEMI_BOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .color(if self.selected {
                        accent
                    } else {
                        theme.color(ThemeRole::Text)
                    }),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Full-width or inline pill action button (Reset defaults, Close Reader View, Apply hex).
#[derive(Clone, PartialEq)]
struct ReaderActionButton {
    label: String,
    icon: Option<String>,
    primary: bool,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for ReaderActionButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ReaderActionButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let accent = theme.rgba(ThemeRole::Accent);
        let rest_bg = if self.primary {
            accent.to_color()
        } else {
            theme.color(ThemeRole::SurfaceRaised)
        };
        let hover_bg = if self.primary {
            accent.with_alpha(0.90).to_color()
        } else {
            theme.color(ThemeRole::Hover)
        };
        let press_bg = if self.primary {
            accent.with_alpha(0.78).to_color()
        } else {
            accent.with_alpha(0.22).to_color()
        };
        let bg = feedback.background(rest_bg, hover_bg, press_bg);
        let fg_role = if self.primary {
            ThemeRole::TextOnAccent
        } else {
            ThemeRole::Text
        };
        let on_press = self.on_press.clone();

        rect()
            .child(PressLift::new(Corners::Fixed(8.0)))
            .a11y_id(a11y_id)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(self.label.clone())
            .direction(Direction::Horizontal)
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .spacing(6.0)
            .padding(Gaps::new(7.0, 12.0, 7.0, 12.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .background(bg)
            .border(focus_ring_border(
                focus() == Focus::Keyboard,
                &theme,
                Border::new()
                    .width(if self.primary { 0.0 } else { 1.0 })
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::BorderSubtle)),
            ))
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_press(move |e: Event<PressEventData>| on_press.call(e))
            .maybe_child(
                self.icon
                    .as_ref()
                    .map(|name| Icon::new(name.clone()).size(IconSize::Regular).role(fg_role)),
            )
            .child(
                label()
                    .text(self.label.clone())
                    .font_size(theme.font_sizes.sm)
                    .font_weight(FontWeight::MEDIUM)
                    .color(theme.color(fg_role)),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
