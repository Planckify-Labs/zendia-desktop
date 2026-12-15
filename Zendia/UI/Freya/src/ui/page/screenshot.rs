/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The screenshot tool the site panel's Screenshot button and Ctrl+Shift+S start: the old fork's Firefox Screenshots,
//! drawn natively over the page in liquid glass (LiquidGlassEverywhere.md). Select (the page dims, the element under
//! the pointer is highlighted, a glass card says what to do and "Save visible" / "Save full page" float at the top
//! right), drag or click to pick a region (its box, eight handles, its size in a glass chip, then ✕ / Copy / Download
//! in a glass bar under it), or a preview of a visible or full-page shot: the page frosts over behind a glass sheet,
//! the shot sits on it with rounded corners, and Retry, ✕, Copy and Download head it. Escape cancels at any step.
//! Captures come from the Hub (`zendia_take_screenshot`), as bitmaps.

use crate::hub_adapter::HubTabAdapter;
use crate::ui::core_view::use_core;
use crate::ui::kit::focus_trap::focus_ring_border;
use crate::ui::kit::{Icon, IconSize, KitTooltip, Spinner, surface_glass, use_interactive_feedback, use_liquid_press};
use crate::ui::liquid_glass::{Corners, GlassTune};
use crate::ui::page::surface_store::use_page_surfaces;
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ThemeRole, use_theme};
use freya::animation::*;
use freya::prelude::*;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::TabId;

/// A rectangle in the page's CSS pixels: `[x, y, width, height]`.
type ShotRect = [f32; 4];

#[derive(Clone, Debug, PartialEq)]
enum ShotStage {
    Select,
    /// Dragging out a new region from `from`.
    Dragging {
        from: (f32, f32),
        to: (f32, f32),
    },
    Region {
        rect: ShotRect,
    },
    /// Waiting for the Hub's capture, then doing `then` with it.
    Capturing {
        request: u64,
        then: AfterCapture,
    },
    Preview {
        png: Bytes,
        rgba: Arc<(u32, u32, Vec<u8>)>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum AfterCapture {
    Preview,
    Copy(ShotRect),
    Download(ShotRect),
}

/// How a pointer drag on a region changes it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum RegionDrag {
    Move {
        origin: ShotRect,
        from: (f32, f32),
    },
    /// `handle` 0..8 clockwise from the top left corner.
    Resize {
        origin: ShotRect,
        handle: usize,
        from: (f32, f32),
    },
}

#[derive(Clone, Debug, PartialEq)]
struct ShotSession {
    tab_id: TabId,
    view_id: u64,
    title: String,
    url: String,
    stage: ShotStage,
}

/// The window's screenshot tool: which page it runs on and where it is.
#[derive(Clone)]
pub struct ScreenshotTool {
    session: State<Option<ShotSession>>,
    hover: State<Option<ShotRect>>,
    /// Playing its way out: the session stays until the motion ends (see `ScreenshotOverlay`).
    closing: State<bool>,
    adapter: Option<Arc<HubTabAdapter>>,
}

impl PartialEq for ScreenshotTool {
    fn eq(&self, other: &Self) -> bool {
        self.session == other.session
            && self.hover == other.hover
            && self.closing == other.closing
            && match (&self.adapter, &other.adapter) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

impl ScreenshotTool {
    /// Starts the tool on `tab_id`'s page (`ViewRequest::ScreenshotOpen`).
    pub fn open(&self, tab_id: TabId, view_id: u64, title: String, url: String) {
        let mut session = self.session;
        let mut hover = self.hover;
        let mut closing = self.closing;
        hover.set(None);
        closing.set_if_modified(false);
        session.set(Some(ShotSession {
            tab_id,
            view_id,
            title,
            url,
            stage: ShotStage::Select,
        }));
    }

    pub fn close(&self) {
        let mut session = self.session;
        session.set_if_modified(None);
    }

    pub fn is_open(&self) -> bool {
        self.session.peek().is_some()
    }
}

pub fn use_provide_screenshot_tool(adapter: Option<Arc<HubTabAdapter>>) -> ScreenshotTool {
    let session = use_state(|| None);
    let hover = use_state(|| None);
    let closing = use_state(|| false);
    use_provide_context(|| ScreenshotTool {
        session,
        hover,
        closing,
        adapter,
    })
}

pub fn use_screenshot_tool() -> ScreenshotTool {
    use_consume::<ScreenshotTool>()
}

/// Encodes RGBA pixels as PNG.
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }
    Some(out)
}

/// Cuts `rect` (CSS pixels of a `css_width`-wide page) out of a capture.
fn crop(capture: &(u32, u32, Vec<u8>), rect: ShotRect, css_width: f32) -> (u32, u32, Vec<u8>) {
    let (width, height, rgba) = capture;
    let scale = if css_width > 0.0 {
        *width as f32 / css_width
    } else {
        1.0
    };
    let x0 = ((rect[0] * scale).round().max(0.0) as u32).min(*width);
    let y0 = ((rect[1] * scale).round().max(0.0) as u32).min(*height);
    let x1 = (((rect[0] + rect[2]) * scale).round().max(0.0) as u32).min(*width);
    let y1 = (((rect[1] + rect[3]) * scale).round().max(0.0) as u32).min(*height);
    let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for row in y0..y1 {
        let start = ((row * width + x0) * 4) as usize;
        out.extend_from_slice(&rgba[start..start + (w * 4) as usize]);
    }
    (w, h, out)
}

/// Puts an image on the clipboard. The clipboard object stays alive so X11 keeps serving it.
fn copy_image(width: u32, height: u32, rgba: &[u8]) -> bool {
    static CLIPBOARD: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();
    let slot = CLIPBOARD.get_or_init(|| Mutex::new(arboard::Clipboard::new().ok()));
    let mut guard = slot.lock().unwrap_or_else(|error| error.into_inner());
    guard.as_mut().is_some_and(|clipboard| {
        clipboard
            .set_image(arboard::ImageData {
                width: width as usize,
                height: height as usize,
                bytes: std::borrow::Cow::Borrowed(rgba),
            })
            .is_ok()
    })
}

/// Firefox Screenshots' file name: `Screenshot 2026-12-02 at 19-45-07 <page title>.png`, local time.
fn screenshot_file_name(title: &str) -> String {
    #[cfg(unix)]
    let stamp = {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as libc::time_t)
            .unwrap_or(0);
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: `localtime_r` fills `tm` from `now`; both live for the call.
        unsafe { libc::localtime_r(&now, &mut tm) };
        format!(
            "{:04}-{:02}-{:02} at {:02}-{:02}-{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    };
    #[cfg(windows)]
    let stamp = {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
        // SAFETY: `GetLocalTime` writes the current local time into `st`.
        unsafe { GetLocalTime(&mut st) };
        format!(
            "{:04}-{:02}-{:02} at {:02}-{:02}-{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    };
    let cleaned: String = title
        .chars()
        .map(|c| match c {
            '\\' | '/' => '_',
            c if c.is_control() || ":*?|\"<>;,+=[]".contains(c) => ' ',
            c => c,
        })
        .filter(|c| !matches!(*c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'))
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned = cleaned.trim_matches('.').trim();
    let mut name = format!("Screenshot {stamp}");
    if !cleaned.is_empty() {
        name.push(' ');
        name.push_str(cleaned);
    }
    if name.len() > 240 {
        let mut cut = 240;
        while !name.is_char_boundary(cut) {
            cut -= 1;
        }
        name.truncate(cut);
        name.push_str("[...]");
    }
    format!("{name}.png")
}

/// The eight resize handles' centres for `rect`, clockwise from the top left.
fn handles(rect: ShotRect) -> [(f32, f32); 8] {
    let [x, y, w, h] = rect;
    [
        (x, y),
        (x + w / 2.0, y),
        (x + w, y),
        (x + w, y + h / 2.0),
        (x + w, y + h),
        (x + w / 2.0, y + h),
        (x, y + h),
        (x, y + h / 2.0),
    ]
}

fn normalized(a: (f32, f32), b: (f32, f32)) -> ShotRect {
    [a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs()]
}

fn resize(origin: ShotRect, handle: usize, dx: f32, dy: f32) -> ShotRect {
    let [x, y, w, h] = origin;
    let (mut left, mut top, mut right, mut bottom) = (x, y, x + w, y + h);
    if matches!(handle, 0 | 6 | 7) {
        left += dx;
    }
    if matches!(handle, 2..=4) {
        right += dx;
    }
    if matches!(handle, 0..=2) {
        top += dy;
    }
    if matches!(handle, 4..=6) {
        bottom += dy;
    }
    normalized((left, top), (right, bottom))
}

/// Window-root overlay that draws the tool over its page.
#[derive(Clone, PartialEq)]
pub struct ScreenshotOverlay;

impl Component for ScreenshotOverlay {
    fn render(&self) -> impl IntoElement {
        let tool = use_screenshot_tool();
        let core = use_core();
        let page_ctx = use_page_surfaces();
        let mut session = tool.session;
        let mut hover = tool.hover;
        let mut region_drag = use_state(|| None::<RegionDrag>);
        // Captures run in the overlay's scope: `spawn` would tie them to the button pressed, and the select step's
        // tiles unmount as soon as the capture starts, which cancelled the wait for the Hub (the preview never came).
        let overlay_scope = current_scope_id();
        let closing = tool.closing;

        // In and out: 0 gone, 1 shown. Glass materializes and dematerializes with it (`presence`), what isn't glass
        // fades, and the floating pieces settle from a touch smaller. Closing (Esc, Cancel, ✕, after Copy or
        // Download) keeps the session until the motion has played.
        let shown = session.read().is_some() && !*closing.read();
        let fade = use_animation_with_dependencies(&shown, |conf, shown| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *shown { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(if *shown { SHOT_IN } else { SHOT_OUT })
                .ease(Ease::Out)
                .function(crate::ui::theme::motion::ease_out_fn())
        });
        let t: f32 = fade.get().value().clamp(0.0, 1.0);
        let settle = 0.94 + 0.06 * t;

        let Some(current) = session.read().clone() else {
            return rect().into_element();
        };
        let Some(surface) = page_ctx.tracker().borrow().surface_rect(current.view_id) else {
            return rect().into_element();
        };
        let (page_w, page_h) = (surface.width, surface.height);

        let close = move || {
            let mut closing = closing;
            if *closing.peek() || session.peek().is_none() {
                return;
            }
            closing.set(true);
            spawn_in_scope(
                async move {
                    timer(SHOT_OUT + Duration::from_millis(30)).await;
                    // Reopened meanwhile: `open` cleared the flag, and the new session stays.
                    if *closing.peek() {
                        let mut session = session;
                        session.set(None);
                        closing.set(false);
                    }
                },
                overlay_scope,
            );
        };
        let toast_core = core.clone();
        let toast = move |message: &str| {
            toast_core.invoke_or_log(Command::ToastShow {
                message: message.to_string(),
                timeout_ms: None,
                action_label: None,
                action_command: None,
            });
        };

        // Starts a capture and does `then` with it when the Hub answers.
        let start_capture = {
            let adapter = tool.adapter.clone();
            let view_id = current.view_id;
            let title = current.title.clone();
            let url = current.url.clone();
            let core = core.clone();
            let toast = toast.clone();
            move |full_page: bool, then: AfterCapture| {
                let mut session = session;
                let Some(adapter) = adapter.clone() else {
                    return;
                };
                let request = adapter.request_screenshot(view_id, full_page);
                let current = session.peek().clone();
                if let Some(mut s) = current {
                    s.stage = ShotStage::Capturing { request, then };
                    session.set(Some(s));
                }
                let title = title.clone();
                let url = url.clone();
                let core = core.clone();
                let toast = toast.clone();
                spawn_in_scope(
                    async move {
                        let mut waited = Duration::ZERO;
                        let capture = loop {
                            if let Some(result) = adapter.take_screenshot_result(request) {
                                break result;
                            }
                            if waited > Duration::from_secs(20) {
                                break None;
                            }
                            timer(Duration::from_millis(16)).await;
                            waited += Duration::from_millis(16);
                        };
                        let still_ours = matches!(
                            session.peek().as_ref().map(|s| &s.stage),
                            Some(ShotStage::Capturing { request: r, .. }) if *r == request
                        );
                        if !still_ours {
                            return;
                        }
                        let Some(capture) = capture else {
                            close();
                            return;
                        };
                        match then {
                            AfterCapture::Preview => {
                                let png = encode_png(capture.0, capture.1, &capture.2).unwrap_or_default();
                                let current = session.peek().clone();
                                if let Some(mut s) = current {
                                    s.stage = ShotStage::Preview {
                                        png: Bytes::from(png),
                                        rgba: Arc::new(capture),
                                    };
                                    session.set(Some(s));
                                }
                            }
                            AfterCapture::Copy(rect) => {
                                let (w, h, rgba) = crop(&capture, rect, page_w);
                                close();
                                if copy_image(w, h, &rgba) {
                                    toast("Screenshot copied!");
                                }
                            }
                            AfterCapture::Download(rect) => {
                                let (w, h, rgba) = crop(&capture, rect, page_w);
                                close();
                                save_download(&core, &title, &url, w, h, &rgba);
                            }
                        }
                    },
                    overlay_scope,
                );
            }
        };

        let to_page = move |e: &MouseEventData| -> (f32, f32) {
            (
                (e.global_location.x as f32 - surface.x).clamp(0.0, page_w),
                (e.global_location.y as f32 - surface.y).clamp(0.0, page_h),
            )
        };

        let adapter_for_hover = tool.adapter.clone();
        let tab_id = current.tab_id;
        let on_move = move |e: Event<MouseEventData>| {
            if *closing.peek() {
                return;
            }
            let point = to_page(&e);
            let Some(s) = session.peek().clone() else {
                return;
            };
            match s.stage {
                ShotStage::Select => {
                    if let Some(adapter) = &adapter_for_hover {
                        adapter.request_element_box(tab_id, point.0, point.1);
                        let adapter = Arc::clone(adapter);
                        spawn(async move {
                            timer(Duration::from_millis(60)).await;
                            hover.set_if_modified(adapter.element_box());
                        });
                    }
                }
                ShotStage::Dragging { from, .. } => {
                    let mut next = s.clone();
                    next.stage = ShotStage::Dragging { from, to: point };
                    session.set(Some(next));
                }
                ShotStage::Region { .. } => {
                    if let Some(drag) = *region_drag.peek() {
                        let rect = match drag {
                            RegionDrag::Move { origin, from } => {
                                let x = (origin[0] + point.0 - from.0).clamp(0.0, page_w - origin[2]);
                                let y = (origin[1] + point.1 - from.1).clamp(0.0, page_h - origin[3]);
                                [x, y, origin[2], origin[3]]
                            }
                            RegionDrag::Resize { origin, handle, from } => {
                                resize(origin, handle, point.0 - from.0, point.1 - from.1)
                            }
                        };
                        let mut next = s.clone();
                        next.stage = ShotStage::Region { rect };
                        session.set(Some(next));
                    }
                }
                _ => {}
            }
        };
        let on_down = move |e: Event<MouseEventData>| {
            if e.button != Some(MouseButton::Left) || *closing.peek() {
                return;
            }
            let point = to_page(&e);
            let Some(s) = session.peek().clone() else {
                return;
            };
            match s.stage {
                ShotStage::Select => {
                    let mut next = s.clone();
                    next.stage = ShotStage::Dragging { from: point, to: point };
                    session.set(Some(next));
                }
                ShotStage::Region { rect } => {
                    let near = handles(rect)
                        .iter()
                        .position(|(hx, hy)| (hx - point.0).abs() <= 10.0 && (hy - point.1).abs() <= 10.0);
                    let inside = point.0 >= rect[0]
                        && point.0 <= rect[0] + rect[2]
                        && point.1 >= rect[1]
                        && point.1 <= rect[1] + rect[3];
                    if let Some(handle) = near {
                        region_drag.set(Some(RegionDrag::Resize {
                            origin: rect,
                            handle,
                            from: point,
                        }));
                    } else if inside {
                        region_drag.set(Some(RegionDrag::Move {
                            origin: rect,
                            from: point,
                        }));
                    } else {
                        let mut next = s.clone();
                        next.stage = ShotStage::Dragging { from: point, to: point };
                        session.set(Some(next));
                    }
                }
                _ => {}
            }
        };
        let on_up = move |_: Event<MouseEventData>| {
            region_drag.set_if_modified(None);
            if *closing.peek() {
                return;
            }
            let Some(s) = session.peek().clone() else {
                return;
            };
            if let ShotStage::Dragging { from, to } = s.stage {
                let rect = normalized(from, to);
                // A click (no real drag) takes the highlighted element, as Firefox does.
                let rect = if rect[2] < 4.0 && rect[3] < 4.0 {
                    match *hover.peek() {
                        Some(element) => element,
                        None => {
                            let mut next = s.clone();
                            next.stage = ShotStage::Select;
                            session.set(Some(next));
                            return;
                        }
                    }
                } else {
                    rect
                };
                let mut next = s.clone();
                next.stage = ShotStage::Region { rect };
                session.set(Some(next));
            }
        };

        let theme = use_theme();
        let white = Color::WHITE;
        let dim = Color::from_argb((110.0 * t).round() as u8, 0, 0, 0);
        let outline = white.with_a((204.0 * t).round() as u8);
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);

        let stage = current.stage.clone();
        let mut layer = rect()
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .position(Position::new_global().left(surface.x).top(surface.y))
            .width(Size::px(page_w))
            .height(Size::px(page_h))
            .cursor(CursorIcon::Crosshair)
            .on_mouse_move(on_move)
            .on_mouse_down(on_down)
            .on_mouse_up(on_up)
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if e.key == Key::Named(NamedKey::Escape) {
                    e.stop_propagation();
                    close();
                }
            });

        match stage {
            ShotStage::Select | ShotStage::Dragging { .. } => {
                let dragging = match stage {
                    ShotStage::Dragging { from, to } => Some(normalized(from, to)),
                    _ => None,
                };
                layer = layer.child(
                    rect()
                        .position(Position::new_absolute())
                        .width(Size::fill())
                        .height(Size::fill())
                        .background(dim),
                );
                if let Some(rect_box) = dragging.filter(|r| r[2] >= 4.0 || r[3] >= 4.0) {
                    layer = layer.child(region_box(rect_box, outline));
                } else if let Some(element) = *hover.read() {
                    // `#hover-highlight`: white 20 % fill, 2 px border at 40 %, 6 px corners.
                    layer = layer.child(
                        rect()
                            .position(Position::new_absolute().left(element[0]).top(element[1]))
                            .width(Size::px(element[2]))
                            .height(Size::px(element[3]))
                            .corner_radius(CornerRadius::new_all(6.0))
                            .background(Color::from_argb(51, 255, 255, 255))
                            .border(
                                Border::new()
                                    .width(2.0)
                                    .alignment(BorderAlignment::Inner)
                                    .fill(Color::from_argb(102, 255, 255, 255)),
                            )
                            .opacity(t)
                            .interactive(false),
                    );
                }
                if dragging.is_none() {
                    // What to do, on a glass card in the middle of the page, with Cancel under it.
                    layer = layer.child(
                        rect()
                            .position(Position::new_absolute())
                            .width(Size::fill())
                            .height(Size::fill())
                            .center()
                            .scale(settle)
                            .child(
                                surface_glass(22.0).presence(t).child(
                                    rect()
                                        .width(Size::px(320.0))
                                        .opacity(t)
                                        .padding(Gaps::new(22.0, 24.0, 18.0, 24.0))
                                        .cross_align(Alignment::center())
                                        .spacing(10.0)
                                        .cursor(CursorIcon::Default)
                                        .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                                        .child(Icon::new("screenshot").size(IconSize::Display(40)).color(text))
                                        .child(
                                            label()
                                                .text("Drag or click on the page to select a region")
                                                .width(Size::fill())
                                                .font_size(16.0)
                                                .font_weight(FontWeight::SEMI_BOLD)
                                                .line_height(1.3)
                                                .color(text)
                                                .text_align(TextAlign::Center),
                                        )
                                        .child(
                                            label()
                                                .text("Press Esc to cancel")
                                                .width(Size::fill())
                                                .font_size(12.5)
                                                .color(muted)
                                                .text_align(TextAlign::Center),
                                        )
                                        .child(rect().height(Size::px(2.0)))
                                        .child(ShotButton {
                                            icon: None,
                                            text: Some("Cancel"),
                                            tone: ShotTone::Plain,
                                            on_press: EventHandler::new(move |_| close()),
                                        }),
                                ),
                            ),
                    );
                    // "Save visible" and "Save full page", on glass at the top right.
                    let visible_capture = start_capture.clone();
                    let full_capture = start_capture.clone();
                    layer = layer.child(
                        rect()
                            .position(Position::new_absolute().right(12.0).top(12.0))
                            .scale(settle)
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .cursor(CursorIcon::Default)
                            .child(
                                surface_glass(20.0).presence(t).child(
                                    rect()
                                        .padding(Gaps::new_all(6.0))
                                        .opacity(t)
                                        .spacing(6.0)
                                        .direction(Direction::Horizontal)
                                        .child(ShotTile {
                                            icon: "capture-visible",
                                            text: "Save visible",
                                            on_press: EventHandler::new(move |_| {
                                                visible_capture(false, AfterCapture::Preview)
                                            }),
                                        })
                                        .child(ShotTile {
                                            icon: "capture-full-page",
                                            text: "Save full page",
                                            on_press: EventHandler::new(move |_| {
                                                full_capture(true, AfterCapture::Preview)
                                            }),
                                        }),
                                ),
                            ),
                    );
                }
            }
            ShotStage::Region { rect: area }
            | ShotStage::Capturing {
                then: AfterCapture::Copy(area) | AfterCapture::Download(area),
                ..
            } => {
                let [x, y, w, h] = area;
                // `.bghighlight`: the page outside the region dims.
                for piece in [
                    [0.0, 0.0, page_w, y],
                    [0.0, y + h, page_w, (page_h - y - h).max(0.0)],
                    [0.0, y, x, h],
                    [x + w, y, (page_w - x - w).max(0.0), h],
                ] {
                    layer = layer.child(
                        rect()
                            .position(Position::new_absolute().left(piece[0]).top(piece[1]))
                            .width(Size::px(piece[2]))
                            .height(Size::px(piece[3]))
                            .background(dim)
                            .interactive(false),
                    );
                }
                layer = layer.child(region_box(area, outline));
                for (hx, hy) in handles(area) {
                    layer = layer.child(
                        rect()
                            .position(Position::new_absolute().left(hx - 6.0).top(hy - 6.0))
                            .width(Size::px(12.0))
                            .height(Size::px(12.0))
                            .corner_radius(CornerRadius::new_all(999.0))
                            .background(white)
                            .border(
                                Border::new()
                                    .width(1.0)
                                    .alignment(BorderAlignment::Inner)
                                    .fill(Color::from_argb(60, 0, 0, 0)),
                            )
                            .shadow(Shadow::new().y(1.0).blur(4.0).color(Color::from_argb(70, 0, 0, 0)))
                            .opacity(t)
                            .interactive(false),
                    );
                }
                // `#selection-size`: a glass chip centred in the region.
                layer = layer.child(
                    rect()
                        .position(
                            Position::new_absolute()
                                .left(x + w / 2.0 - 60.0)
                                .top(y + h / 2.0 - 14.0),
                        )
                        .width(Size::px(120.0))
                        .center()
                        .interactive(false)
                        .child(
                            surface_glass(999.0).pops_in(false).presence(t).child(
                                rect().padding(Gaps::new(5.0, 12.0, 5.0, 12.0)).opacity(t).child(
                                    label()
                                        .text(format!("{} \u{d7} {}", w.round() as i32, h.round() as i32))
                                        .font_size(12.5)
                                        .font_weight(FontWeight::MEDIUM)
                                        .color(text),
                                ),
                            ),
                        ),
                );
                // ✕ / Copy / Download on a glass bar, 10 px under the region, its right edge on the region's.
                let copy_capture = start_capture.clone();
                let download_capture = start_capture.clone();
                let buttons_y = (y + h + 10.0).min(page_h - 54.0).max(4.0);
                let right = (page_w - x - w).clamp(4.0, (page_w - SHOT_BAR_WIDTH).max(4.0));
                layer = layer.child(
                    rect()
                        .position(Position::new_absolute().right(right).top(buttons_y))
                        .scale(settle)
                        .cursor(CursorIcon::Default)
                        .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                        .child(
                            surface_glass(999.0).presence(t).child(
                                rect()
                                    .padding(Gaps::new_all(5.0))
                                    .opacity(t)
                                    .spacing(6.0)
                                    .direction(Direction::Horizontal)
                                    .cross_align(Alignment::center())
                                    .child(ShotButton {
                                        icon: Some("close"),
                                        text: None,
                                        tone: ShotTone::Plain,
                                        on_press: EventHandler::new(move |_| close()),
                                    })
                                    .child(ShotButton {
                                        icon: Some("copy"),
                                        text: Some("Copy"),
                                        tone: ShotTone::Plain,
                                        on_press: EventHandler::new(move |_| {
                                            copy_capture(false, AfterCapture::Copy(area))
                                        }),
                                    })
                                    .child(ShotButton {
                                        icon: Some("downloads"),
                                        text: Some("Download"),
                                        tone: ShotTone::Primary,
                                        on_press: EventHandler::new(move |_| {
                                            download_capture(false, AfterCapture::Download(area))
                                        }),
                                    }),
                            ),
                        ),
                );
            }
            ShotStage::Capturing {
                then: AfterCapture::Preview,
                ..
            } => {
                // The sheet frosts over while the Hub captures; the preview lands on the same sheet.
                layer = layer.cursor(CursorIcon::Default).child(preview_sheet(
                    rect()
                        .width(Size::fill())
                        .height(Size::fill())
                        .center()
                        .opacity(t)
                        .child(Spinner::new(28.0, muted))
                        .into_element(),
                    t,
                ));
            }
            ShotStage::Preview { png, rgba } => {
                let retry_title = current.title.clone();
                let retry_url = current.url.clone();
                let copy_rgba = Arc::clone(&rgba);
                let download_rgba = Arc::clone(&rgba);
                let download_core = core.clone();
                let copy_toast = toast.clone();
                let (img_w, img_h) = (rgba.0 as f32, rgba.1 as f32);
                let frame_w = page_w * 0.84;
                // Room under the header; a taller capture (a full page) scrolls inside it.
                let room_h = (page_h - PREVIEW_TOP - PREVIEW_HEADER - PREVIEW_GAP - PREVIEW_BOTTOM).max(1.0);
                let fits_w = frame_w;
                let shown_h = if img_w > 0.0 { img_h * fits_w / img_w } else { 0.0 };
                let scrolls = shown_h > room_h;
                // The shot fills its rounded frame's width; a taller one scrolls under a scrollbar that floats over
                // its right edge (`overlay_scrollbar`) instead of taking a column of its own.
                let (image_w, image_h) = (fits_w, shown_h.max(1.0));
                let title = if current.title.trim().is_empty() {
                    current.url.clone()
                } else {
                    current.title.clone()
                };
                let image = ImageViewer::new(png).width(Size::px(image_w)).height(Size::px(image_h));
                let shot = rect()
                    .width(Size::px(if scrolls { fits_w } else { image_w }))
                    .height(Size::px(if scrolls { room_h } else { image_h }))
                    .corner_radius(CornerRadius::new_all(PREVIEW_RADIUS))
                    .overflow(Overflow::Clip)
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Outer)
                            .fill(theme.color(ThemeRole::BorderSubtle)),
                    )
                    .shadow(Shadow::new().y(10.0).blur(32.0).color(Color::from_argb(70, 0, 0, 0)))
                    .child(if scrolls {
                        ScrollView::new()
                            .width(Size::fill())
                            .height(Size::fill())
                            .scrollbar(Callback::new(overlay_scrollbar))
                            .child(image)
                            .into_element()
                    } else {
                        image.into_element()
                    });
                layer = layer.cursor(CursorIcon::Default).child(preview_sheet(
                    rect()
                        .position(Position::new_absolute().left((page_w - frame_w) / 2.0).top(PREVIEW_TOP))
                        .width(Size::px(frame_w))
                        .spacing(PREVIEW_GAP)
                        .cross_align(Alignment::center())
                        .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                        .child(
                            rect()
                                .width(Size::fill())
                                .height(Size::px(PREVIEW_HEADER))
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::center())
                                .content(Content::Flex)
                                .spacing(12.0)
                                .child(
                                    rect()
                                        .width(Size::flex(1.0))
                                        .spacing(1.0)
                                        .child(
                                            label()
                                                .text("Screenshot")
                                                .font_size(15.0)
                                                .font_weight(FontWeight::SEMI_BOLD)
                                                .max_lines(1)
                                                .color(text),
                                        )
                                        .child(
                                            label()
                                                .text(format!("{title} \u{b7} {} \u{d7} {}", rgba.0, rgba.1))
                                                .font_size(12.0)
                                                .max_lines(1)
                                                .text_overflow(TextOverflow::Ellipsis)
                                                .color(muted),
                                        ),
                                )
                                // The buttons stand straight on the sheet: glass never sits on glass.
                                .child(
                                    rect()
                                        .direction(Direction::Horizontal)
                                        .cross_align(Alignment::center())
                                        .spacing(6.0)
                                        .child(ShotButton {
                                            icon: Some("reload"),
                                            text: None,
                                            tone: ShotTone::Plain,
                                            on_press: EventHandler::new(move |_| {
                                                let current = session.peek().clone();
                                                if let Some(mut s) = current {
                                                    s.title = retry_title.clone();
                                                    s.url = retry_url.clone();
                                                    s.stage = ShotStage::Select;
                                                    session.set(Some(s));
                                                }
                                            }),
                                        })
                                        .child(ShotButton {
                                            icon: Some("close"),
                                            text: None,
                                            tone: ShotTone::Plain,
                                            on_press: EventHandler::new(move |_| close()),
                                        })
                                        .child(ShotButton {
                                            icon: Some("copy"),
                                            text: Some("Copy"),
                                            tone: ShotTone::Plain,
                                            on_press: EventHandler::new(move |_| {
                                                close();
                                                if copy_image(copy_rgba.0, copy_rgba.1, &copy_rgba.2) {
                                                    copy_toast("Screenshot copied!");
                                                }
                                            }),
                                        })
                                        .child(ShotButton {
                                            icon: Some("downloads"),
                                            text: Some("Download"),
                                            tone: ShotTone::Primary,
                                            on_press: EventHandler::new({
                                                let title = current.title.clone();
                                                let url = current.url.clone();
                                                move |_| {
                                                    close();
                                                    save_download(
                                                        &download_core,
                                                        &title,
                                                        &url,
                                                        download_rgba.0,
                                                        download_rgba.1,
                                                        &download_rgba.2,
                                                    );
                                                }
                                            }),
                                        }),
                                ),
                        )
                        .child(shot)
                        .into_element(),
                    t,
                ));
            }
        }
        layer.into_element()
    }
}

/// The tool coming in (glass materializing, the page dimming).
const SHOT_IN: Duration = Duration::from_millis(220);
/// The tool going away: Esc, Cancel, ✕, or after Copy or Download.
const SHOT_OUT: Duration = Duration::from_millis(240);

/// Space above the preview's header.
const PREVIEW_TOP: f32 = 18.0;
/// The preview's header: the title on the left, the buttons on the right.
const PREVIEW_HEADER: f32 = 40.0;
/// Between the header and the shot.
const PREVIEW_GAP: f32 = 14.0;
/// Space under the shot.
const PREVIEW_BOTTOM: f32 = 24.0;
/// The shot's corners.
const PREVIEW_RADIUS: f32 = 14.0;
/// About how wide the region's ✕ / Copy / Download bar is, to keep it on the page.
const SHOT_BAR_WIDTH: f32 = 250.0;

/// The glass sheet a preview sits on: it covers the whole page and frosts it so the shot stands out, the way the
/// agent's Instructions sheet hides the conversation under it (full tint, 22 px frost). `content` goes inside the
/// glass: glass paints over its siblings, so anything beside it would be hidden under the frost.
/// `t` brings it in and out: the glass materializes with it, the shot and its header fade and settle.
fn preview_sheet(content: Element, t: f32) -> Element {
    rect()
        .position(Position::new_absolute())
        .width(Size::fill())
        .height(Size::fill())
        .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
        .child(
            surface_glass(crate::ui::chrome::layout::PAGE_CARD_RADIUS)
                .presence(t)
                .elevated(false)
                .clarity(1.0)
                .tune(GlassTune {
                    blur: Some(22.0),
                    saturate: Some(1.6),
                    rim_shine: Some(0.5),
                    ..GlassTune::default()
                })
                .width(Size::fill())
                .height(Size::fill())
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::fill())
                        .opacity(t)
                        .scale(0.97 + 0.03 * t)
                        .child(content),
                ),
        )
        .into_element()
}

/// Freya's own scrollbar, floated over the scroll view's right edge so it takes no room from the shot.
fn overlay_scrollbar(context: ScrollBarContext) -> Element {
    rect()
        .position(Position::new_absolute().top(0.0).right(0.0))
        .height(Size::fill())
        .child(ScrollBar::default_renderer().call(context))
        .into_element()
}

#[derive(Clone, Copy, PartialEq)]
enum ShotTone {
    /// No fill at rest, the theme's hover wash under the pointer.
    Plain,
    /// Filled with the theme's accent: the one action the tool is for.
    Primary,
}

/// A capsule button of the tool: an icon, a label or both. It lifts into glass while it's pressed.
#[derive(Clone, PartialEq)]
struct ShotButton {
    icon: Option<&'static str>,
    text: Option<&'static str>,
    tone: ShotTone,
    on_press: EventHandler<()>,
}

impl ShotButton {
    fn name(&self) -> &'static str {
        match (self.text, self.icon) {
            (Some(text), _) => text,
            (None, Some("reload")) => "Retry",
            (None, Some("close")) => "Close",
            (None, Some(icon)) => icon,
            (None, None) => "",
        }
    }
}

impl Component for ShotButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let (rest, hover, pressed, ink) = match self.tone {
            // Pressed, the button is the glass it lifts into: its own tint fades out under it.
            ShotTone::Plain => (
                Color::TRANSPARENT,
                theme.color(ThemeRole::Hover),
                Color::TRANSPARENT,
                theme.color(ThemeRole::Text),
            ),
            ShotTone::Primary => {
                let accent = theme.rgba(ThemeRole::Accent);
                let on = theme.rgba(ThemeRole::TextOnAccent);
                (
                    accent.to_color(),
                    accent.mix(on, 0.12).to_color(),
                    accent.mix(on, 0.24).to_color(),
                    on.to_color(),
                )
            }
        };
        let side = if self.text.is_some() { 14.0 } else { 0.0 };
        let on_press = self.on_press.clone();
        let name = self.name();

        let button = rect()
            .a11y_id(a11y_id)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(name)
            .height(Size::px(SHOT_BUTTON_HEIGHT))
            .min_width(Size::px(SHOT_BUTTON_HEIGHT))
            .padding(Gaps::new(
                0.0,
                side,
                0.0,
                if self.icon.is_some() { side - 2.0 } else { side }.max(0.0),
            ))
            .corner_radius(CornerRadius::new_all(SHOT_BUTTON_HEIGHT / 2.0))
            .background(feedback.background(rest, hover, pressed))
            .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .main_align(Alignment::center())
            .spacing(6.0)
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
            .child(liquid.lift(Corners::Capsule))
            .maybe_child(self.icon.map(|icon| Icon::new(icon).size(IconSize::Regular).color(ink)))
            .maybe_child(self.text.map(|text| {
                label()
                    .text(text)
                    .font_size(13.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .max_lines(1)
                    .color(ink)
            }));
        // The press glass grows and follows the pointer; in a bar of buttons a few px apart it ran into the next one
        // (the user, 2026-12-06), so each button keeps its glass inside its own capsule.
        let button = rect()
            .corner_radius(CornerRadius::new_all(SHOT_BUTTON_HEIGHT / 2.0))
            .overflow(Overflow::Clip)
            .child(liquid.attach(button, Some(feedback)));
        if self.text.is_none() {
            KitTooltip::new(name).child(button).into_element()
        } else {
            button.into_element()
        }
    }
}

const SHOT_BUTTON_HEIGHT: f32 = 32.0;

/// "Save visible" / "Save full page": a large icon over its label, on the select step's glass. Lifts into glass
/// while it's pressed.
#[derive(Clone, PartialEq)]
struct ShotTile {
    icon: &'static str,
    text: &'static str,
    on_press: EventHandler<()>,
}

impl Component for ShotTile {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let ink = theme.color(ThemeRole::Text);
        let on_press = self.on_press.clone();

        let tile = rect()
            .a11y_id(a11y_id)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(self.text)
            .width(Size::px(104.0))
            .padding(Gaps::new(12.0, 8.0, 10.0, 8.0))
            .spacing(8.0)
            .corner_radius(CornerRadius::new_all(14.0))
            .background(feedback.background(
                Color::TRANSPARENT,
                theme.color(ThemeRole::Hover),
                theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(),
            ))
            .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
            .cross_align(Alignment::center())
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
            .child(liquid.lift(Corners::Fixed(14.0)))
            .child(Icon::new(self.icon).size(IconSize::Display(32)).color(ink))
            .child(
                label()
                    .text(self.text)
                    .font_size(12.5)
                    .font_weight(FontWeight::MEDIUM)
                    .max_lines(1)
                    .color(ink),
            );
        // Kept inside its own rounded box, as `ShotButton`.
        rect()
            .corner_radius(CornerRadius::new_all(14.0))
            .overflow(Overflow::Clip)
            .child(liquid.attach(tile, Some(feedback)))
    }
}

/// The region's 2 px border, `rgba(255, 255, 255, 0.8)` when shown (`outline`).
fn region_box(area: ShotRect, outline: Color) -> Element {
    rect()
        .position(Position::new_absolute().left(area[0]).top(area[1]))
        .width(Size::px(area[2]))
        .height(Size::px(area[3]))
        .border(Border::new().width(2.0).alignment(BorderAlignment::Inner).fill(outline))
        .interactive(false)
        .into_element()
}

/// Saves a shot to the downloads folder under Firefox's name and lists it as a finished download.
fn save_download(core: &crate::ui::core_view::CoreView, title: &str, url: &str, width: u32, height: u32, rgba: &[u8]) {
    let Some(png) = encode_png(width, height, rgba) else {
        return;
    };
    let dir = zendia_browser_core::downloads_store::default_user_downloads_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(screenshot_file_name(title));
    if let Err(error) = std::fs::write(&path, png) {
        eprintln!("zendia: failed to save the screenshot to {}: {error}", path.display());
        return;
    }
    core.invoke_or_log(Command::DownloadRecordFile {
        path: path.to_string_lossy().into_owned(),
        url: url.to_string(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crops_a_region_at_the_capture_scale() {
        let capture = (4, 2, (0..32u8).collect::<Vec<_>>());
        let (w, h, out) = crop(&capture, [1.0, 0.0, 1.0, 1.0], 2.0);
        // A 1 x 1 CSS pixel region at twice the scale is 2 x 2 capture pixels: columns 2..4 of both rows.
        assert_eq!((w, h), (2, 2));
        assert_eq!(out, [(8..16).collect::<Vec<u8>>(), (24..32).collect()].concat());
    }

    #[test]
    fn file_names_follow_firefox() {
        let name = screenshot_file_name("Example: Domain / test");
        assert!(name.starts_with("Screenshot "));
        assert!(name.ends_with(" Example Domain _ test.png"), "{name}");
    }

    #[test]
    fn resizing_from_a_corner_keeps_the_far_corner() {
        assert_eq!(resize([10.0, 10.0, 20.0, 20.0], 0, -5.0, -5.0), [5.0, 5.0, 25.0, 25.0]);
        assert_eq!(resize([10.0, 10.0, 20.0, 20.0], 4, 40.0, 0.0), [10.0, 10.0, 60.0, 20.0]);
    }
}
