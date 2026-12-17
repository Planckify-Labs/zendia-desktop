/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Page Info: the old fork's (Firefox's) Page Info window, as its own OS window with the General, Media, Permissions
//! and Security tabs (`04-pageinfo-security-dark.png`, `05-pageinfo-*-dark.png`).
//!
//! One window per page address, as `BrowserCommands.pageInfo`: asking again for the same address focuses it and
//! switches its tab. The page's facts come from the automation world, what the site stores from the engine
//! (`zendia_site_data_info`), the connection from [`zendia_site_security`], and permissions from the core's site
//! store, which the site panel shares.

pub mod facts;

use crate::hub_adapter::HubTabAdapter;
use crate::ui::chrome::address_bar::clear_data_dialog::ClearSiteDataPrompt;
use crate::ui::core_view::{CoreView, use_core, use_provide_core_with_observer};
use crate::ui::kit::{Icon, IconSize, use_provide_text_focus};
use crate::ui::theme::{use_provide_theme, use_theme};
use facts::{MediaItem, PageFacts};
use freya::prelude::*;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use zendia_automation::{AutomationRequest, AutomationResponse};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::TabId;
use zendia_browser_core::site_info::{
    PageInfoSection, PermissionState, SiteDataUsage, SitePermissionKind, origin_for_url,
};
use zendia_browser_core::tab_source::TabSource;
use zendia_site_security::TlsDetails;
use zendia_site_security::fetch::Fetched;

const WINDOW_WIDTH: f64 = 690.0;
const WINDOW_HEIGHT: f64 = 548.0;
const FONT: f32 = 13.0;

struct OpenWindow {
    window_id: Option<freya::winit::window::WindowId>,
    section_tx: async_channel::Sender<PageInfoSection>,
}

/// Opens Page Info windows from the browser window.
#[derive(Clone, Default)]
pub struct PageInfoWindowHost {
    windows: Arc<Mutex<HashMap<String, OpenWindow>>>,
}

impl PageInfoWindowHost {
    pub fn open(
        &self,
        core: Arc<dyn BrowserCore>,
        adapter: Option<Arc<HubTabAdapter>>,
        tab_id: TabId,
        url: String,
        title: String,
        section: PageInfoSection,
    ) {
        {
            let windows = self.windows.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(open) = windows.get(&url) {
                let _ = open.section_tx.try_send(section);
                if let Some(window_id) = open.window_id {
                    Platform::get().focus_window(window_id);
                }
                return;
            }
        }
        let (section_tx, section_rx) = async_channel::unbounded();
        self.windows.lock().unwrap_or_else(|error| error.into_inner()).insert(
            url.clone(),
            OpenWindow {
                window_id: None,
                section_tx,
            },
        );
        let windows = Arc::clone(&self.windows);
        let windows_on_close = Arc::clone(&self.windows);
        let key = url.clone();
        let key_on_close = url.clone();
        spawn_global(async move {
            let app = PageInfoApp {
                core,
                adapter,
                tab_id,
                url: url.clone(),
                page_title: title,
                initial: section,
                section_rx,
            };
            let glass = crate::ui::chrome::window_glass_enabled();
            let config = crate::ui::identity::window_config(app)
                .with_transparency(glass)
                .with_background(if glass { Color::TRANSPARENT } else { Color::WHITE })
                // Freya keeps window titles as `&'static str`; one short title per window opened.
                .with_title(Box::leak(format!("Page Info — {url}").into_boxed_str()))
                .with_size(WINDOW_WIDTH, WINDOW_HEIGHT)
                .with_min_size(WINDOW_WIDTH, 440.0)
                .with_on_close(move |_, _| {
                    windows_on_close
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .remove(&key_on_close);
                    CloseDecision::Close
                });
            let window_id = Platform::get().launch_window(config).await;
            if let Some(open) = windows.lock().unwrap_or_else(|error| error.into_inner()).get_mut(&key) {
                open.window_id = Some(window_id);
            }
        });
    }
}

/// Installs [`PageInfoWindowHost`] into the browser window's context.
pub fn use_provide_page_info_host() -> PageInfoWindowHost {
    let host = use_hook(PageInfoWindowHost::default);
    use_provide_context({
        let host = host.clone();
        move || host
    })
}

/// The window's app.
struct PageInfoApp {
    core: Arc<dyn BrowserCore>,
    adapter: Option<Arc<HubTabAdapter>>,
    tab_id: TabId,
    url: String,
    page_title: String,
    initial: PageInfoSection,
    section_rx: async_channel::Receiver<PageInfoSection>,
}

impl App for PageInfoApp {
    fn render(&self) -> impl IntoElement {
        let core = use_provide_core_with_observer(Arc::clone(&self.core), |_| {});
        let _theme = use_provide_theme(&core);
        // Desktop & persisted Liquid Glass appearance (LiquidGlassPort.md, InkSystem.md section 12).
        let _appearance = crate::ui::theme::use_browser_glass_appearance(&core);
        let _text_focus = use_provide_text_focus();
        let section = use_state(|| self.initial);
        let facts = use_state(|| None::<Result<PageFacts, String>>);
        let usage = use_state(|| None::<SiteDataUsage>);
        let tls = use_state(|| None::<Arc<Result<TlsDetails, String>>>);

        use_hook({
            let rx = self.section_rx.clone();
            move || {
                spawn_in_window(async move {
                    while let Ok(next) = rx.recv().await {
                        let mut section = section;
                        section.set_if_modified(next);
                    }
                });
            }
        });

        // Page facts, site data and the connection load off the UI thread.
        use_hook({
            let adapter = self.adapter.clone();
            let tab_id = self.tab_id;
            let url = self.url.clone();
            let title = self.page_title.clone();
            move || {
                let (tx, rx) = async_channel::unbounded::<Result<PageFacts, String>>();
                let facts_adapter = adapter.clone();
                let fallback_url = url.clone();
                std::thread::spawn(move || {
                    let answer = match facts_adapter {
                        Some(adapter) => adapter
                            .eval_automation_sync(
                                tab_id,
                                AutomationRequest::PageInfo,
                                std::time::Duration::from_secs(4),
                            )
                            .and_then(|response| match response {
                                AutomationResponse::AgentResult { data } => {
                                    serde_json::from_value::<PageFacts>(data).map_err(|error| error.to_string())
                                }
                                other => Err(format!("unexpected answer {other:?}")),
                            }),
                        None => Ok(PageFacts {
                            title,
                            url: fallback_url,
                            ..Default::default()
                        }),
                    };
                    let _ = tx.try_send(answer);
                });
                spawn_in_window(async move {
                    if let Ok(answer) = rx.recv().await {
                        let mut facts = facts;
                        facts.set(Some(answer));
                    }
                });
                reload_site_data(adapter.clone(), url.clone(), usage);
                if let Some((host, port)) = zendia_site_security::https_host_port(&url) {
                    let (tx, rx) = async_channel::unbounded();
                    std::thread::spawn(move || {
                        let _ = tx.try_send(zendia_site_security::details(&host, port));
                    });
                    spawn_in_window(async move {
                        if let Ok(answer) = rx.recv().await {
                            let mut tls = tls;
                            tls.set(Some(answer));
                        }
                    });
                }
            }
        });

        let glass = crate::ui::chrome::window_glass_enabled();
        use_provide_context(|| PageInfoGlass(glass));
        let tokens = crate::ui::theme::glass_tokens_for(use_theme().scheme);
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .child(PageInfoView {
                url: self.url.clone(),
                adapter: self.adapter.clone(),
                section,
                facts,
                usage,
                tls,
            })
            .maybe_child(glass.then(|| crate::ui::liquid_glass::WindowGlass::new(tokens)))
    }
}

fn reload_site_data(adapter: Option<Arc<HubTabAdapter>>, url: String, usage: State<Option<SiteDataUsage>>) {
    let Some(adapter) = adapter else {
        return;
    };
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return;
    }
    let (tx, rx) = async_channel::unbounded();
    std::thread::spawn(move || {
        let _ = tx.try_send(adapter.site_data_info(&url).unwrap_or_default());
    });
    spawn_in_window(async move {
        if let Ok(answer) = rx.recv().await {
            let mut usage = usage;
            usage.set(Some(answer));
        }
    });
}

/// The fork's GTK colours (dark: `05-pageinfo-permTab-dark.png`; light: Adwaita).
#[derive(Clone, Copy, PartialEq)]
struct Palette {
    window: Color,
    strip: Color,
    view: Color,
    border: Color,
    separator: Color,
    text: Color,
    strong: Color,
    dim: Color,
    selected_bg: Color,
    selected_text: Color,
    button: Color,
    button_border: Color,
    check_bg: Color,
    check_mark: Color,
    radio_off: Color,
    radio_ring: Color,
    header: Color,
}

fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            window: Color::from_rgb(53, 53, 53),
            strip: Color::from_rgb(45, 45, 45),
            view: Color::from_rgb(45, 45, 45),
            border: Color::from_rgb(27, 27, 27),
            separator: Color::from_rgb(58, 58, 58),
            text: Color::from_rgb(238, 238, 236),
            strong: Color::from_rgb(255, 255, 255),
            dim: Color::from_rgb(129, 129, 129),
            selected_bg: Color::from_rgb(21, 83, 158),
            selected_text: Color::from_rgb(255, 255, 255),
            button: Color::from_rgb(51, 51, 51),
            button_border: Color::from_rgb(80, 80, 80),
            check_bg: Color::from_rgb(49, 40, 95),
            check_mark: Color::from_rgb(201, 191, 255),
            radio_off: Color::from_rgb(34, 33, 40),
            radio_ring: Color::from_rgb(129, 129, 129),
            header: Color::from_rgb(104, 104, 103),
        }
    } else {
        Palette {
            window: Color::from_rgb(246, 245, 244),
            strip: Color::from_rgb(235, 235, 235),
            view: Color::from_rgb(255, 255, 255),
            border: Color::from_rgb(205, 199, 194),
            separator: Color::from_rgb(225, 222, 219),
            text: Color::from_rgb(46, 52, 54),
            strong: Color::from_rgb(0, 0, 0),
            dim: Color::from_rgb(146, 149, 149),
            selected_bg: Color::from_rgb(53, 132, 228),
            selected_text: Color::from_rgb(255, 255, 255),
            button: Color::from_rgb(253, 253, 253),
            button_border: Color::from_rgb(205, 199, 194),
            check_bg: Color::from_rgb(145, 65, 172),
            check_mark: Color::from_rgb(255, 255, 255),
            radio_off: Color::from_rgb(255, 255, 255),
            radio_ring: Color::from_rgb(146, 149, 149),
            header: Color::from_rgb(120, 120, 120),
        }
    }
}

fn side_top() -> BorderWidth {
    BorderWidth {
        top: 1.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    }
}

fn side_right() -> BorderWidth {
    BorderWidth {
        top: 0.0,
        right: 1.0,
        bottom: 0.0,
        left: 0.0,
    }
}

fn side_bottom() -> BorderWidth {
    BorderWidth {
        top: 0.0,
        right: 0.0,
        bottom: 1.0,
        left: 0.0,
    }
}

/// Whether the Page Info window is glass over the desktop (as the main window is): its window and tab strip then let
/// the glass through, and its views are a whiter frost over it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PageInfoGlass(bool);

fn use_palette() -> Palette {
    let scheme = use_theme().scheme;
    let mut p = palette(scheme.is_dark());
    if try_consume_context::<PageInfoGlass>().is_some_and(|glass| glass.0) {
        let appearance = crate::ui::liquid_glass::use_glass_appearance();
        let tokens = crate::ui::theme::glass_tokens_for(scheme);
        let chrome = (crate::ui::liquid_glass::window_glass_alpha(&tokens, &appearance) * 255.0).round() as u8;
        let pane = (crate::ui::liquid_glass::window_pane_alpha(&appearance) * 255.0).round() as u8;
        p.window = p.window.with_a(chrome);
        p.strip = Color::TRANSPARENT;
        p.view = p.view.with_a(pane);
    }
    p
}

/// A label with its access key underlined, as the fork's XUL labels.
fn mnemonic(text: &str, key: Option<char>, color: Color, bold: bool) -> Element {
    let weight = if bold { FontWeight::BOLD } else { FontWeight::NORMAL };
    let position = key.and_then(|key| {
        text.char_indices()
            .find(|(_, c)| c.eq_ignore_ascii_case(&key))
            .map(|(index, c)| (index, c.len_utf8()))
    });
    let mut para = paragraph()
        .font_size(FONT)
        .color(color)
        .font_weight(weight)
        .max_lines(1);
    match position {
        Some((index, len)) => {
            para = para
                .span(Span::new(text[..index].to_string()))
                .span(Span::new(text[index..index + len].to_string()).text_decoration(TextDecoration::Underline))
                .span(Span::new(text[index + len..].to_string()));
        }
        None => para = para.span(Span::new(text.to_string())),
    }
    para.into_element()
}

/// A GTK push button.
fn push_button(text: &str, key: Option<char>, enabled: bool, p: Palette, on_press: impl FnMut() + 'static) -> Element {
    let mut on_press = on_press;
    let color = if enabled { p.text } else { p.dim };
    rect()
        .a11y_role(AccessibilityRole::Button)
        .a11y_alt(text.to_string())
        .height(Size::px(27.0))
        .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
        .min_width(Size::px(84.0))
        .corner_radius(CornerRadius::new_all(4.0))
        .background(p.button)
        .border(
            Border::new()
                .width(1.0)
                .alignment(BorderAlignment::Inner)
                .fill(p.button_border),
        )
        .center()
        .cursor(if enabled {
            CursorIcon::Pointer
        } else {
            CursorIcon::Default
        })
        .on_press(move |e: Event<PressEventData>| {
            e.stop_propagation();
            if enabled {
                on_press();
            }
        })
        .child(mnemonic(text, key, color, false))
        .into_element()
}

fn open_in_browser(core: &CoreView, url: String) {
    core.invoke_or_log(Command::TabNew {
        url: Some(url),
        after: None,
        activate: true,
    });
}

fn help_row(core: CoreView, p: Palette) -> Element {
    rect()
        .width(Size::fill())
        .padding(Gaps::new(8.0, 23.0, 8.0, 0.0))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .main_align(Alignment::End)
        .child(push_button("Help", None, true, p, move || {
            open_in_browser(&core, facts::HELP_URL.to_string())
        }))
        .into_element()
}

#[derive(Clone)]
struct PageInfoView {
    url: String,
    adapter: Option<Arc<HubTabAdapter>>,
    section: State<PageInfoSection>,
    facts: State<Option<Result<PageFacts, String>>>,
    usage: State<Option<SiteDataUsage>>,
    tls: State<Option<Arc<Result<TlsDetails, String>>>>,
}

impl PartialEq for PageInfoView {
    fn eq(&self, other: &Self) -> bool {
        self.url == other.url
            && same_adapter(&self.adapter, &other.adapter)
            && self.section == other.section
            && self.facts == other.facts
            && self.usage == other.usage
            && self.tls == other.tls
    }
}

fn same_adapter(a: &Option<Arc<HubTabAdapter>>, b: &Option<Arc<HubTabAdapter>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn scheme_of(url: &str) -> String {
    url.split_once(':')
        .map(|(scheme, _)| scheme.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Which tabs show, as Firefox: Media once there is media, Permissions for web, file and extension pages, Security
/// for everything but internal pages.
fn visible_sections(url: &str, facts: Option<&PageFacts>) -> Vec<PageInfoSection> {
    let scheme = scheme_of(url);
    let mut sections = vec![PageInfoSection::General];
    if facts.is_some_and(|facts| !facts.media.is_empty()) {
        sections.push(PageInfoSection::Media);
    }
    if matches!(
        scheme.as_str(),
        "http" | "https" | "file" | "moz-extension" | "chrome-extension"
    ) {
        sections.push(PageInfoSection::Permissions);
    }
    if matches!(scheme.as_str(), "http" | "https" | "file") {
        sections.push(PageInfoSection::Security);
    }
    sections
}

impl Component for PageInfoView {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let core = use_core();
        let facts_read = self.facts.read().clone();
        let loaded = facts_read.as_ref().and_then(|answer| answer.as_ref().ok()).cloned();
        let sections = visible_sections(&self.url, loaded.as_ref());
        let current = *self.section.read();
        let shown = if sections.contains(&current) {
            current
        } else {
            PageInfoSection::General
        };
        let mut section_state = self.section;

        let tab = |section: PageInfoSection, text: &'static str, key: char, icon: &'static str| {
            let selected = section == shown;
            let mut section_state = section_state;
            rect()
                .a11y_role(AccessibilityRole::Tab)
                .a11y_alt(text)
                .height(Size::px(56.0))
                .padding(Gaps::new(2.0, 6.0, 0.0, 6.0))
                .background(if selected { p.selected_bg } else { Color::TRANSPARENT })
                .cross_align(Alignment::Center)
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| section_state.set(section))
                // A page info header: the icon's duotone variant at the display size (IconGuide.md, section 3).
                .child(Icon::new(icon).size(IconSize::Display(32)).duotone(true).color(p.text))
                .child(rect().height(Size::px(3.0)))
                .child(mnemonic(
                    text,
                    Some(key),
                    if selected { p.selected_text } else { p.text },
                    false,
                ))
                .into_element()
        };
        let mut strip = rect()
            .width(Size::fill())
            .height(Size::px(57.0))
            .background(p.strip)
            .border(
                Border::new()
                    .width(side_bottom())
                    .alignment(BorderAlignment::Inner)
                    .fill(p.border),
            )
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .padding(Gaps::new(0.0, 0.0, 0.0, 13.0))
            .spacing(2.0);
        for section in &sections {
            strip = strip.child(match section {
                PageInfoSection::General => tab(*section, "General", 'G', "info"),
                PageInfoSection::Media => tab(*section, "Media", 'M', "media"),
                PageInfoSection::Permissions => tab(*section, "Permissions", 'P', "permissions"),
                PageInfoSection::Security => tab(*section, "Security", 'S', "lock"),
            });
        }

        let body: Element = match shown {
            PageInfoSection::General => GeneralTab {
                url: self.url.clone(),
                facts: facts_read.clone(),
            }
            .into_element(),
            PageInfoSection::Media => MediaTab {
                media: loaded.as_ref().map(|facts| facts.media.clone()).unwrap_or_default(),
                page_url: self.url.clone(),
            }
            .into_element(),
            PageInfoSection::Permissions => PermissionsTab { url: self.url.clone() }.into_element(),
            PageInfoSection::Security => SecurityTab {
                url: self.url.clone(),
                adapter: self.adapter.clone(),
                usage: self.usage,
                tls: self.tls,
                today_start: loaded.as_ref().map(|facts| facts.today_start).unwrap_or_default(),
            }
            .into_element(),
        };

        // Alt+G/M/P/S switch tabs, Escape and Ctrl+W close, as in the fork.
        let key_sections = sections.clone();
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .background(p.window)
            .content(Content::Flex)
            .font_size(FONT)
            .color(p.text)
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                let alt = e.modifiers.contains(Modifiers::ALT);
                let ctrl = e.modifiers.contains(Modifiers::CONTROL);
                match &e.key {
                    Key::Named(NamedKey::Escape) => Platform::get().close_window(Platform::window_id()),
                    Key::Character(c) if ctrl && c.eq_ignore_ascii_case("w") => {
                        Platform::get().close_window(Platform::window_id())
                    }
                    Key::Character(c) if alt => {
                        let target = match c.to_ascii_lowercase().as_str() {
                            "g" => Some(PageInfoSection::General),
                            "m" => Some(PageInfoSection::Media),
                            "p" => Some(PageInfoSection::Permissions),
                            "s" => Some(PageInfoSection::Security),
                            _ => None,
                        };
                        if let Some(target) = target.filter(|target| key_sections.contains(target)) {
                            section_state.set(target);
                        }
                    }
                    _ => {}
                }
            })
            .child(strip)
            .child(rect().width(Size::fill()).height(Size::flex(1.0)).child(body))
            .child(help_row(core, p))
            .into_element()
    }
}

// ---------------------------------------------------------------------------------------------------------------
// General

#[derive(Clone, PartialEq)]
struct GeneralTab {
    url: String,
    facts: Option<Result<PageFacts, String>>,
}

fn field_row(name: &str, value: &str, p: Palette, name_width: f32) -> Element {
    rect()
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .height(Size::px(23.0))
        .cross_align(Alignment::Center)
        .child(
            rect()
                .width(Size::px(name_width))
                .child(label().text(name.to_string()).font_size(FONT).color(p.text)),
        )
        .child(
            paragraph()
                .width(Size::flex(1.0))
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .font_size(FONT)
                .color(p.text)
                .span(Span::new(value.to_string())),
        )
        .into_element()
}

impl Component for GeneralTab {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let facts = self.facts.clone().and_then(Result::ok).unwrap_or_else(|| PageFacts {
            url: self.url.clone(),
            ..Default::default()
        });
        let mut rows = rect().width(Size::fill()).padding(Gaps::new(8.0, 13.0, 0.0, 13.0));
        let mut push = |name: &str, value: &str| {
            if !value.is_empty() {
                rows = std::mem::replace(&mut rows, rect()).child(field_row(name, value, p, 108.0));
            }
        };
        let title = if facts.title.is_empty() {
            "Untitled Page:".to_string()
        } else {
            facts.title.clone()
        };
        push("Title:", &title);
        push("Address:", &facts.url);
        rows = rows.child(rect().height(Size::px(6.0)));
        let mut push = |name: &str, value: &str| {
            if !value.is_empty() {
                rows = std::mem::replace(&mut rows, rect()).child(field_row(name, value, p, 108.0));
            }
        };
        push("Type:", &facts.content_type);
        let mode = if facts.quirks {
            "Quirks mode"
        } else {
            "Standards compliance mode"
        };
        if self.facts.as_ref().is_some_and(Result::is_ok) {
            push("Render Mode:", mode);
        }
        push("Text Encoding:", &facts.encoding);
        if facts.size > 0 {
            push("Size:", &facts::general_size(facts.size));
        }
        push("Referring URL:", &facts.referrer);
        rows = rows.child(rect().height(Size::px(6.0)));
        let modified = if facts.modified.is_empty() {
            "Not specified".to_string()
        } else {
            facts.modified.clone()
        };
        rows = rows.child(field_row("Modified:", &modified, p, 108.0));

        let count = facts.meta.len();
        let meta_heading = if count == 1 {
            "Meta (1 tag)".to_string()
        } else {
            format!("Meta ({count} tags)")
        };
        let header = rect()
            .width(Size::fill())
            .height(Size::px(24.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .border(
                Border::new()
                    .width(side_bottom())
                    .alignment(BorderAlignment::Inner)
                    .fill(p.border),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .height(Size::fill())
                    .padding(Gaps::new(0.0, 0.0, 0.0, 4.0))
                    .main_align(Alignment::Center)
                    .border(
                        Border::new()
                            .width(side_right())
                            .alignment(BorderAlignment::Inner)
                            .fill(p.header),
                    )
                    .child(label().text("Name").font_size(FONT).color(p.dim)),
            )
            .child(
                rect()
                    .width(Size::flex(3.15))
                    .height(Size::fill())
                    .padding(Gaps::new(0.0, 0.0, 0.0, 4.0))
                    .main_align(Alignment::Center)
                    .child(label().text("Content").font_size(FONT).color(p.dim)),
            );
        let meta_rows: Vec<Element> = facts
            .meta
            .iter()
            .map(|(name, content)| {
                rect()
                    .width(Size::fill())
                    .height(Size::px(24.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .padding(Gaps::new(0.0, 0.0, 0.0, 3.0))
                            .child(
                                label()
                                    .text(name.clone())
                                    .font_size(FONT)
                                    .color(p.text)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            ),
                    )
                    .child(
                        rect()
                            .width(Size::flex(3.15))
                            .padding(Gaps::new(0.0, 0.0, 0.0, 3.0))
                            .child(
                                label()
                                    .text(content.clone())
                                    .font_size(FONT)
                                    .color(p.text)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            ),
                    )
                    .into_element()
            })
            .collect();
        let meta = rect()
            .width(Size::fill())
            .height(Size::flex(1.0))
            .padding(Gaps::new(4.0, 13.0, 0.0, 13.0))
            .opacity(if count == 0 { 0.0 } else { 1.0 })
            .child(
                rect().height(Size::px(26.0)).main_align(Alignment::Center).child(
                    label()
                        .text(meta_heading)
                        .font_size(FONT)
                        .font_weight(FontWeight::BOLD)
                        .color(p.text),
                ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .margin(Gaps::new(0.0, 13.0, 0.0, 4.0))
                    .background(p.view)
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(p.border),
                    )
                    .child(header)
                    .child(
                        ScrollView::new()
                            .width(Size::fill())
                            .height(Size::fill())
                            .children(meta_rows),
                    ),
            );
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .content(Content::Flex)
            .child(rows)
            .child(meta)
            .into_element()
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Media

#[derive(Clone, PartialEq)]
struct MediaTab {
    media: Vec<MediaItem>,
    page_url: String,
}

/// The column picker's columns after Address (Type is shown by default; the others are hidden).
const MEDIA_COLUMNS: [&str; 4] = ["Type", "Size", "Alternate Text", "Count"];

impl Component for MediaTab {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let core = use_core();
        let mut selection = use_state(|| BTreeSet::from([0usize]));
        let mut columns = use_state(|| [true, false, false, false]);
        let mut picker_open = use_state(|| false);
        let mut anchor = use_state(|| 0usize);
        // Press events carry no modifiers, so the tab follows Ctrl and Shift itself (multi-select, as the fork's tree).
        let mut held = use_state(|| (false, false));
        let preview = use_state(|| None::<(String, Result<Fetched, String>)>);
        let media = self.media.clone();
        let selected: Vec<usize> = selection
            .read()
            .iter()
            .copied()
            .filter(|index| *index < media.len())
            .collect();
        let single = (selected.len() == 1).then(|| media[selected[0]].clone());

        // Fetch the selected item for its preview, type and size.
        let wanted = single.as_ref().map(|item| item.url.clone());
        let have = preview.read().as_ref().map(|(url, _)| url.clone());
        if let Some(url) = wanted.clone()
            && have.as_deref() != Some(url.as_str())
        {
            let mut preview_state = preview;
            preview_state.set(Some((url.clone(), Err(String::new()))));
            let (tx, rx) = async_channel::unbounded();
            let fetch_url = url.clone();
            std::thread::spawn(move || {
                let _ = tx.try_send(zendia_site_security::fetch::fetch(&fetch_url, 32 << 20));
            });
            spawn(async move {
                if let Ok(answer) = rx.recv().await {
                    let current = preview_state.peek().as_ref().map(|(url, _)| url.clone());
                    if current.as_deref() == Some(url.as_str()) {
                        preview_state.set(Some((url, answer)));
                    }
                }
            });
        }

        let shown_columns = *columns.read();
        let flexes = [2.0f32, 2.0, 4.0, 1.0];
        let header_cell = |text: &'static str, flex: f32, last: bool| {
            let mut cell = rect()
                .width(Size::flex(flex))
                .height(Size::fill())
                .padding(Gaps::new(0.0, 0.0, 0.0, 4.0))
                .main_align(Alignment::Center);
            if !last {
                cell = cell.border(
                    Border::new()
                        .width(side_right())
                        .alignment(BorderAlignment::Inner)
                        .fill(p.header),
                );
            }
            cell.child(label().text(text).font_size(FONT).color(p.dim))
                .into_element()
        };
        let mut header = rect()
            .width(Size::fill())
            .height(Size::px(24.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .border(
                Border::new()
                    .width(side_bottom())
                    .alignment(BorderAlignment::Inner)
                    .fill(p.border),
            )
            .child(header_cell("Address", 10.0, !shown_columns.iter().any(|shown| *shown)));
        let last_shown = shown_columns.iter().rposition(|shown| *shown);
        for (index, name) in MEDIA_COLUMNS.iter().enumerate() {
            if shown_columns[index] {
                header = header.child(header_cell(name, flexes[index], false && Some(index) == last_shown));
            }
        }
        header = header.child(
            rect()
                .width(Size::px(16.0))
                .height(Size::fill())
                .center()
                .cursor(CursorIcon::Pointer)
                .on_press(move |_| {
                    let open = *picker_open.read();
                    picker_open.set(!open);
                })
                .child(label().text("⊞").font_size(11.0).color(p.dim)),
        );

        let rows: Vec<Element> = media
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let is_selected = selected.contains(&index);
                let color = if is_selected { p.selected_text } else { p.text };
                let cell = |text: String, flex: f32| {
                    rect()
                        .width(Size::flex(flex))
                        .padding(Gaps::new(0.0, 4.0, 0.0, 4.0))
                        .child(
                            label()
                                .text(text)
                                .font_size(FONT)
                                .color(color)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .into_element()
                };
                let mut row = rect()
                    .width(Size::fill())
                    .height(Size::px(24.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .background(if is_selected { p.border } else { Color::TRANSPARENT })
                    .on_press(move |_| {
                        let (ctrl, shift) = *held.peek();
                        let mut next = selection.peek().clone();
                        if ctrl {
                            if !next.remove(&index) {
                                next.insert(index);
                            }
                        } else if shift {
                            let from = *anchor.peek();
                            next = (from.min(index)..=from.max(index)).collect();
                        } else {
                            next = BTreeSet::from([index]);
                        }
                        if !shift {
                            anchor.set(index);
                        }
                        selection.set(next);
                    })
                    .child(cell(item.url.clone(), 10.0));
                let values = [
                    item.type_label().to_string(),
                    item.size_label(),
                    item.alt_label(),
                    item.count.to_string(),
                ];
                for (column, value) in values.into_iter().enumerate() {
                    if shown_columns[column] {
                        row = row.child(cell(value, flexes[column]));
                    }
                }
                row.child(rect().width(Size::px(16.0))).into_element()
            })
            .collect();

        let tree_height = if single.is_some() {
            Size::px(134.0)
        } else {
            Size::flex(1.0)
        };
        let mut picker_menu = rect();
        if *picker_open.read() {
            let mut menu = rect()
                .position(Position::new_absolute().right(0.0).top(24.0))
                .layer(Layer::Relative(10))
                .padding(Gaps::new(4.0, 0.0, 4.0, 0.0))
                .background(p.window)
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(p.button_border),
                )
                .shadow(Shadow::new().y(2.0).blur(8.0).color(Color::from_af32rgb(0.4, 0, 0, 0)));
            for (index, name) in MEDIA_COLUMNS.iter().enumerate() {
                let checked = shown_columns[index];
                menu = menu.child(
                    rect()
                        .width(Size::px(170.0))
                        .height(Size::px(25.0))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::Center)
                        .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |_| {
                            let mut next = *columns.peek();
                            next[index] = !next[index];
                            columns.set(next);
                            picker_open.set(false);
                        })
                        .child(
                            rect().width(Size::px(20.0)).child(
                                label()
                                    .text(if checked { "✓" } else { "" })
                                    .font_size(FONT)
                                    .color(p.text),
                            ),
                        )
                        .child(label().text(*name).font_size(FONT).color(p.text)),
                );
            }
            picker_menu = menu;
        }

        let tree = rect()
            .width(Size::fill())
            .height(tree_height)
            .background(p.view)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(p.border),
            )
            .child(header)
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::fill())
                    .children(rows),
            )
            .child(picker_menu);

        let select_all_count = media.len();
        let select_all = move || selection.set((0..select_all_count).collect());
        let save_media = media.clone();
        let save_selected = selected.clone();
        let save_core = core.clone();
        let referrer = self.page_url.clone();
        let save_as = move || save_items(&save_core, &save_media, &save_selected, &referrer);
        let buttons = rect()
            .width(Size::fill())
            .padding(Gaps::new(8.0, 0.0, 8.0, 0.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .main_align(Alignment::End)
            .spacing(10.0)
            .child(push_button("Select All", Some('e'), true, p, select_all))
            .child(push_button("Save As…", Some('A'), !selected.is_empty(), p, save_as));

        let mut content = rect()
            .width(Size::fill())
            .height(Size::fill())
            .padding(Gaps::new(12.0, 23.0, 0.0, 17.0))
            .content(Content::Flex)
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                held.set((
                    e.modifiers.contains(Modifiers::CONTROL),
                    e.modifiers.contains(Modifiers::SHIFT),
                ));
            })
            .on_global_key_up(move |e: Event<KeyboardEventData>| {
                let released_ctrl = matches!(e.key, Key::Named(NamedKey::Control));
                let released_shift = matches!(e.key, Key::Named(NamedKey::Shift));
                let (ctrl, shift) = *held.peek();
                held.set((ctrl && !released_ctrl, shift && !released_shift));
            })
            .child(tree);
        if let Some(item) = single {
            let fetched = preview
                .read()
                .as_ref()
                .and_then(|(url, answer)| (url == &item.url).then(|| answer.as_ref().ok().cloned()).flatten());
            // Firefox reads type and size from its cache, which never holds `data:` URLs.
            let cached = (!item.url.starts_with("data:")).then_some(fetched.as_ref()).flatten();
            let fetched_mime = cached.and_then(|fetched| fetched.content_type.clone());
            let size = match cached {
                Some(fetched) => facts::general_size(fetched.bytes.len() as u64),
                None if item.size > 0 => facts::general_size(item.size),
                None => "Unknown (not cached)".to_string(),
            };
            let header_size = fetched.as_ref().and_then(|fetched| facts::image_size(&fetched.bytes));
            let dimensions = match (item.dimensions(), header_size) {
                (known, _) if !known.is_empty() => known,
                (_, Some((w, h))) if item.previews_as_image(None) => {
                    format!(
                        "{}px × {}px",
                        facts::format_number(w as f64),
                        facts::format_number(h as f64)
                    )
                }
                _ => String::new(),
            };
            let natural = Some((item.natural_width, item.natural_height))
                .filter(|(w, h)| *w > 0 && *h > 0)
                .or(header_size);
            // The label column is as wide as its longest label, as the fork's grid.
            let name_width = if item.image_text.is_empty() { 94.0 } else { 116.0 };
            let mut details = rect().width(Size::fill()).padding(Gaps::new(10.0, 0.0, 0.0, 0.0));
            details = details
                .child(field_row("Location:", &item.url, p, name_width))
                .child(field_row(
                    "Type:",
                    &facts::media_type_line(&item, fetched_mime.as_deref()),
                    p,
                    94.0,
                ))
                .child(field_row("Size:", &size, p, name_width))
                .child(field_row("Dimensions:", &dimensions, p, name_width));
            if !item.image_text.is_empty() {
                details = details.child(field_row("Associated Text:", &item.image_text, p, name_width));
            }
            let mime = Some(item.mime.clone())
                .filter(|mime| !mime.is_empty())
                .or(fetched_mime.clone());
            let preview_body: Element = match fetched {
                Some(fetched) if item.previews_as_image(mime.as_deref()) && !fetched.bytes.is_empty() => {
                    if mime.as_deref() == Some("image/svg+xml") {
                        SvgViewer::new((item.url.clone(), Bytes::from(fetched.bytes)))
                            .width(Size::fill())
                            .height(Size::fill())
                            .into_element()
                    } else {
                        // Shown at its own size, scaled down to fit the 642×130 box, never up.
                        let (w, h) = natural
                            .map(|natural| facts::preview_size(natural, (642.0, 130.0)))
                            .unwrap_or((642.0, 130.0));
                        ImageViewer::new((item.url.clone(), Bytes::from(fetched.bytes)))
                            .width(Size::px(w))
                            .height(Size::px(h))
                            .aspect_ratio(AspectRatio::Min)
                            .image_cover(ImageCover::Center)
                            .into_element()
                    }
                }
                _ => label().text("🖼").font_size(14.0).color(p.dim).into_element(),
            };
            content = content
                .child(details)
                .child(rect().height(Size::flex(1.0)))
                .child(buttons)
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::px(138.0))
                        .background(p.view)
                        .border(
                            Border::new()
                                .width(1.0)
                                .alignment(BorderAlignment::Inner)
                                .fill(p.button_border),
                        )
                        .padding(Gaps::new(4.0, 4.0, 4.0, 4.0))
                        .cross_align(Alignment::Center)
                        .child(preview_body),
                );
        } else {
            content = content.child(buttons);
        }
        content.into_element()
    }
}

/// "Save As…": one item asks where to save it; several ask for a folder ("Select a Folder to Save the Images").
fn save_items(core: &CoreView, media: &[MediaItem], selected: &[usize], referrer: &str) {
    let items: Vec<&MediaItem> = selected.iter().filter_map(|index| media.get(*index)).collect();
    match items.as_slice() {
        [] => {}
        [item] => {
            core.invoke_or_log(Command::DownloadAddFromPage {
                tab_id: None,
                url: item.url.clone(),
                referrer: Some(referrer.to_string()),
                suggested_filename: None,
                cookie_header: None,
                user_agent: None,
                is_private: core.model().peek().is_private_window(),
                save_as: true,
            });
        }
        many => {
            let Some(folder) = rfd::FileDialog::new()
                .set_title("Select a Folder to Save the Images")
                .pick_folder()
            else {
                return;
            };
            for item in many {
                core.invoke_or_log(Command::DownloadAdd {
                    url: item.url.clone(),
                    folder: Some(folder.display().to_string()),
                    filename: None,
                    start: true,
                });
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Permissions

#[derive(Clone, PartialEq)]
struct PermissionsTab {
    url: String,
}

fn checkbox(checked: bool, enabled: bool, p: Palette) -> Element {
    rect()
        .width(Size::px(16.0))
        .height(Size::px(16.0))
        .corner_radius(CornerRadius::new_all(3.0))
        .background(if checked { p.check_bg } else { p.radio_off })
        .border(if checked {
            Border::new()
        } else {
            Border::new()
                .width(1.0)
                .alignment(BorderAlignment::Inner)
                .fill(p.radio_ring)
        })
        .opacity(if enabled { 1.0 } else { 0.5 })
        .center()
        .child(
            label()
                .text(if checked { "✓" } else { "" })
                .font_size(12.0)
                .font_weight(FontWeight::BOLD)
                .color(p.check_mark),
        )
        .into_element()
}

fn radio(selected: bool, enabled: bool, p: Palette) -> Element {
    let base = rect()
        .width(Size::px(16.0))
        .height(Size::px(16.0))
        .corner_radius(CornerRadius::new_all(8.0));
    match (selected, enabled) {
        (true, false) => base
            .border(
                Border::new()
                    .width(3.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(p.radio_ring),
            )
            .background(p.border)
            .into_element(),
        (true, true) => base
            .background(p.check_bg)
            .center()
            .child(
                rect()
                    .width(Size::px(6.0))
                    .height(Size::px(6.0))
                    .corner_radius(CornerRadius::new_all(3.0))
                    .background(p.check_mark),
            )
            .into_element(),
        (false, _) if p.radio_off == p.view => base
            .background(p.radio_off)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(p.radio_ring),
            )
            .opacity(if enabled { 1.0 } else { 0.6 })
            .into_element(),
        (false, _) => base.background(p.radio_off).into_element(),
    }
}

impl Component for PermissionsTab {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let core = use_core();
        // Rows whose "Use Default" the user unticked without picking a state yet.
        let unlocked = use_state(BTreeSet::<&'static str>::new);
        let origin = origin_for_url(&self.url);
        let model = core.model().read();
        let info = model.site_info.get(&origin).cloned();
        drop(model);
        let display_origin = origin.trim_end_matches('/').to_string();

        let rows: Vec<Element> = SitePermissionKind::ALL
            .iter()
            .copied()
            .filter(|kind| *kind != SitePermissionKind::OpenProtocolHandler)
            .enumerate()
            .map(|(index, kind)| {
                let stored = info.as_ref().and_then(|info| {
                    info.permissions
                        .iter()
                        .find(|perm| perm.kind == kind)
                        .map(|perm| perm.state)
                });
                let default = kind.default_state();
                let uses_default =
                    stored.is_none_or(|state| state == default) && !unlocked.read().contains(kind.as_str());
                let current = stored.unwrap_or(default);
                // "Set cookies" selects nothing while it uses the default (Firefox cannot say every cookie is allowed).
                let selected = if kind == SitePermissionKind::Cookies && uses_default {
                    None
                } else {
                    Some(current)
                };
                let set_core = core.clone();
                let set_origin = origin.clone();
                let set = move |state: PermissionState| {
                    // Setting the default removes the site's own decision, as `SitePermissions.setForPrincipal`.
                    let state = if state == kind.default_state() {
                        PermissionState::Prompt
                    } else {
                        state
                    };
                    set_core.invoke_or_log(Command::SitePermissionSet {
                        origin: Some(set_origin.clone()),
                        permission: kind,
                        state,
                    });
                };
                let toggle_set = set.clone();
                let mut unlocked_state = unlocked;
                let checkbox_row = rect()
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .spacing(6.0)
                    .cursor(CursorIcon::Pointer)
                    .a11y_role(AccessibilityRole::CheckBox)
                    .a11y_alt("Use Default")
                    .on_press(move |_| {
                        let mut next = unlocked_state.peek().clone();
                        if uses_default {
                            next.insert(kind.as_str());
                        } else {
                            next.remove(kind.as_str());
                            toggle_set(PermissionState::Prompt);
                        }
                        unlocked_state.set(next);
                    })
                    .child(checkbox(uses_default, true, p))
                    .child(label().text("Use Default").font_size(FONT).color(p.text));
                let mut radios = rect()
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .spacing(10.0)
                    .cross_align(Alignment::Center);
                for state in kind.page_info_states() {
                    let state = *state;
                    let set = set.clone();
                    let enabled = !uses_default;
                    let mut unlocked_state = unlocked;
                    radios = radios.child(
                        rect()
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::Center)
                            .spacing(4.0)
                            .a11y_role(AccessibilityRole::RadioButton)
                            .a11y_alt(state.page_info_label(kind))
                            .cursor(if enabled {
                                CursorIcon::Pointer
                            } else {
                                CursorIcon::Default
                            })
                            .on_press(move |_| {
                                if !enabled {
                                    return;
                                }
                                set(state);
                                if state == kind.default_state() {
                                    let mut next = unlocked_state.peek().clone();
                                    next.remove(kind.as_str());
                                    unlocked_state.set(next);
                                }
                            })
                            .child(radio(selected == Some(state), enabled, p))
                            .child(
                                label()
                                    .text(state.page_info_label(kind))
                                    .font_size(FONT)
                                    .color(if enabled { p.text } else { p.dim }),
                            ),
                    );
                }
                let mut row = rect()
                    .width(Size::fill())
                    .padding(Gaps::new(10.0, 10.0, 10.0, 10.0))
                    .child(
                        label()
                            .text(kind.label())
                            .font_size(FONT)
                            .font_weight(FontWeight::BOLD)
                            .color(p.strong),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(8.0, 0.0, 0.0, 0.0))
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::Center)
                            .child(checkbox_row)
                            .child(rect().width(Size::flex(1.0)))
                            .child(radios),
                    );
                if index > 0 {
                    row = row.border(
                        Border::new()
                            .width(side_top())
                            .alignment(BorderAlignment::Inner)
                            .fill(p.separator),
                    );
                }
                row.into_element()
            })
            .collect();

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .padding(Gaps::new(10.0, 26.0, 0.0, 17.0))
            .child(
                rect()
                    .height(Size::px(22.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .spacing(12.0)
                    .padding(Gaps::new(0.0, 0.0, 0.0, -4.0))
                    .child(label().text("Permissions for:").font_size(FONT).color(p.text))
                    .child(
                        label()
                            .text(display_origin)
                            .font_size(FONT)
                            .font_weight(FontWeight::BOLD)
                            .color(p.text),
                    ),
            )
            .child(rect().height(Size::px(8.0)))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .corner_radius(CornerRadius::new_all(3.0))
                    .background(p.view)
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(p.border),
                    )
                    .overflow(Overflow::Clip)
                    .child(
                        ScrollView::new()
                            .width(Size::fill())
                            .height(Size::fill())
                            .children(rows),
                    ),
            )
            .into_element()
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Security

#[derive(Clone)]
struct SecurityTab {
    url: String,
    adapter: Option<Arc<HubTabAdapter>>,
    usage: State<Option<SiteDataUsage>>,
    tls: State<Option<Arc<Result<TlsDetails, String>>>>,
    today_start: u64,
}

impl PartialEq for SecurityTab {
    fn eq(&self, other: &Self) -> bool {
        self.url == other.url
            && same_adapter(&self.adapter, &other.adapter)
            && self.usage == other.usage
            && self.tls == other.tls
            && self.today_start == other.today_start
    }
}

fn heading(text: &str, p: Palette) -> Element {
    rect()
        .height(Size::px(22.0))
        .main_align(Alignment::End)
        .child(
            label()
                .text(text.to_string())
                .font_size(FONT)
                .font_weight(FontWeight::BOLD)
                .color(p.text),
        )
        .into_element()
}

/// The Privacy & History table's widths: the answer column fits its longest answer (at least the fork's 67 px),
/// the button column its widest button, and the question column wraps in what is left.
fn privacy_columns(answers: &[&str]) -> (f32, f32) {
    const TABLE: f32 = 654.0;
    const BUTTONS: f32 = 183.0;
    let longest = answers.iter().map(|answer| answer.chars().count()).max().unwrap_or(0) as f32;
    let answer = (longest * 6.6 + 10.0).max(67.0);
    (TABLE - BUTTONS - answer, answer)
}

fn question_row(question: &str, answer: &str, button: Option<Element>, columns: (f32, f32), p: Palette) -> Element {
    rect()
        .width(Size::fill())
        .min_height(Size::px(if button.is_some() { 33.0 } else { 26.0 }))
        .direction(Direction::Horizontal)
        .cross_align(Alignment::Center)
        .child(
            paragraph()
                .width(Size::px(columns.0 - 8.0))
                .font_size(FONT)
                .color(p.text)
                .span(Span::new(question.to_string())),
        )
        .child(rect().width(Size::px(8.0)))
        .child(
            rect().width(Size::px(columns.1)).child(
                label()
                    .text(answer.to_string())
                    .font_size(FONT)
                    .color(p.text)
                    .max_lines(1),
            ),
        )
        .child(
            rect()
                .width(Size::px(183.0))
                .direction(Direction::Horizontal)
                .main_align(Alignment::End)
                .maybe_child(button),
        )
        .into_element()
}

impl Component for SecurityTab {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let core = use_core();
        let confirm = use_state(|| None::<String>);
        let host = facts::display_host(&self.url);
        let https = self.url.to_ascii_lowercase().starts_with("https://");
        let web = https || self.url.to_ascii_lowercase().starts_with("http://");
        let tls = self.tls.read().clone();
        let details = tls.as_ref().and_then(|answer| answer.as_ref().as_ref().ok().cloned());
        let has_cert = details.as_ref().is_some_and(|details| !details.chain.is_empty());

        let verifier = match details.as_ref() {
            Some(details) if details.verified => details.verifier().unwrap_or_else(|| "Not specified".to_string()),
            _ if https && tls.is_none() => String::new(),
            _ => "Not specified".to_string(),
        };
        let cert_core = core.clone();
        let cert_details = details.clone();
        let cert_host = host.clone();
        let view_certificate = has_cert.then(|| {
            push_button("View Certificate", Some('V'), true, p, move || {
                if let Some(details) = &cert_details {
                    open_in_browser(&cert_core, certificate_page(&cert_host, details));
                }
            })
        });
        let identity = rect()
            .width(Size::fill())
            .child(heading("Website Identity", p))
            .child(field_row("Website:", &host, p, 87.0))
            .child(field_row(
                "Owner:",
                "This website does not supply ownership information.",
                p,
                87.0,
            ))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(33.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .child(field_row("Verified by:", &verifier, p, 87.0)),
                    )
                    .maybe_child(view_certificate),
            );

        // Privacy & History.
        let model = core.model().read();
        let visits: u64 = model
            .history
            .iter()
            .filter(|entry| facts::display_host(&entry.url) == host)
            .map(|entry| {
                if self.today_start > 0 && entry.visited_at_unix < self.today_start {
                    u64::from(entry.visit_count)
                } else {
                    u64::from(entry.visit_count.saturating_sub(1))
                }
            })
            .sum();
        drop(model);
        let usage = self.usage.read().clone();
        let mut confirm_state = confirm;
        let clear_usage = usage.clone();
        let clear_button = push_button(
            "Clear Cookies and Site Data",
            Some('C'),
            usage.as_ref().is_some_and(SiteDataUsage::has_data),
            p,
            move || {
                if let Some(usage) = &clear_usage {
                    confirm_state.set(Some(usage.base_domain.clone()));
                }
            },
        );
        // The port has no password manager yet (`passwords.open` has no command), so nothing is saved and the
        // button has nowhere to go.
        let passwords_button = push_button("View Saved Passwords", Some('w'), true, p, || {
            eprintln!("zendia: Page Info: View Saved Passwords needs a password manager, which the port does not have");
        });
        let visits_answer = facts::visits_text(visits);
        let data_answer = usage.as_ref().map(facts::site_data_text).unwrap_or_default();
        let columns = privacy_columns(&[&visits_answer, if web { &data_answer } else { "" }, "No"]);
        let mut privacy = rect()
            .width(Size::fill())
            .padding(Gaps::new(8.0, 0.0, 0.0, 0.0))
            .child(heading("Privacy & History", p))
            .child(question_row(
                "Have I visited this website prior to today?",
                &visits_answer,
                None,
                columns,
                p,
            ));
        if web {
            privacy = privacy.child(question_row(
                "Is this website storing information on my computer?",
                &data_answer,
                Some(clear_button),
                columns,
                p,
            ));
        }
        privacy = privacy.child(question_row(
            "Have I saved any passwords for this website?",
            "No",
            Some(passwords_button),
            columns,
            p,
        ));

        let technical = facts::technical_details(
            https,
            Some(host.as_str()).filter(|host| !host.is_empty()),
            tls.as_deref(),
        );
        let mut technical_box = rect()
            .width(Size::fill())
            .padding(Gaps::new(8.0, 0.0, 0.0, 0.0))
            .spacing(5.0)
            .child(heading("Technical Details", p));
        if let Some(technical) = technical {
            technical_box = technical_box
                .child(label().text(technical.heading).font_size(FONT).color(p.text))
                .child(
                    paragraph()
                        .width(Size::fill())
                        .font_size(FONT)
                        .color(p.text)
                        .span(Span::new(technical.line1)),
                )
                .child(
                    paragraph()
                        .width(Size::fill())
                        .font_size(FONT)
                        .color(p.text)
                        .span(Span::new(technical.line2)),
                );
            if let Some(line) = technical.transparency {
                technical_box = technical_box.child(label().text(line).font_size(FONT).color(p.text));
            }
        }

        let prompt = confirm.read().clone().map(|base_domain| {
            let remove_core = core.clone();
            let adapter = self.adapter.clone();
            let url = self.url.clone();
            let usage_state = self.usage;
            let remove_domain = base_domain.clone();
            ClearSiteDataPrompt {
                base_domain,
                on_remove: EventHandler::new(move |_| {
                    let mut confirm = confirm;
                    confirm.set(None);
                    remove_core.invoke_or_log(Command::SiteClearDataConfirm {
                        base_domain: remove_domain.clone(),
                    });
                    reload_site_data(adapter.clone(), url.clone(), usage_state);
                }),
                on_cancel: EventHandler::new(move |_| {
                    let mut confirm = confirm;
                    confirm.set(None);
                }),
            }
            .into_element()
        });

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .padding(Gaps::new(8.0, 23.0, 0.0, 13.0))
            .child(identity)
            .child(privacy)
            .child(technical_box)
            .maybe_child(prompt)
            .into_element()
    }
}

/// "View Certificate": the chain as a page, in place of Firefox's `about:certificate`.
fn certificate_page(host: &str, details: &TlsDetails) -> String {
    fn escape(text: &str) -> String {
        text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    }
    fn unix_to_utc(seconds: i64) -> String {
        let days = seconds.div_euclid(86_400);
        let secs = seconds.rem_euclid(86_400);
        // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        format!(
            "{}, {} {} {} {:02}:{:02}:{:02} GMT",
            ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize],
            day,
            MONTHS[(month - 1) as usize],
            year,
            secs / 3600,
            secs % 3600 / 60,
            secs % 60
        )
    }
    let mut body = String::new();
    for cert in &details.chain {
        let name = cert
            .subject_common_name()
            .or(cert.subject_organization())
            .unwrap_or("Certificate");
        body.push_str(&format!("<h2>{}</h2><table>", escape(name)));
        let mut section = |title: &str, rows: Vec<(String, String)>| {
            body.push_str(&format!("<tr><th colspan=2>{}</th></tr>", escape(title)));
            for (key, value) in rows {
                body.push_str(&format!(
                    "<tr><td>{}</td><td>{}</td></tr>",
                    escape(&key),
                    escape(&value)
                ));
            }
        };
        section("Subject Name", cert.subject.clone());
        section("Issuer Name", cert.issuer.clone());
        section(
            "Validity",
            vec![
                ("Not Before".into(), unix_to_utc(cert.not_before_unix)),
                ("Not After".into(), unix_to_utc(cert.not_after_unix)),
            ],
        );
        if !cert.subject_alt_names.is_empty() {
            section(
                "Subject Alt Names",
                cert.subject_alt_names
                    .iter()
                    .map(|name| {
                        name.split_once(": ")
                            .map_or((String::new(), name.clone()), |(k, v)| (k.into(), v.into()))
                    })
                    .collect(),
            );
        }
        section(
            "Public Key Info",
            vec![
                ("Algorithm".into(), cert.public_key_algorithm.clone()),
                ("Key Size".into(), cert.public_key_bits.to_string()),
            ],
        );
        section(
            "Miscellaneous",
            vec![
                ("Serial Number".into(), cert.serial_number.clone()),
                ("Signature Algorithm".into(), cert.signature_algorithm.clone()),
                ("Version".into(), cert.version.to_string()),
            ],
        );
        section(
            "Fingerprints",
            vec![
                ("SHA-256".into(), cert.sha256_fingerprint.clone()),
                ("SHA-1".into(), cert.sha1_fingerprint.clone()),
            ],
        );
        body.push_str("</table>");
    }
    let html = format!(
        "<!doctype html><meta charset=utf-8><title>Certificate for {host}</title><style>body{{font:14px sans-serif;\
         margin:2em auto;max-width:900px;color-scheme:light dark}}h1{{font-size:22px}}table{{border-collapse:collapse;\
         width:100%;margin-bottom:1.5em}}th{{text-align:left;padding:10px 0 4px;font-size:15px}}td{{padding:3px 12px 3px 0;\
         vertical-align:top;word-break:break-all}}td:first-child{{width:180px;opacity:.7;word-break:normal}}</style>\
         <h1>Certificate</h1>{body}",
        host = escape(host),
    );
    let mut encoded = String::from("data:text/html;charset=utf-8,");
    for byte in html.bytes() {
        if byte.is_ascii_alphanumeric() || b" -_.!~*'()<>=/:;,".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded.replace(' ', "%20")
}
