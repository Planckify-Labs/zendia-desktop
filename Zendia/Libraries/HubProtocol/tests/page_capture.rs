/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Captures parts of a page that is longer than one screenshot holds, through a real `ladybird-hub`: as a bitmap, a
//! PDF and an SVG. `ZENDIA_CAPTURE_DIR=<folder>` keeps what was captured, and `ZENDIA_CAPTURE_URL=<url>` captures the
//! start of another page there as well, for looking at them side by side.

#![cfg(unix)]

use hub_protocol::ipc_types::hub_client::messages as client;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::*;
use libipc_rust::wire::Utf8String;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const PAGE_HEIGHT: i32 = 40_000;
const WIDTH: i32 = 800;

struct Hub {
    child: std::process::Child,
    connection: Arc<HubConnection>,
    messages: mpsc::Receiver<Incoming>,
    view_id: u64,
    next_request: u64,
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.connection.shutdown();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Request {
    format: Compositing_PageCaptureFormat,
    from_the_viewport: bool,
    area: Option<Gfx_IntRect>,
    sheets: Vec<Gfx_IntRect>,
    grayscale: bool,
    device_pixels_per_unit: f32,
}

fn of(format: Compositing_PageCaptureFormat, area: Option<Gfx_IntRect>) -> Request {
    Request {
        format,
        from_the_viewport: false,
        area,
        sheets: Vec::new(),
        grayscale: false,
        device_pixels_per_unit: 1.0,
    }
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> Gfx_IntRect {
    Gfx_IntRect { x, y, width, height }
}

struct Picture {
    width: i32,
    height: i32,
    bgra: Vec<u8>,
}

impl Picture {
    fn rgb_at(&self, x: i32, y: i32) -> [u8; 3] {
        let at = ((y * self.width + x) * 4) as usize;
        [self.bgra[at + 2], self.bgra[at + 1], self.bgra[at]]
    }
}

fn read_all(memory: &OwnedDescriptor, length: usize) -> Vec<u8> {
    let file = std::fs::File::from(std::os::fd::OwnedFd::from(
        memory.try_clone().expect("a second descriptor"),
    ));
    let mut bytes = vec![0; length];
    file.read_exact_at(&mut bytes, 0).expect("the shared memory");
    bytes
}

fn keep(name: &str, bytes: &[u8]) {
    if let Some(folder) = std::env::var_os("ZENDIA_CAPTURE_DIR") {
        std::fs::write(PathBuf::from(folder).join(name), bytes).expect("the capture folder");
    }
}

fn keep_picture(name: &str, picture: &Picture) {
    let mut ppm = format!("P6 {} {} 255\n", picture.width, picture.height).into_bytes();
    for pixel in picture.bgra.as_chunks::<4>().0 {
        ppm.extend([pixel[2], pixel[1], pixel[0]]);
    }
    keep(name, &ppm);
}

impl Hub {
    fn start(url: &str) -> Option<Self> {
        let executable = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../Build/release/libexec/ladybird-hub");
        if !executable.is_file() {
            eprintln!("skipping: ladybird-hub not built");
            return None;
        }
        let (child, socket) =
            spawn_hub(&executable, &["--temporary-profile".to_string()], ui_info()).expect("spawn hub");
        let (sender, messages) = mpsc::channel();
        let connection = HubConnection::new(socket, move |incoming| {
            let _ = sender.send(incoming);
        })
        .expect("HubConnection");
        let mut hub = Self {
            child,
            connection,
            messages,
            view_id: 0,
            next_request: 0,
        };
        hub.connection.send_sync(server::Initialize).expect("Initialize");
        hub.connection.post(server::UiDidStart).unwrap();
        let view_id = hub
            .connection
            .send_sync(server::CreateView { request: new_view() })
            .expect("CreateView")
            .view_id;
        hub.view_id = view_id;
        hub.connection
            .post(server::ViewSetViewport {
                view_id,
                size: Web_DevicePixelSize {
                    width: WIDTH,
                    height: 600,
                },
                device_pixel_ratio: 1.0,
            })
            .unwrap();
        hub.connection
            .post(server::ViewSetSystemVisibilityState {
                view_id,
                visibility_state: Web_HTML_VisibilityState::Visible,
            })
            .unwrap();
        hub.load(url);
        Some(hub)
    }

    fn load(&self, url: &str) {
        self.connection
            .post(server::ViewLoad {
                view_id: self.view_id,
                url: Some(URL_URL::from_serialization(url.to_string())),
                history_behavior: Web_Bindings_NavigationHistoryBehavior::Auto,
            })
            .unwrap();
        self.wait_for(Duration::from_secs(20), |message| match message {
            HubMessage::ViewLoadFinish(client::ViewLoadFinish { url: loaded, .. }) if loaded.as_str() == url => {
                Some(())
            }
            _ => None,
        })
        .expect("the page loads");
    }

    fn wait_for<T>(&self, limit: Duration, mut wanted: impl FnMut(HubMessage) -> Option<T>) -> Option<T> {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if let Ok(Incoming::Message(message)) = self.messages.recv_timeout(Duration::from_millis(20))
                && let Some(found) = wanted(*message)
            {
                return Some(found);
            }
        }
        None
    }

    fn capture(&mut self, request: Request) -> (Option<Picture>, Option<Vec<u8>>) {
        self.next_request += 1;
        let id = self.next_request;
        self.connection
            .post(server::ZendiaCapturePage {
                view_id: self.view_id,
                request_id: id,
                format: request.format,
                from_the_viewport: request.from_the_viewport,
                area: request.area,
                sheets: request.sheets,
                grayscale: request.grayscale,
                device_pixels_per_unit: request.device_pixels_per_unit,
            })
            .unwrap();
        self.wait_for(Duration::from_secs(60), |message| match message {
            HubMessage::ZendiaPageCaptured(client::ZendiaPageCaptured {
                request_id,
                bitmap,
                document,
                ..
            }) if request_id == id => Some((
                bitmap.and_then(|bitmap| bitmap.0).map(|bitmap| Picture {
                    width: bitmap.size.width,
                    height: bitmap.size.height,
                    bgra: read_all(&bitmap.fd, bitmap.size_in_bytes()),
                }),
                document
                    .and_then(|document| document.shared_memory)
                    .map(|(size, memory)| read_all(&memory, size as usize)),
            )),
            _ => None,
        })
        .expect("an answer to the capture")
    }

    fn picture(&mut self, area: Option<Gfx_IntRect>) -> Picture {
        self.capture(of(Compositing_PageCaptureFormat::Bitmap, area))
            .0
            .expect("a picture")
    }

    fn document(&mut self, request: Request) -> Vec<u8> {
        self.capture(request).1.expect("a document")
    }
}

/// Serves pages by their path until the test ends.
fn serve(page_of: impl Fn(&str) -> String + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buffer = [0u8; 4096];
            let read = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
            let body = page_of(request.split_whitespace().nth(1).unwrap_or("/"));
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://127.0.0.1:{port}")
}

fn count(bytes: &[u8], wanted: &str) -> usize {
    bytes
        .windows(wanted.len())
        .filter(|part| *part == wanted.as_bytes())
        .count()
}

#[test]
fn a_page_longer_than_a_screenshot_is_captured_to_its_end() {
    let frame = serve(|_| {
        "<!doctype html><body style='margin:0;background:#0000ff;color:#fff;font:20px sans-serif'>Inside the frame"
            .into()
    });
    let other_site = frame.replace("127.0.0.1", "localhost");
    let page = serve(move |_| {
        format!(
            "<!doctype html><title>Long</title><style>body{{margin:0;height:{PAGE_HEIGHT}px;position:relative;\
             font:20px sans-serif}}div,iframe,p{{position:absolute;margin:0;border:0}}</style>\
             <p style='left:20px;top:20px'>The first words</p>\
             <div style='left:300px;top:20px;width:200px;height:100px;border-radius:20px;\
             background:linear-gradient(90deg,#ff0000,#ffff00)'></div>\
             <iframe src='{other_site}/' style='left:20px;top:200px;width:300px;height:100px'></iframe>\
             <div style='left:0;top:20000px;width:100%;height:1000px;background:#ff0000'></div>\
             <p style='left:20px;bottom:120px'>The last words</p>\
             <div style='left:0;bottom:0;width:100%;height:100px;background:#00ff00'></div>"
        )
    });
    let Some(mut hub) = Hub::start(&format!("{page}/")) else {
        return;
    };

    // The frame of another site paints on its own time.
    let deadline = Instant::now() + Duration::from_secs(10);
    while hub.picture(Some(rect(0, 0, WIDTH, 600))).rgb_at(250, 280) != [0, 0, 255] {
        assert!(Instant::now() < deadline, "the frame never showed");
        std::thread::sleep(Duration::from_millis(100));
    }

    let start = hub.picture(Some(rect(0, 0, WIDTH, 600)));
    keep_picture("start.ppm", &start);

    let middle = hub.picture(Some(rect(0, 19_500, WIDTH, 1_000)));
    assert_eq!((middle.width, middle.height), (WIDTH, 1_000));
    assert_eq!(middle.rgb_at(400, 499), [255, 255, 255]);
    assert_eq!(middle.rgb_at(400, 500), [255, 0, 0]);

    let end = hub.picture(Some(rect(0, PAGE_HEIGHT - 200, WIDTH, 1_000)));
    assert_eq!(
        (end.width, end.height),
        (WIDTH, 200),
        "what is past the page is left out"
    );
    assert_eq!(end.rgb_at(400, 99), [255, 255, 255]);
    assert_eq!(end.rgb_at(400, 100), [0, 255, 0]);
    assert_eq!(end.rgb_at(400, 199), [0, 255, 0]);

    let sheets: Vec<Gfx_IntRect> = (0..40).map(|sheet| rect(0, sheet * 1_000, WIDTH, 1_000)).collect();
    for (grayscale, name) in [(false, "page.pdf"), (true, "gray.pdf")] {
        let pdf = hub.document(Request {
            sheets: sheets.clone(),
            grayscale,
            ..of(Compositing_PageCaptureFormat::Pdf, Some(rect(0, 0, WIDTH, PAGE_HEIGHT)))
        });
        keep(name, &pdf);
        assert!(pdf.starts_with(b"%PDF-"));
        assert_eq!(count(&pdf, "/Count 40"), 1);
        assert_ne!(count(&pdf, "/FontFile"), 0, "the text has its font");
    }

    let svg = hub.document(of(Compositing_PageCaptureFormat::Svg, None));
    keep("page.svg", &svg);
    assert!(svg.starts_with(b"<svg "));
    assert_eq!(count(&svg, &format!("viewBox=\"0 0 {WIDTH} {PAGE_HEIGHT}\"")), 1);
    assert_ne!(count(&svg, "#0000ff"), 0, "the frame is in it");
    assert_eq!(count(&svg, "<image"), 0, "nothing here needs a picture");
    let part = hub.document(of(Compositing_PageCaptureFormat::Svg, Some(rect(0, 0, WIDTH, 600))));
    keep("start.svg", &part);
    assert_eq!(count(&part, "#00ff00"), 0, "only the part is in it");

    if let Ok(url) = std::env::var("ZENDIA_CAPTURE_URL") {
        for (index, url) in url.split_whitespace().enumerate() {
            hub.load(url);
            std::thread::sleep(Duration::from_secs(2));
            let area = || Some(rect(0, 0, WIDTH, 4_000));
            keep_picture(&format!("other-{index}.ppm"), &hub.picture(area()));
            keep(
                &format!("other-{index}.svg"),
                &hub.document(of(Compositing_PageCaptureFormat::Svg, area())),
            );
            keep(
                &format!("other-{index}.pdf"),
                &hub.document(of(Compositing_PageCaptureFormat::Pdf, area())),
            );
        }
    }
}

/// The text of a PDF as poppler's `pdftotext` reads it, or `None` without that program.
fn text_of_pdf(pdf: &[u8]) -> Option<String> {
    let file = std::env::temp_dir().join(format!("zendia-capture-{}.pdf", std::process::id()));
    std::fs::write(&file, pdf).expect("a temporary file");
    let output = std::process::Command::new("pdftotext").arg(&file).arg("-").output();
    let _ = std::fs::remove_file(&file);
    Some(String::from_utf8(output.ok()?.stdout).expect("UTF-8"))
}

#[test]
fn documents_say_the_words_of_the_page() {
    // Joined letters, ligatures and ideographs are glyphs that their font alone does not name.
    const WORDS: [&str; 7] = [
        "\u{627}\u{644}\u{639}\u{631}\u{628}\u{64A}\u{629}",
        "\u{65E5}\u{672C}\u{8A9E}",
        "office affluent",
        "\u{915}\u{94D}\u{937}\u{947}\u{924}\u{94D}\u{930}",
        "a<b & c",
        "Framed",
        "\u{645}\u{631}\u{62D}\u{628}\u{627}",
    ];
    // Another site, whose frame another process paints.
    let elsewhere = serve(|_| format!("<!doctype html><meta charset=utf-8><body style='margin:0'>{}", WORDS[6]))
        .replace("127.0.0.1", "localhost");
    let page = serve(move |path| {
        if path == "/frame" {
            return format!("<!doctype html><body style='margin:0'>{}", WORDS[5]);
        }
        let paragraphs: String = WORDS[..5]
            .iter()
            .map(|words| format!("<p>{}", words.replace('&', "&amp;").replace('<', "&lt;")))
            .collect();
        format!(
            "<!doctype html><body style='font:20px sans-serif'>{paragraphs}\
             <iframe src='/frame' style='width:300px;height:60px'></iframe>\
             <iframe src='{elsewhere}/' style='width:300px;height:60px'></iframe>\
             <p style='width:90px'>one two three four five six"
        )
    });
    let Some(mut hub) = Hub::start(&format!("{page}/")) else {
        return;
    };
    let area = || Some(rect(0, 0, WIDTH, 600));
    let before = hub.picture(area());

    let svg = hub.document(of(Compositing_PageCaptureFormat::Svg, area()));
    keep("words.svg", &svg);
    let svg = String::from_utf8(svg).expect("UTF-8");
    for words in WORDS {
        let text = format!(">{}</text>", words.replace('&', "&amp;").replace('<', "&lt;"));
        assert_eq!(svg.matches(&text).count(), 1, "{words}");
    }
    assert!(
        svg.contains(">one two") && !svg.contains(">one two three four five six"),
        "a text for each line"
    );

    let pdf = hub.document(of(Compositing_PageCaptureFormat::Pdf, area()));
    keep("words.pdf", &pdf);
    if let Some(text) = text_of_pdf(&pdf) {
        for words in WORDS {
            assert!(text.contains(words), "{words} is not in {text}");
        }
    }

    // What a document needs of the page stays out of its pictures.
    assert!(hub.picture(area()).bgra == before.bgra, "the page looks as it did");
}

#[test]
fn a_picture_larger_than_the_page_is_shown_is_drawn_anew() {
    // Each bar starts in the middle of a pixel of the screen, which only a drawing at twice the scale can show.
    const BAR: &str = "<svg style='position:absolute;left:0;top:0' width='40' height='40' viewBox='0 0 40 40'>\
                       <rect x='10.5' width='20' height='40' fill='#ff0000'/></svg>";
    const RED: [u8; 3] = [255, 0, 0];
    const WHITE: [u8; 3] = [255, 255, 255];
    let elsewhere = serve(|_| format!("<!doctype html><body style='margin:0;background:#fff'>{BAR}"))
        .replace("127.0.0.1", "localhost");
    let page = serve(move |path| {
        if path == "/frame" {
            return format!("<!doctype html><body style='margin:0;background:#fff'>{BAR}");
        }
        format!(
            "<!doctype html><style>body{{margin:0;height:5000px;background:#fff}}\
             #row{{position:absolute;top:1000px;left:0}}\
             #row>*{{position:absolute;top:0;width:40px;height:40px;border:0}}</style>\
             <div id=row><div style='left:0'>{BAR}</div><iframe src='/frame' style='left:100px'></iframe>\
             <iframe src='{elsewhere}/' style='left:200px'></iframe>\
             <canvas width=80 height=80 style='left:300px'></canvas>\
             <div style='left:400px;will-change:transform;transform:translateX(0)'>{BAR}</div></div>\
             <script>const c=document.querySelector('canvas').getContext('2d');c.fillStyle='#f00';\
             c.fillRect(21,0,40,80);onload=()=>scrollTo(0,900)</script>"
        )
    });
    let Some(mut hub) = Hub::start(&format!("{page}/")) else {
        return;
    };
    let mut row = |device_pixels_per_unit| {
        hub.capture(Request {
            from_the_viewport: true,
            device_pixels_per_unit,
            ..of(Compositing_PageCaptureFormat::Bitmap, Some(rect(0, 100, 500, 40)))
        })
        .0
        .expect("a picture")
    };

    // The frame of another site paints on its own time.
    let deadline = Instant::now() + Duration::from_secs(10);
    while row(1.0).rgb_at(220, 20) != RED {
        assert!(Instant::now() < deadline, "the frame never showed");
        std::thread::sleep(Duration::from_millis(100));
    }

    let shown = row(1.0);
    assert_eq!((shown.width, shown.height), (500, 40));
    assert_ne!(shown.rgb_at(10, 20), RED);
    assert_ne!(shown.rgb_at(10, 20), WHITE);

    let twice = row(0.5);
    keep_picture("twice.ppm", &twice);
    assert_eq!((twice.width, twice.height), (1000, 80));
    for (left, name) in [
        (0, "the page"),
        (200, "a frame"),
        (400, "a frame of another site"),
        (600, "a canvas"),
        (800, "a layer"),
    ] {
        assert_eq!(twice.rgb_at(left + 20, 40), WHITE, "{name} before its bar");
        assert_eq!(twice.rgb_at(left + 21, 40), RED, "{name} at the start of its bar");
        assert_eq!(twice.rgb_at(left + 60, 40), RED, "{name} at the end of its bar");
        assert_eq!(twice.rgb_at(left + 61, 40), WHITE, "{name} after its bar");
    }

    let half = row(2.0);
    assert_eq!((half.width, half.height), (250, 20));
    assert_eq!(half.rgb_at(10, 10), RED);

    for nonsense in [0.0, -1.0, f32::NAN, f32::INFINITY, 0.001] {
        let answer = hub.capture(Request {
            from_the_viewport: true,
            device_pixels_per_unit: nonsense,
            ..of(Compositing_PageCaptureFormat::Bitmap, Some(rect(0, 100, 500, 40)))
        });
        assert!(answer.0.is_none(), "{nonsense} is no scale");
    }
}

fn new_view() -> Hub_NewViewRequest {
    Hub_NewViewRequest {
        is_private: WebView_IsPrivate::No,
        device_pixel_ratio: 1.0,
        maximum_frames_per_second: 60.0,
        display_id: None,
        high_dynamic_range_headroom: None,
        system_theme: Core_AnonymousBuffer::default(),
        screen_rects: None,
        owner_view_id: None,
        page_host_id: None,
        websites_prefer_dark: false,
        is_tab: true,
    }
}

fn ui_info() -> Hub_UIInfo {
    Hub_UIInfo {
        browser_shortcuts: Vec::new(),
        ui_font_family: None,
        system_font_family: None,
        interface_color_scheme: Web_CSS_PreferredColorScheme::Auto,
        supports_picture_in_picture: true,
        has_location_source: false,
        has_translator: true,
        has_spell_checker: true,
        spell_checker_learns_for_every_tag: true,
        spell_checker_can_suggest: false,
        microphone_authorization: None,
        camera_authorization: None,
        location_authorization: None,
        supports_selection_clipboard: false,
        scrollbars_always_shown: !cfg!(target_os = "macos"),
        supports_system_menu_bar: false,
        supports_vertical_tabs: false,
        supports_private_browsing_windows: true,
        supports_client_side_window_decorations: false,
        reports_scroll_momentum: false,
        scrolls_elastically: false,
        scrollbar_track_press_jumps: false,
        prefers_reduced_motion: false,
        prefers_more_contrast: false,
        preferred_languages: vec![Utf8String::from("en-US")],
        presentation_gpu_device: None,
        presentation_render_node: None,
        presentation_drm_format_modifiers: Vec::new(),
    }
}
