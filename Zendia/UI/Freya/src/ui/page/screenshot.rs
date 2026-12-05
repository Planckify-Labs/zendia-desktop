/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The screenshot tool the site panel's Screenshot button and Ctrl+Shift+S start: the old fork's Firefox Screenshots,
//! drawn natively over the page. Select (the page dims, the element under the pointer is highlighted, "Save visible"
//! and "Save full page" at the top right), drag or click to pick a region (dashed box, eight handles, its size, then
//! ✕ / Copy / Download under it), or a preview of a visible or full-page shot (Retry, ✕, Copy, Download). Escape
//! cancels at any step. Captures come from the Hub (`zendia_take_screenshot`), as bitmaps.

use crate::hub_adapter::HubTabAdapter;
use crate::ui::core_view::use_core;
use crate::ui::kit::{Icon, IconSize};
use crate::ui::page::surface_store::use_page_surfaces;
use crate::ui::theme::POPUP_OVERLAY_LEVEL;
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
    adapter: Option<Arc<HubTabAdapter>>,
}

impl PartialEq for ScreenshotTool {
    fn eq(&self, other: &Self) -> bool {
        self.session == other.session
            && self.hover == other.hover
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
        hover.set(None);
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
    use_provide_context(|| ScreenshotTool {
        session,
        hover,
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
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as libc::time_t)
        .unwrap_or(0);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `localtime_r` fills `tm` from `now`; both live for the call.
    unsafe { libc::localtime_r(&now, &mut tm) };
    let stamp = format!(
        "{:04}-{:02}-{:02} at {:02}-{:02}-{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    );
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
        let mut cancel_hovered = use_state(|| false);

        let Some(current) = session.read().clone() else {
            return rect().into_element();
        };
        let Some(surface) = page_ctx.tracker().borrow().surface_rect(current.view_id) else {
            return rect().into_element();
        };
        let (page_w, page_h) = (surface.width, surface.height);

        let close = move || {
            let mut session = session;
            session.set(None);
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
                spawn(async move {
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
                        session.set(None);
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
                            session.set(None);
                            if copy_image(w, h, &rgba) {
                                toast("Screenshot copied!");
                            }
                        }
                        AfterCapture::Download(rect) => {
                            let (w, h, rgba) = crop(&capture, rect, page_w);
                            session.set(None);
                            save_download(&core, &title, &url, w, h, &rgba);
                        }
                    }
                });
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
            if e.button != Some(MouseButton::Left) {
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

        let white = Color::WHITE;
        let dim = Color::from_argb(128, 0, 0, 0);
        let canvas = Color::from_rgb(43, 42, 51);
        let canvas_text = Color::from_rgb(251, 251, 254);
        let primary = Color::from_rgb(0, 221, 255);
        let primary_text = Color::from_rgb(21, 20, 26);

        let shot_button =
            |icon: Option<&'static str>, text: Option<&'static str>, fill: Color, ink: Color, on: EventHandler<()>| {
                rect()
                    .height(Size::px(32.0))
                    .min_width(Size::px(32.0))
                    .padding(Gaps::new(
                        0.0,
                        if text.is_some() { 12.0 } else { 8.0 },
                        0.0,
                        if text.is_some() { 12.0 } else { 8.0 },
                    ))
                    .margin(Gaps::new(0.0, 4.0, 0.0, 4.0))
                    .corner_radius(CornerRadius::new_all(4.0))
                    .background(fill)
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .main_align(Alignment::center())
                    .spacing(4.0)
                    .cursor(CursorIcon::Pointer)
                    .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        on.call(());
                    })
                    .maybe_child(icon.map(|name| Icon::new(name).size(IconSize::Regular).color(ink)))
                    .maybe_child(text.map(|t| {
                        label()
                            .text(t)
                            .font_size(13.333)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(ink)
                    }))
            };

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
                    layer = layer.child(region_box(rect_box, white));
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
                            .interactive(false),
                    );
                }
                if dragging.is_none() {
                    // The instructions in the middle (`.preview-instructions`: 400 px of 24/32 px text inside 20 px of
                    // padding), and Cancel 20 px under them.
                    let cancel_hover = *cancel_hovered.read();
                    layer = layer.child(
                        rect()
                            .position(Position::new_absolute())
                            .width(Size::fill())
                            .height(Size::fill())
                            .center()
                            .child(Icon::new("screenshot").size(IconSize::Display(64)).color(white))
                            .child(
                                rect().width(Size::px(440.0)).padding(Gaps::new_all(20.0)).child(
                                    label()
                                        .text("Drag or click on the page to select a region. Press ESC to cancel.")
                                        .font_size(24.0)
                                        .line_height(1.333)
                                        .color(white)
                                        .text_align(TextAlign::Center),
                                ),
                            )
                            .child(
                                rect()
                                    .padding(Gaps::new(7.0, 15.0, 7.0, 15.0))
                                    .corner_radius(CornerRadius::new_all(4.0))
                                    .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(white))
                                    .background(if cancel_hover { white } else { Color::TRANSPARENT })
                                    .cursor(CursorIcon::Pointer)
                                    .on_pointer_over(move |_| cancel_hovered.set_if_modified(true))
                                    .on_pointer_out(move |_| cancel_hovered.set_if_modified(false))
                                    .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                                    .on_press(move |e: Event<PressEventData>| {
                                        e.stop_propagation();
                                        close();
                                    })
                                    .child(
                                        label()
                                            .text("Cancel")
                                            .font_size(13.333)
                                            .font_weight(FontWeight::SEMI_BOLD)
                                            .color(if cancel_hover { Color::BLACK } else { white }),
                                    ),
                            ),
                    );
                    // "Save visible" and "Save full page", top right.
                    let visible_capture = start_capture.clone();
                    let full_capture = start_capture.clone();
                    let big_button = |icon: &'static str, text_label: &'static str, handler: EventHandler<()>| {
                        rect()
                            .min_width(Size::px(90.0))
                            .padding(Gaps::new(5.0, 5.0, 5.0, 5.0))
                            .margin(Gaps::new_all(2.0))
                            .corner_radius(CornerRadius::new_all(4.0))
                            .background(Color::from_argb(26, 255, 255, 255))
                            .cross_align(Alignment::center())
                            .cursor(CursorIcon::Pointer)
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .on_press(move |e: Event<PressEventData>| {
                                e.stop_propagation();
                                handler.call(());
                            })
                            .child(Icon::new(icon).size(IconSize::Display(46)).color(canvas_text))
                            .child(label().text(text_label).font_size(13.333).color(canvas_text))
                    };
                    layer = layer.child(
                        rect()
                            .position(Position::new_absolute().right(10.0).top(-8.0))
                            .padding(Gaps::new_all(12.0))
                            .corner_radius(CornerRadius::new_all(8.0))
                            .background(canvas)
                            .direction(Direction::Horizontal)
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .child(big_button(
                                "capture-visible",
                                "Save visible",
                                EventHandler::new(move |_| visible_capture(false, AfterCapture::Preview)),
                            ))
                            .child(big_button(
                                "capture-full-page",
                                "Save full page",
                                EventHandler::new(move |_| full_capture(true, AfterCapture::Preview)),
                            )),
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
                layer = layer.child(region_box(area, white));
                for (hx, hy) in handles(area) {
                    layer = layer.child(
                        rect()
                            .position(Position::new_absolute().left(hx - 8.0).top(hy - 8.0))
                            .width(Size::px(16.0))
                            .height(Size::px(16.0))
                            .corner_radius(CornerRadius::new_all(999.0))
                            .background(white)
                            .border(
                                Border::new()
                                    .width(1.0)
                                    .alignment(BorderAlignment::Inner)
                                    .fill(Color::from_argb(60, 0, 0, 0)),
                            )
                            .interactive(false),
                    );
                }
                // `#selection-size`, centred in the region.
                layer = layer.child(
                    rect()
                        .position(
                            Position::new_absolute()
                                .left(x + w / 2.0 - 40.0)
                                .top(y + h / 2.0 - 13.0),
                        )
                        .width(Size::px(80.0))
                        .center()
                        .interactive(false)
                        .child(
                            rect()
                                .padding(Gaps::new_all(4.0))
                                .corner_radius(CornerRadius::new_all(4.0))
                                .background(canvas)
                                .child(
                                    label()
                                        .text(format!("{} \u{d7} {}", w.round() as i32, h.round() as i32))
                                        .font_size(13.333)
                                        .color(canvas_text),
                                ),
                        ),
                );
                // ✕ / Copy / Download, 10 px under the region's bottom right.
                let copy_capture = start_capture.clone();
                let download_capture = start_capture.clone();
                let buttons_y = (y + h + 10.0).min(page_h - 52.0);
                layer = layer.child(
                    rect()
                        .position(Position::new_absolute().left((x + w - 262.0).max(4.0)).top(buttons_y))
                        .padding(Gaps::new_all(4.0))
                        .corner_radius(CornerRadius::new_all(4.0))
                        .background(canvas)
                        .direction(Direction::Horizontal)
                        .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                        .child(shot_button(
                            Some("close"),
                            None,
                            Color::from_argb(26, 255, 255, 255),
                            canvas_text,
                            EventHandler::new(move |_| close()),
                        ))
                        .child(shot_button(
                            Some("copy"),
                            Some("Copy"),
                            Color::from_argb(26, 255, 255, 255),
                            canvas_text,
                            EventHandler::new(move |_| copy_capture(false, AfterCapture::Copy(area))),
                        ))
                        .child(shot_button(
                            Some("downloads"),
                            Some("Download"),
                            primary,
                            primary_text,
                            EventHandler::new(move |_| download_capture(false, AfterCapture::Download(area))),
                        )),
                );
            }
            ShotStage::Capturing {
                then: AfterCapture::Preview,
                ..
            } => {
                layer = layer.child(
                    rect()
                        .position(Position::new_absolute())
                        .width(Size::fill())
                        .height(Size::fill())
                        .background(dim),
                );
            }
            ShotStage::Preview { png, rgba } => {
                let retry_title = current.title.clone();
                let retry_url = current.url.clone();
                let copy_rgba = Arc::clone(&rgba);
                let download_rgba = Arc::clone(&rgba);
                let download_core = core.clone();
                let copy_toast = toast.clone();
                let (img_w, img_h) = (rgba.0 as f32, rgba.1 as f32);
                let frame_w = page_w * 0.82;
                // Room under the buttons; a taller capture (a full page) scrolls inside it.
                let room_h = (page_h - 24.0 - 58.0).max(1.0);
                let fits_w = frame_w - 40.0;
                let shown_h = if img_w > 0.0 { img_h * fits_w / img_w } else { 0.0 };
                let scrolls = shown_h > room_h;
                // Leave the vertical scrollbar its own column so no horizontal bar appears.
                let (image_w, image_h) = if scrolls && img_w > 0.0 {
                    let w = fits_w - 12.0;
                    (w, img_h * w / img_w)
                } else {
                    (fits_w, shown_h.max(1.0))
                };
                layer = layer
                    .cursor(CursorIcon::Default)
                    .child(
                        rect()
                            .position(Position::new_absolute())
                            .width(Size::fill())
                            .height(Size::fill())
                            .background(dim),
                    )
                    .child(
                        rect()
                            .position(Position::new_absolute().left(page_w * 0.09).top(0.0))
                            .width(Size::px(frame_w))
                            .padding(Gaps::new(6.0, 20.0, 20.0, 20.0))
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .child(
                                // The buttons sit straight on the dimmed page: no frame, no box behind them.
                                rect()
                                    .width(Size::fill())
                                    .direction(Direction::Horizontal)
                                    .main_align(Alignment::End)
                                    .padding(Gaps::new(4.0, 0.0, 8.0, 0.0))
                                    .child(
                                        rect()
                                            .direction(Direction::Horizontal)
                                            .child(shot_button(
                                                Some("reload"),
                                                None,
                                                Color::from_argb(26, 255, 255, 255),
                                                canvas_text,
                                                EventHandler::new(move |_| {
                                                    let current = session.peek().clone();
                                                    if let Some(mut s) = current {
                                                        s.title = retry_title.clone();
                                                        s.url = retry_url.clone();
                                                        s.stage = ShotStage::Select;
                                                        session.set(Some(s));
                                                    }
                                                }),
                                            ))
                                            .child(shot_button(
                                                Some("close"),
                                                None,
                                                Color::from_argb(26, 255, 255, 255),
                                                canvas_text,
                                                EventHandler::new(move |_| close()),
                                            ))
                                            .child(shot_button(
                                                Some("copy"),
                                                Some("Copy"),
                                                Color::from_argb(26, 255, 255, 255),
                                                canvas_text,
                                                EventHandler::new(move |_| {
                                                    session.set(None);
                                                    if copy_image(copy_rgba.0, copy_rgba.1, &copy_rgba.2) {
                                                        copy_toast("Screenshot copied!");
                                                    }
                                                }),
                                            ))
                                            .child(shot_button(
                                                Some("downloads"),
                                                Some("Download"),
                                                primary,
                                                primary_text,
                                                EventHandler::new({
                                                    let title = current.title.clone();
                                                    let url = current.url.clone();
                                                    move |_| {
                                                        session.set(None);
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
                                            )),
                                    ),
                            )
                            .child({
                                let image = ImageViewer::new(png).width(Size::px(image_w)).height(Size::px(image_h));
                                if scrolls {
                                    ScrollView::new()
                                        .width(Size::fill())
                                        .height(Size::px(room_h))
                                        .child(image)
                                        .into_element()
                                } else {
                                    image.into_element()
                                }
                            }),
                    );
            }
        }
        layer.into_element()
    }
}

/// The region's 2 px border, `rgba(255, 255, 255, 0.8)`.
fn region_box(area: ShotRect, white: Color) -> Element {
    rect()
        .position(Position::new_absolute().left(area[0]).top(area[1]))
        .width(Size::px(area[2]))
        .height(Size::px(area[3]))
        .border(
            Border::new()
                .width(2.0)
                .alignment(BorderAlignment::Inner)
                .fill(white.with_a(204)),
        )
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
