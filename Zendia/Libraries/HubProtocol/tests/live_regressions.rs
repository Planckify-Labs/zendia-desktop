/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Live end-to-end regression tests against real `ladybird-hub`, `ladybird-render`, and `zendia-extension-server`:
//! - Vim Automation World (`v` VisualEnter, `i` InputChoose) round-trip latency and cross-frame behavior.
//! - Real uBlock Origin (`_uBlock0@raymondhill.net.xpi` when installed locally) popup rendering, `webRequest`
//!   registration, and `contextMenus` ("Block element...") end-to-end execution.
//! - Copy, cut and yank from the page and from its frames, and what they must leave alone.

#![cfg(unix)]

use hub_protocol::ipc_types::hub_client::messages as client;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::*;
use libipc_rust::wire::{File, Utf8String};
use serde_json::json;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};
use zendia_automation::{AUTOMATION_WORLD_NAME, AutomationRequest, build_eval_script};
use zendia_service::{ServiceConnection, spawn_service, verify_service_handshake};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .expect("HubProtocol should live at <repo>/Zendia/Libraries/HubProtocol")
        .to_path_buf()
}

fn find_hub_executable() -> Option<PathBuf> {
    let root = repo_root();
    [
        root.join("Build/release/libexec/ladybird-hub"),
        root.join("Build/debug/libexec/ladybird-hub"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

fn find_ext_server_executable() -> Option<PathBuf> {
    let root = repo_root();
    [
        root.join("Zendia/target/release/zendia-extension-server"),
        root.join("Zendia/target/debug/zendia-extension-server"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

fn test_ui_info() -> Hub_UIInfo {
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

fn test_new_view_request(is_tab: bool) -> Hub_NewViewRequest {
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
        is_tab,
    }
}

fn spawn_local_http_server(html: String) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local test server");
    let addr = listener.local_addr().unwrap();
    let url = format!("http://127.0.0.1:{}/index.html", addr.port());
    listener.set_nonblocking(false).unwrap();
    let handle = std::thread::spawn(move || {
        for stream in listener.incoming().take(32) {
            let Ok(mut stream) = stream else { break };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            let path = first_line.split_whitespace().nth(1).unwrap_or("/");
            let (status, content_type, body) = if path == "/frame.html" {
                (
                    "200 OK",
                    "text/html; charset=utf-8",
                    "<!doctype html><html><body><p>Child frame text</p><input id='child-in'></body></html>".to_string(),
                )
            } else if path == "/__stop" {
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
                break;
            } else {
                ("200 OK", "text/html; charset=utf-8", html.clone())
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (url, handle)
}

#[test]
fn live_vim_automation_visual_and_input_latency() {
    let Some(hub_path) = find_hub_executable() else {
        eprintln!("skipping: ladybird-hub not built");
        return;
    };

    // Spawn a second server on `localhost` (cross-origin from `127.0.0.1`) so cross-process iframe eval is exercised!
    let (child_url, _child_srv) = spawn_local_http_server(
        "<!doctype html><html><body><p>Cross-origin child text</p><input id='xorigin-in'></body></html>".to_string(),
    );
    let cross_origin_frame_url = child_url.replace("127.0.0.1", "localhost");
    let (url, _srv) = spawn_local_http_server(format!(
        "<!doctype html><html><body><h1>Hello Zendia</h1><p>Some selectable paragraph text here.</p><input id='a' type='text'><input id='b' type='search'><iframe src='/frame.html' width='300' height='120'></iframe><iframe src='{cross_origin_frame_url}' width='300' height='120'></iframe></body></html>"
    ));

    let (mut hub_child, hub_socket) =
        spawn_hub(&hub_path, &["--temporary-profile".to_string()], test_ui_info()).expect("spawn hub");
    let (hub_tx, hub_rx) = mpsc::channel();
    let hub_conn = HubConnection::new(hub_socket, move |inc| {
        let _ = hub_tx.send(inc);
    })
    .expect("HubConnection");

    struct Guard {
        child: std::process::Child,
        conn: std::sync::Arc<HubConnection>,
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            self.conn.shutdown();
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
    let _guard = Guard {
        child: std::mem::replace(&mut hub_child, std::process::Command::new("true").spawn().unwrap()),
        conn: std::sync::Arc::clone(&hub_conn),
    };

    let _ = hub_conn.send_sync(server::Initialize).expect("Initialize");
    hub_conn.post(server::UiDidStart).expect("UiDidStart");

    let view = hub_conn
        .send_sync(server::CreateView {
            request: test_new_view_request(true),
        })
        .expect("CreateView");
    let view_id = view.view_id;

    hub_conn
        .post(server::ViewSetViewport {
            view_id,
            size: Web_DevicePixelSize {
                width: 1024,
                height: 768,
            },
            device_pixel_ratio: 1.0,
        })
        .unwrap();
    hub_conn
        .post(server::ViewSetSystemVisibilityState {
            view_id,
            visibility_state: Web_HTML_VisibilityState::Visible,
        })
        .unwrap();
    hub_conn
        .post(server::ViewLoad {
            view_id,
            url: Some(URL_URL::from_serialization(url.clone())),
            history_behavior: Web_Bindings_NavigationHistoryBehavior::Auto,
        })
        .unwrap();

    let wait_for_load = Instant::now() + Duration::from_secs(15);
    let mut loaded = false;
    while Instant::now() < wait_for_load {
        if let Ok(Incoming::Message(msg)) = hub_rx.recv_timeout(Duration::from_millis(50))
            && let HubMessage::ViewLoadFinish(client::ViewLoadFinish { view_id: v, url: u, .. }) = *msg
            && v == view_id
            && u.as_str() == url
        {
            loaded = true;
            break;
        }
    }
    assert!(loaded, "Timed out loading local test page {url}");

    let run_req = |req_id: u64, req: AutomationRequest, with_runtime: bool| -> (Duration, String) {
        let script = build_eval_script(&req, with_runtime).expect("build_eval_script");
        let start = Instant::now();
        hub_conn
            .post(server::ViewEmbedderMessage {
                view_id,
                request_id: req_id,
                world: Utf8String::from(AUTOMATION_WORLD_NAME),
                script: Utf8String::from(script),
            })
            .expect("ViewEmbedderMessage");
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(Incoming::Message(msg)) = hub_rx.recv_timeout(Duration::from_millis(10))
                && let HubMessage::ViewEmbedderReply(client::ViewEmbedderReply {
                    view_id: v,
                    request_id: r,
                    ok,
                    result_json,
                }) = *msg
                && v == view_id
                && r == req_id
            {
                assert!(ok, "Automation request {req_id} failed: {:?}", result_json.as_str());
                return (start.elapsed(), result_json.as_str().unwrap_or_default().to_string());
            }
        }
        panic!("Timed out waiting for ViewEmbedderReply {req_id}");
    };

    let (init_dt, init_res) = run_req(1, AutomationRequest::Init { watch_mutations: false }, true);
    eprintln!("Init: {init_dt:?} -> {init_res}");

    let (v_dt, v_res) = run_req(2, AutomationRequest::VisualEnter, false);
    eprintln!("VisualEnter (v): {v_dt:?} -> {v_res}");
    assert!(
        v_res.contains("\"active\":true"),
        "VisualEnter did not activate: {v_res}"
    );

    let (land_dt, land_res) = run_req(
        3,
        AutomationRequest::JumpScan {
            jump: zendia_automation::JumpKind::Land,
            pattern: String::new(),
            include_fields: false,
            top_only: false,
            watch_mutations: false,
        },
        false,
    );
    eprintln!("JumpTargets(Land) after v: {land_dt:?} (len={})", land_res.len());

    let (i_dt, i_res) = run_req(4, AutomationRequest::InputChoose { count: None }, false);
    eprintln!("InputChoose (i): {i_dt:?} -> {i_res}");
    assert!(
        i_res.contains("\"targets\"") || i_res.contains("\"activated\""),
        "InputChoose returned unexpected payload: {i_res}"
    );

    // Repeat warm timings to ensure no 1000ms cross-frame timeout or event-loop stall.
    let (v2_dt, _) = run_req(5, AutomationRequest::VisualEnter, false);
    let (land2_dt, _) = run_req(
        6,
        AutomationRequest::JumpScan {
            jump: zendia_automation::JumpKind::Land,
            pattern: String::new(),
            include_fields: false,
            top_only: false,
            watch_mutations: false,
        },
        false,
    );
    let (i2_dt, _) = run_req(7, AutomationRequest::InputChoose { count: None }, false);
    eprintln!("Warm VisualEnter={v2_dt:?}, Land={land2_dt:?}, InputChoose={i2_dt:?}");
    assert!(
        v2_dt < Duration::from_millis(250),
        "VisualEnter regression: took {v2_dt:?} (expected <250ms)"
    );
    assert!(
        land2_dt < Duration::from_millis(250),
        "JumpTargets(Land) regression: took {land2_dt:?} (expected <250ms)"
    );
    assert!(
        i2_dt < Duration::from_millis(250),
        "InputChoose regression: took {i2_dt:?} (expected <250ms)"
    );
}

/// Copy, cut and yank reach the clipboard from the page and from frames of the same and of another process, and they act
/// where the cursor is: a selection left behind in another frame stays as it is.
#[test]
fn live_copy_and_cut_act_where_the_cursor_is() {
    let Some(hub_path) = find_hub_executable() else {
        eprintln!("skipping: ladybird-hub not built");
        return;
    };

    // The page has its frames select and report through messages, as they may be in other processes.
    let frame = "<!doctype html><p id=text>Frame text</p><input id=f value=WORD><script>
        onmessage = ({ data: [start, end] }) => {
            if (start === 'text') getSelection().selectAllChildren(text);
            else if (start !== null) { f.focus(); f.setSelectionRange(start, end); }
            parent.postMessage([name, f.value], '*');
        };</script>";
    let page = |frame_url: &str| {
        format!(
            "<!doctype html><p id=text>Top text</p><input id=field value=field>
            <iframe name=a src='{frame_url}?a'></iframe><iframe name=b src='{frame_url}?b'></iframe><script>
            const answers = document.documentElement.dataset;
            onmessage = ({{ data: [name, value] }}) => answers[name] = value;
            document.addEventListener('ask', () => {{
                const [name, start, end] = JSON.parse(answers.ask);
                delete answers[name];
                const frame = document.querySelector(`iframe[name=${{name}}]`);
                if (start !== null) frame.focus();
                frame.contentWindow.postMessage([start, end], '*');
            }});</script>"
        )
    };

    for is_other_site in [false, true] {
        let (frame_url, _frame_server) = spawn_local_http_server(frame.replace("WORD", "alpha"));
        // `localhost` is another site than `127.0.0.1`, so its frames live in another process.
        let frame_url = if is_other_site {
            frame_url.replace("127.0.0.1", "localhost")
        } else {
            frame_url
        };
        let (url, _server) = spawn_local_http_server(page(&frame_url));

        let (hub, socket) =
            spawn_hub(&hub_path, &["--temporary-profile".to_string()], test_ui_info()).expect("spawn hub");
        let (sender, incoming) = mpsc::channel();
        let connection = HubConnection::new(socket, move |message| {
            let _ = sender.send(message);
        })
        .expect("HubConnection");
        struct Guard(std::process::Child, std::sync::Arc<HubConnection>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.1.shutdown();
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let _guard = Guard(hub, std::sync::Arc::clone(&connection));

        connection.send_sync(server::Initialize).expect("Initialize");
        connection.post(server::UiDidStart).expect("UiDidStart");
        let view_id = connection
            .send_sync(server::CreateView {
                request: test_new_view_request(true),
            })
            .expect("CreateView")
            .view_id;
        connection
            .post(server::ViewSetViewport {
                view_id,
                size: Web_DevicePixelSize {
                    width: 1024,
                    height: 768,
                },
                device_pixel_ratio: 1.0,
            })
            .unwrap();
        connection
            .post(server::ViewSetSystemVisibilityState {
                view_id,
                visibility_state: Web_HTML_VisibilityState::Visible,
            })
            .unwrap();
        connection
            .post(server::ViewLoad {
                view_id,
                url: Some(URL_URL::from_serialization(url.clone())),
                history_behavior: Web_Bindings_NavigationHistoryBehavior::Auto,
            })
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            assert!(Instant::now() < deadline, "{url} did not load");
            if let Ok(Incoming::Message(message)) = incoming.recv_timeout(Duration::from_millis(50))
                && let HubMessage::ViewLoadFinish(client::ViewLoadFinish { url: loaded, .. }) = *message
                && loaded.as_str() == url
            {
                break;
            }
        }

        // Runs a script and returns its answer, and the text that reached the clipboard until a moment after it.
        let next_request_id = std::cell::Cell::new(1);
        let run = |world: &str, script: String, settle: Duration| -> (String, Option<String>) {
            let id = next_request_id.replace(next_request_id.get() + 1);
            connection
                .post(server::ViewEmbedderMessage {
                    view_id,
                    request_id: id,
                    world: Utf8String::from(world),
                    script: Utf8String::from(script),
                })
                .unwrap();
            let (mut answer, mut copied) = (None, None);
            let mut deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                let Ok(Incoming::Message(message)) = incoming.recv_timeout(Duration::from_millis(10)) else {
                    continue;
                };
                match *message {
                    HubMessage::ViewEmbedderReply(client::ViewEmbedderReply {
                        request_id,
                        result_json,
                        ..
                    }) if request_id == id => {
                        answer = Some(result_json.as_str().unwrap_or_default().to_string());
                        deadline = Instant::now() + settle;
                    }
                    HubMessage::AppInsertClipboardItem(client::AppInsertClipboardItem { item }) => {
                        copied = item.plain_text_of();
                    }
                    _ => {}
                }
            }
            (answer.expect("the page did not answer"), copied)
        };
        let evaluate = |script: &str| run("test", script.to_string(), Duration::ZERO).0;
        let act = |request: AutomationRequest| {
            let script = build_eval_script(&request, true).expect("build_eval_script");
            run(request.world_name(), script, Duration::from_millis(300)).1
        };
        // Has a frame select something, given as the two values its script takes, or with nulls only asks for its field.
        const NOTHING: &str = "null, null";
        const TEXT: &str = "'text', null";
        let ask = |frame: &str, range: &str| {
            evaluate(&format!(
                "document.documentElement.dataset.ask = JSON.stringify(['{frame}', {range}]);
                document.dispatchEvent(new Event('ask')); 'asked'"
            ));
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let value = evaluate(&format!("String(document.documentElement.dataset.{frame})"));
                if value != "undefined" {
                    return value;
                }
                assert!(Instant::now() < deadline, "frame {frame} did not answer");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let select_text = "getSelection().selectAllChildren(document.querySelector('#text')); 'selected'";
        let copied = |text: &str| Some(text.to_string());

        // Without the user's activation the browser takes nothing from the page.
        evaluate(select_text);
        let script = build_eval_script(&AutomationRequest::CopySelection, true).unwrap();
        let (_, taken) = run(AUTOMATION_WORLD_NAME, script, Duration::from_millis(300));
        assert_eq!(taken, None, "copied without activation");

        assert_eq!(act(AutomationRequest::CopySelection), copied("Top text"));
        evaluate(select_text);
        assert_eq!(act(AutomationRequest::VisualYank), copied("Top text"));

        ask("a", "0, 3");
        assert_eq!(act(AutomationRequest::CopySelection), copied("alp"), "{is_other_site}");
        ask("b", TEXT);
        assert_eq!(
            act(AutomationRequest::CopySelection),
            copied("Frame text"),
            "{is_other_site}"
        );
        // Visual mode keeps what is selected in the frame too.
        ask("b", TEXT);
        act(AutomationRequest::VisualEnter);
        assert_eq!(
            act(AutomationRequest::VisualYank),
            copied("Frame text"),
            "{is_other_site}: Visual mode"
        );
        ask("b", TEXT);

        // Frame b and then the page keep a selection while the cursor is in the field of frame a, with nothing selected.
        ask("a", "2, 2");
        assert_eq!(
            act(AutomationRequest::CopySelection),
            None,
            "{is_other_site}: text of frame b"
        );
        assert_eq!(act(AutomationRequest::CutSelection), None, "{is_other_site}");
        evaluate(select_text);
        ask("a", "2, 2");
        assert_eq!(
            act(AutomationRequest::CopySelection),
            None,
            "{is_other_site}: text of the page"
        );
        assert_eq!((ask("a", NOTHING), ask("b", NOTHING)), ("alpha".into(), "alpha".into()));

        // The same with the cursor in a field of the page itself.
        ask("b", TEXT);
        evaluate(
            "getSelection().removeAllRanges();
            const field = document.querySelector('#field'); field.focus(); field.setSelectionRange(1, 1); 'ok'",
        );
        assert_eq!(
            act(AutomationRequest::CopySelection),
            None,
            "{is_other_site}: text of frame b"
        );

        ask("a", "0, 3");
        assert_eq!(act(AutomationRequest::CutSelection), copied("alp"), "{is_other_site}");
        assert_eq!((ask("a", NOTHING), ask("b", NOTHING)), ("ha".into(), "alpha".into()));
    }
}

/// A Hub that crashes as it exits leaves its temporary profile behind and spends a second on a crash dump.
#[test]
fn live_hub_exits_cleanly_with_a_media_session() {
    let Some(hub_path) = find_hub_executable() else {
        eprintln!("skipping: ladybird-hub not built");
        return;
    };
    let (url, _srv) = spawn_local_http_server(
        "<!doctype html><audio loop></audio><script>\
         const seconds = 20, wav = new DataView(new ArrayBuffer(44 + 8000 * seconds));\
         const text = (at, value) => [...value].forEach((c, i) => wav.setUint8(at + i, c.charCodeAt(0)));\
         text(0, 'RIFF'); wav.setUint32(4, wav.byteLength - 8, true); text(8, 'WAVEfmt '); wav.setUint32(16, 16, true);\
         wav.setUint16(20, 1, true); wav.setUint16(22, 1, true); wav.setUint32(24, 8000, true);\
         wav.setUint32(28, 8000, true); wav.setUint16(32, 1, true); wav.setUint16(34, 8, true); text(36, 'data');\
         wav.setUint32(40, 8000 * seconds, true); new Uint8Array(wav.buffer, 44).fill(128);\
         document.querySelector('audio').src = URL.createObjectURL(new Blob([wav.buffer], { type: 'audio/wav' }));\
         navigator.mediaSession.metadata = new MediaMetadata({ title: 'Silence' });</script>"
            .to_string(),
    );
    let (mut hub, socket) =
        spawn_hub(&hub_path, &["--temporary-profile".to_string()], test_ui_info()).expect("spawn hub");
    let (sender, incoming) = mpsc::channel();
    let connection = HubConnection::new(socket, move |message| {
        let _ = sender.send(message);
    })
    .expect("HubConnection");
    connection.send_sync(server::Initialize).expect("Initialize");
    connection.post(server::UiDidStart).expect("UiDidStart");
    let view_id = connection
        .send_sync(server::CreateView {
            request: test_new_view_request(true),
        })
        .expect("CreateView")
        .view_id;
    connection
        .post(server::ViewLoad {
            view_id,
            url: Some(URL_URL::from_serialization(url.clone())),
            history_behavior: Web_Bindings_NavigationHistoryBehavior::Auto,
        })
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut has_session = false;
    while !has_session && Instant::now() < deadline {
        let Ok(Incoming::Message(message)) = incoming.recv_timeout(Duration::from_millis(100)) else {
            continue;
        };
        match *message {
            HubMessage::ViewLoadFinish(client::ViewLoadFinish { url: loaded, .. }) if loaded.as_str() == url => {
                connection
                    .post(server::ViewEmbedderMessage {
                        view_id,
                        request_id: 1,
                        world: Utf8String::from(format!("{AUTOMATION_WORLD_NAME}#activation")),
                        script: Utf8String::from("document.querySelector('audio').play()"),
                    })
                    .unwrap();
            }
            HubMessage::ZendiaViewMediaSessionUpdate(_) => has_session = true,
            _ => {}
        }
    }

    connection.shutdown();
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = hub.try_wait().expect("wait for the Hub") {
            break status;
        }
        if Instant::now() > deadline {
            let _ = hub.kill();
            panic!("the Hub did not exit");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(has_session, "the page's media session never reached the UI");
    assert!(status.success(), "the Hub crashed as it exited: {status}");
}

#[test]
fn live_ublock_origin_popup_and_block_element() {
    let (Some(hub_path), Some(ext_path)) = (find_hub_executable(), find_ext_server_executable()) else {
        eprintln!("skipping: hub or extension server not built");
        return;
    };

    let home = std::env::var("HOME").unwrap_or_default();
    let ubo_xpi = PathBuf::from(&home).join(
        ".local/share/zendia/profiles/default-release/engine/data/Ladybird/Profiles/z-9a0f1195364b/ExtensionPackages/_uBlock0@raymondhill.net.xpi",
    );
    if !ubo_xpi.is_file() {
        eprintln!("skipping: local uBlock Origin xpi not found at {}", ubo_xpi.display());
        return;
    }

    let (url, _srv) = spawn_local_http_server(
        "<!doctype html><html><body><h1 id='title'>Video Title</h1><div class='ad-banner'>Buy Now</div></body></html>"
            .to_string(),
    );

    let (hub_child, hub_socket) =
        spawn_hub(&hub_path, &["--temporary-profile".to_string()], test_ui_info()).expect("spawn hub");
    let (hub_tx, hub_rx) = mpsc::channel();
    let hub_conn = HubConnection::new(hub_socket, move |inc| {
        let _ = hub_tx.send(inc);
    })
    .expect("HubConnection");

    let spawned = spawn_service(&ext_path, &[], true).expect("spawn ext server");
    let ext_child = spawned.child;
    let ext_hub_fd = spawned.embedder_hub_fd.expect("embedder fd");

    struct BothGuard {
        hub: std::process::Child,
        ext: std::process::Child,
        conn: std::sync::Arc<HubConnection>,
    }
    impl Drop for BothGuard {
        fn drop(&mut self) {
            self.conn.shutdown();
            let _ = self.ext.kill();
            let _ = self.ext.wait();
            let _ = self.hub.kill();
            let _ = self.hub.wait();
        }
    }
    let _guard = BothGuard {
        hub: hub_child,
        ext: ext_child,
        conn: std::sync::Arc::clone(&hub_conn),
    };

    let init = hub_conn.send_sync(server::Initialize).expect("Initialize");
    let data_dir = String::from_utf8_lossy(&init.state.data_directory.0).into_owned();
    hub_conn
        .post(server::ConnectEmbedderChannel {
            name: Utf8String::from("extensions"),
            socket: File(ext_hub_fd),
        })
        .unwrap();
    hub_conn.post(server::UiDidStart).unwrap();

    let (ext_ev_tx, ext_ev_rx) = mpsc::channel();
    let ext_conn = ServiceConnection::start(
        spawned.ui_stream,
        "test-ubo-ui",
        move |f| {
            let _ = ext_ev_tx.send(f.json);
        },
        || {},
    )
    .expect("attach ext server");
    verify_service_handshake(&ext_conn, "extension_server", 1).expect("handshake");
    ext_conn
        .request_sync(
            json!({
                "op": "init",
                "dataDir": data_dir,
                "locale": "en-US",
                "loadExtensions": [ubo_xpi.to_string_lossy()],
                "autoAcceptPrompts": true,
            }),
            Vec::new(),
            Duration::from_secs(15),
        )
        .expect("ext init");

    // Create a real tab and push browser state so uBlock Origin sees the tab.
    let tab_view = hub_conn
        .send_sync(server::CreateView {
            request: test_new_view_request(true),
        })
        .expect("CreateView tab");
    let tab_view_id = tab_view.view_id;
    hub_conn
        .post(server::ViewSetViewport {
            view_id: tab_view_id,
            size: Web_DevicePixelSize {
                width: 1024,
                height: 768,
            },
            device_pixel_ratio: 1.0,
        })
        .unwrap();
    hub_conn
        .post(server::ViewSetSystemVisibilityState {
            view_id: tab_view_id,
            visibility_state: Web_HTML_VisibilityState::Visible,
        })
        .unwrap();
    hub_conn
        .post(server::ViewLoad {
            view_id: tab_view_id,
            url: Some(URL_URL::from_serialization(url.clone())),
            history_behavior: Web_Bindings_NavigationHistoryBehavior::Auto,
        })
        .unwrap();

    // Wait for tab load finish
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if let Ok(Incoming::Message(msg)) = hub_rx.recv_timeout(Duration::from_millis(50))
            && let HubMessage::ViewLoadFinish(client::ViewLoadFinish { view_id: v, url: u, .. }) = *msg
            && v == tab_view_id
            && u.as_str() == url
        {
            break;
        }
    }

    // Tell ExtensionServer about our tab!
    let _ = ext_conn.send_event(json!({
        "op": "browser_state",
        "state": {
            "windows": [{
                "id": 1,
                "focused": true,
                "incognito": false,
                "state": "normal",
                "type": "normal",
                "tabs": [{
                    "id": tab_view_id as i64,
                    "windowId": 1,
                    "index": 0,
                    "active": true,
                    "highlighted": true,
                    "pinned": false,
                    "incognito": false,
                    "url": url,
                    "title": "Test Page",
                    "status": "complete"
                }]
            }]
        }
    }));

    // Wait up to 8s for uBlock Origin background page to register its context menu ("Block element...")
    let mut block_elem_item_id: Option<String> = None;
    let menu_deadline = Instant::now() + Duration::from_secs(8);
    let target = json!({
        "op": "context_menu_items",
        "tabId": tab_view_id as i64,
        "pageUrl": url,
        "editable": false,
    });
    while Instant::now() < menu_deadline {
        if let Ok(reply) = ext_conn.request_sync(target.clone(), Vec::new(), Duration::from_secs(2)) {
            if let Some(arr) = reply.json.get("data").and_then(|v| v.as_array()) {
                for group in arr {
                    if let Some(items) = group.get("items").and_then(|v| v.as_array()) {
                        for it in items {
                            let title = it.get("title").and_then(|v| v.as_str()).unwrap_or("");
                            if title.to_ascii_lowercase().contains("block element") {
                                block_elem_item_id = it.get("id").and_then(|v| v.as_str()).map(String::from);
                                eprintln!("uBlock registered context menu item: {it}");
                                break;
                            }
                        }
                    }
                }
            }
        }
        if block_elem_item_id.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let block_item_id = block_elem_item_id.expect("uBlock Origin never registered 'Block element' context menu");

    // 1. Open uBlock Origin popup (`popup-fenix.html`) and assert non-blank pixels + popup_ready!
    let click = ext_conn
        .request_sync(
            json!({
                "op": "action_clicked",
                "extensionId": "uBlock0@raymondhill.net",
                "tabId": tab_view_id as i64,
            }),
            Vec::new(),
            Duration::from_secs(5),
        )
        .expect("action_clicked uBlock");
    let popup_url = click
        .json
        .get("data")
        .and_then(|d| d.get("popup"))
        .and_then(|v| v.as_str())
        .expect("uBlock popupUrl")
        .to_string();
    eprintln!("uBlock popup URL: {popup_url}");

    let popup_view = hub_conn
        .send_sync(server::CreateView {
            request: test_new_view_request(false),
        })
        .expect("CreateView uBlock popup");
    let popup_vid = popup_view.view_id;
    ext_conn
        .request_sync(
            json!({ "op": "set_popup_view", "viewId": popup_vid, "isPopup": true }),
            Vec::new(),
            Duration::from_secs(5),
        )
        .unwrap();
    hub_conn
        .post(server::ViewSetPresentsFromCpuMemory {
            view_id: popup_vid,
            presents_from_cpu_memory: true,
        })
        .unwrap();
    hub_conn
        .post(server::ViewSetViewport {
            view_id: popup_vid,
            size: Web_DevicePixelSize {
                width: 340,
                height: 480,
            },
            device_pixel_ratio: 1.0,
        })
        .unwrap();
    hub_conn
        .post(server::ViewSetSystemVisibilityState {
            view_id: popup_vid,
            visibility_state: Web_HTML_VisibilityState::Visible,
        })
        .unwrap();
    hub_conn
        .post(server::ViewLoad {
            view_id: popup_vid,
            url: Some(URL_URL::from_serialization(popup_url.clone())),
            history_behavior: Web_Bindings_NavigationHistoryBehavior::Auto,
        })
        .unwrap();

    let mut backing_stores: HashMap<i32, SharedBitmap> = HashMap::new();
    let mut saw_ready = false;
    let mut saw_non_blank = false;
    let popup_deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < popup_deadline && !(saw_ready && saw_non_blank) {
        while let Ok(ev) = ext_ev_rx.try_recv() {
            if ev.get("op").and_then(|v| v.as_str()) == Some("popup_request")
                && ev.get("name").and_then(|v| v.as_str()) == Some("__ui.popupReady")
            {
                saw_ready = true;
            }
        }
        if let Ok(Incoming::Message(msg)) = hub_rx.recv_timeout(Duration::from_millis(50)) {
            match *msg {
                HubMessage::ViewInstallBackingStores(client::ViewInstallBackingStores {
                    view_id: v,
                    bitmap_ids,
                    backing_stores: images,
                    ..
                }) if v == popup_vid => {
                    backing_stores.clear();
                    for (id, img) in bitmap_ids.into_iter().zip(images) {
                        if let Gfx_SharedImage::ShareableBitmap(Gfx_ShareableBitmap(Some(bmp))) = img {
                            backing_stores.insert(id, bmp);
                        }
                    }
                }
                HubMessage::ViewAddBackingStores(client::ViewAddBackingStores {
                    view_id: v,
                    bitmap_ids,
                    backing_stores: images,
                    ..
                }) if v == popup_vid => {
                    for (id, img) in bitmap_ids.into_iter().zip(images) {
                        if let Gfx_SharedImage::ShareableBitmap(Gfx_ShareableBitmap(Some(bmp))) = img {
                            backing_stores.insert(id, bmp);
                        }
                    }
                }
                HubMessage::ViewPresentBackingStore(present) if present.view_id == popup_vid => {
                    if let Some(bmp) = backing_stores.get(&present.bitmap_id) {
                        let len = bmp.size_in_bytes();
                        if len >= 4 {
                            let non_uniform = unsafe {
                                let ptr = libc::mmap(
                                    std::ptr::null_mut(),
                                    len,
                                    libc::PROT_READ,
                                    libc::MAP_SHARED,
                                    bmp.fd.as_raw_fd(),
                                    0,
                                );
                                if ptr == libc::MAP_FAILED {
                                    false
                                } else {
                                    let slice = std::slice::from_raw_parts(ptr as *const u8, len);
                                    let first = &slice[0..4];
                                    let varies = slice.chunks_exact(4).any(|px| px != first);
                                    libc::munmap(ptr, len);
                                    varies
                                }
                            };
                            if non_uniform {
                                saw_non_blank = true;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    assert!(saw_ready, "uBlock Origin popup never reported __ui.popupReady");
    assert!(saw_non_blank, "uBlock Origin popup rendered only blank pixels");

    // 2. Click "Block element..." context menu item and verify epicker iframe injects on the tab!
    ext_conn
        .send_event(json!({
            "op": "context_menu_clicked",
            "extensionId": "uBlock0@raymondhill.net",
            "itemId": block_item_id,
            "tabId": tab_view_id as i64,
            "pageUrl": url,
            "editable": false,
        }))
        .expect("context_menu_clicked");

    let mut epicker_detected = false;
    let picker_deadline = Instant::now() + Duration::from_secs(6);
    let mut probe_id = 500u64;
    while Instant::now() < picker_deadline {
        std::thread::sleep(Duration::from_millis(250));
        probe_id += 1;
        hub_conn
            .post(server::ViewEmbedderMessage {
                view_id: tab_view_id,
                request_id: probe_id,
                world: Utf8String::from("picker-probe"),
                script: Utf8String::from(
                    "JSON.stringify({ iframes: Array.from(document.querySelectorAll('iframe')).map(f => f.src), roots: document.documentElement.children.length, htmlLen: document.documentElement.outerHTML.length, hasPickerStyle: !!document.querySelector('iframe[src*=\"epicker\"]') || Array.from(document.documentElement.children).some(el => el.tagName === 'IFRAME' || (el.style && el.style.cssText.includes('2147483647'))) })",
                ),
            })
            .unwrap();
        let reply_wait = Instant::now() + Duration::from_secs(1);
        while Instant::now() < reply_wait {
            if let Ok(Incoming::Message(msg)) = hub_rx.recv_timeout(Duration::from_millis(20))
                && let HubMessage::ViewEmbedderReply(client::ViewEmbedderReply {
                    view_id: v,
                    request_id: r,
                    result_json,
                    ..
                }) = *msg
                && v == tab_view_id
                && r == probe_id
            {
                let s = result_json.as_str().unwrap_or_default();
                eprintln!("epicker probe: {s}");
                if s.contains("epicker") || s.contains("\"hasPickerStyle\":true") {
                    epicker_detected = true;
                }
                break;
            }
        }
        if epicker_detected {
            break;
        }
    }
    assert!(
        epicker_detected,
        "Clicking uBlock Origin 'Block element...' did not inject the element picker iframe on the page!"
    );

    // 3. Open uBlock Origin dashboard.html and verify its same-origin settings iframe shares a process & can be scripted!
    let base_url = popup_url
        .rsplit_once('/')
        .map(|(prefix, _)| format!("{prefix}/"))
        .expect("uBlock base_url");
    let dash_url = format!("{base_url}dashboard.html");
    let dash_view = hub_conn
        .send_sync(server::CreateView {
            request: test_new_view_request(true),
        })
        .expect("CreateView uBlock dashboard");
    let dash_vid = dash_view.view_id;
    hub_conn
        .post(server::ViewSetViewport {
            view_id: dash_vid,
            size: Web_DevicePixelSize {
                width: 1024,
                height: 768,
            },
            device_pixel_ratio: 1.0,
        })
        .unwrap();
    hub_conn
        .post(server::ViewSetSystemVisibilityState {
            view_id: dash_vid,
            visibility_state: Web_HTML_VisibilityState::Visible,
        })
        .unwrap();
    hub_conn
        .post(server::ViewLoad {
            view_id: dash_vid,
            url: Some(URL_URL::from_serialization(dash_url.clone())),
            history_behavior: Web_Bindings_NavigationHistoryBehavior::Auto,
        })
        .unwrap();

    let mut dash_same_process = false;
    let dash_deadline = Instant::now() + Duration::from_secs(10);
    let mut dash_probe = 900u64;
    while Instant::now() < dash_deadline {
        std::thread::sleep(Duration::from_millis(250));
        dash_probe += 1;
        hub_conn
            .post(server::ViewEmbedderMessage {
                view_id: dash_vid,
                request_id: dash_probe,
                world: Utf8String::from("dash-probe"),
                script: Utf8String::from(
                    "(() => { const f = document.querySelector('iframe'); if (!f) return JSON.stringify({ hasFrame: false }); try { const doc = f.contentDocument; return JSON.stringify({ hasFrame: true, src: f.src, hasDoc: !!doc, title: doc ? doc.title : null, len: doc && doc.body ? doc.body.innerText.length : 0 }); } catch (e) { return JSON.stringify({ hasFrame: true, error: String(e) }); } })()",
                ),
            })
            .unwrap();
        let wait = Instant::now() + Duration::from_secs(1);
        while Instant::now() < wait {
            if let Ok(Incoming::Message(msg)) = hub_rx.recv_timeout(Duration::from_millis(20))
                && let HubMessage::ViewEmbedderReply(client::ViewEmbedderReply {
                    view_id: v,
                    request_id: r,
                    result_json,
                    ..
                }) = *msg
                && v == dash_vid
                && r == dash_probe
            {
                let s = result_json.as_str().unwrap_or_default();
                eprintln!("dashboard probe: {s}");
                if s.contains("\"hasDoc\":true") && !s.contains("\"len\":0") {
                    dash_same_process = true;
                }
                break;
            }
        }
        if dash_same_process {
            break;
        }
    }
    assert!(
        dash_same_process,
        "uBlock Origin dashboard.html same-origin iframe did not share a WebContent process (CanonicalDocument.cpp regression!)"
    );
}

fn run_cgx_suite(
    hub_path: &std::path::Path,
    ext_path: &std::path::Path,
    server_py: &std::path::Path,
    site_dir: &std::path::Path,
    extensions: &[PathBuf],
    start_url: &str,
    wait_secs: u64,
    done_marker: &str,
) -> Vec<String> {
    // The suites' pages have the server's port in them, so only one suite can run at a time.
    static SERVER_PORT: Mutex<()> = Mutex::new(());
    let _port = SERVER_PORT.lock().unwrap_or_else(|error| error.into_inner());

    let log_path = std::env::temp_dir().join(format!("zendia-live-suite-{}-{}.jsonl", std::process::id(), wait_secs));
    let _ = std::fs::remove_file(&log_path);
    let py = std::process::Command::new("python3")
        .arg(server_py)
        .arg("8765")
        .arg(site_dir)
        .arg(&log_path)
        .spawn()
        .expect("spawn python3 test server");
    std::thread::sleep(Duration::from_millis(300));

    let (hub_child, hub_socket) =
        spawn_hub(hub_path, &["--temporary-profile".to_string()], test_ui_info()).expect("spawn hub");
    let (hub_tx, hub_rx) = mpsc::channel();
    let hub_conn = HubConnection::new(hub_socket, move |inc| {
        let _ = hub_tx.send(inc);
    })
    .expect("HubConnection");

    let spawned = spawn_service(ext_path, &[], true).expect("spawn ext server");
    let ext_child = spawned.child;
    let ext_hub_fd = spawned.embedder_hub_fd.expect("embedder fd");

    struct SuiteGuard {
        hub: std::process::Child,
        ext: std::process::Child,
        py: std::process::Child,
        conn: std::sync::Arc<HubConnection>,
    }
    impl Drop for SuiteGuard {
        fn drop(&mut self) {
            self.conn.shutdown();
            let _ = self.ext.kill();
            let _ = self.ext.wait();
            let _ = self.hub.kill();
            let _ = self.hub.wait();
            let _ = self.py.kill();
            let _ = self.py.wait();
        }
    }
    let _guard = SuiteGuard {
        hub: hub_child,
        ext: ext_child,
        py,
        conn: std::sync::Arc::clone(&hub_conn),
    };

    let init = hub_conn.send_sync(server::Initialize).expect("Initialize");
    let data_dir = String::from_utf8_lossy(&init.state.data_directory.0).into_owned();
    hub_conn
        .post(server::ConnectEmbedderChannel {
            name: Utf8String::from("extensions"),
            socket: File(ext_hub_fd),
        })
        .unwrap();
    hub_conn.post(server::UiDidStart).unwrap();

    let ext_conn = ServiceConnection::start(spawned.ui_stream, "suite-ui", |_| {}, || {}).expect("attach ext");
    verify_service_handshake(&ext_conn, "extension_server", 1).expect("handshake");
    let ext_paths: Vec<String> = extensions.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    ext_conn
        .request_sync(
            json!({
                "op": "init",
                "dataDir": data_dir,
                "locale": "en-US",
                "loadExtensions": ext_paths,
                "autoAcceptPrompts": true,
            }),
            Vec::new(),
            Duration::from_secs(15),
        )
        .expect("ext init");

    // Give extension background pages a moment to attach listeners before navigating.
    std::thread::sleep(Duration::from_millis(700));

    let tab = hub_conn
        .send_sync(server::CreateView {
            request: test_new_view_request(true),
        })
        .expect("CreateView");
    hub_conn
        .post(server::ViewSetViewport {
            view_id: tab.view_id,
            size: Web_DevicePixelSize {
                width: 1024,
                height: 768,
            },
            device_pixel_ratio: 1.0,
        })
        .unwrap();
    hub_conn
        .post(server::ViewSetSystemVisibilityState {
            view_id: tab.view_id,
            visibility_state: Web_HTML_VisibilityState::Visible,
        })
        .unwrap();
    let _ = ext_conn.send_event(json!({
        "op": "browser_state",
        "state": {
            "windows": [{
                "id": 1, "focused": true, "incognito": false, "state": "normal", "type": "normal",
                "tabs": [{
                    "id": tab.view_id as i64, "windowId": 1, "index": 0, "active": true,
                    "highlighted": true, "pinned": false, "incognito": false,
                    "url": start_url, "title": "", "status": "loading"
                }]
            }]
        }
    }));
    hub_conn
        .post(server::ViewLoad {
            view_id: tab.view_id,
            url: Some(URL_URL::from_serialization(start_url.to_string())),
            history_behavior: Web_Bindings_NavigationHistoryBehavior::Auto,
        })
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(wait_secs);
    while Instant::now() < deadline {
        while let Ok(Incoming::Message(msg)) = hub_rx.try_recv() {
            if let HubMessage::ViewWebContentCrashed(client::ViewWebContentCrashed { view_id, reason }) = *msg {
                panic!("WebContent crashed on view {view_id} during suite: {reason:?}");
            }
        }
        if let Ok(text) = std::fs::read_to_string(&log_path)
            && !done_marker.is_empty()
            && text.contains(done_marker)
        {
            std::thread::sleep(Duration::from_millis(500));
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    let content = std::fs::read_to_string(&log_path).unwrap_or_default();
    let _ = std::fs::remove_file(&log_path);
    content.lines().map(String::from).collect()
}

#[test]
fn live_cgx_worlds_suite() {
    let (Some(hub_path), Some(ext_path)) = (find_hub_executable(), find_ext_server_executable()) else {
        eprintln!("skipping: hub or extension server not built");
        return;
    };
    let worlds_dir = repo_root().parent().unwrap().join("cgx-webext/Tests/Ladybird/worlds");
    if !worlds_dir.is_dir() {
        eprintln!("skipping: cgx-webext worlds test suite not present");
        return;
    }

    // Isolated Worlds + MAIN world + Firefox helpers + CSP + TrustedTypes (all 76 checks!)
    let worlds_log = run_cgx_suite(
        &hub_path,
        &ext_path,
        &worlds_dir.join("server.py"),
        &worlds_dir.join("site"),
        &[
            worlds_dir.join("ext-a"),
            worlds_dir.join("ext-b"),
            worlds_dir.join("ext-ff"),
        ],
        "http://127.0.0.1:8765/page.html",
        25,
        "/done.html",
    );
    let mut results: HashMap<String, Vec<(bool, String)>> = HashMap::new();
    for line in &worlds_log {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line)
            && let Some(path) = v.get("path").and_then(|p| p.as_str())
            && let Some(query) = path.strip_prefix("/report?")
        {
            let mut name = String::new();
            let mut ok = false;
            let mut detail = String::new();
            for pair in query.split('&') {
                if let Some((k, val)) = pair.split_once('=') {
                    match k {
                        "c" => name = val.to_string(),
                        "ok" => ok = val == "1",
                        "d" => detail = val.to_string(),
                        _ => {}
                    }
                }
            }
            if !name.is_empty() {
                results.entry(name).or_default().push((ok, detail));
            }
        }
    }
    let expected = std::fs::read_to_string(worlds_dir.join("expected.txt")).expect("read expected.txt");
    let mut world_failures = Vec::new();
    for line in expected.lines() {
        let name = line.trim();
        if name.is_empty() || name.starts_with('#') {
            continue;
        }
        match results.get(name) {
            None => world_failures.push(format!("{name}: never reported")),
            Some(list) if !list.iter().all(|(ok, _)| *ok) => {
                let d = list.iter().find(|(ok, _)| !*ok).map(|(_, d)| d.as_str()).unwrap_or("");
                world_failures.push(format!("{name}: FAILED ({d})"));
            }
            Some(_) => {}
        }
    }
    assert!(
        world_failures.is_empty(),
        "Isolated worlds suite failed ({} / {} checks):\n{}",
        world_failures.len(),
        results.len(),
        world_failures.join("\n")
    );
    eprintln!("PASS: all {} isolated-world/CSP/Firefox checks passed!", results.len());
}

#[test]
fn live_cgx_network_suite() {
    let (Some(hub_path), Some(ext_path)) = (find_hub_executable(), find_ext_server_executable()) else {
        eprintln!("skipping: hub or extension server not built");
        return;
    };
    let network_dir = repo_root().parent().unwrap().join("cgx-webext/Tests/Ladybird/network");
    if !network_dir.is_dir() {
        eprintln!("skipping: cgx-webext network test suite not present");
        return;
    }

    // 1. Network suite: blocking webRequest + webNavigation
    let wr_log = run_cgx_suite(
        &hub_path,
        &ext_path,
        &network_dir.join("server.py"),
        &network_dir.join("site"),
        &[network_dir.join("wr-ext")],
        "http://127.0.0.1:8765/start.html",
        10,
        "wr=nav%20onCompleted%20frame=0",
    );
    let wr_joined = wr_log.join("\n");
    assert!(
        !wr_joined.contains("/ads/"),
        "webRequest failed to block /ads/:\n{wr_joined}"
    );
    assert!(
        wr_joined.contains("/redirected.js"),
        "webRequest failed to redirect:\n{wr_joined}"
    );
    assert!(
        wr_joined.contains("by-listener"),
        "webRequest failed to modify request headers:\n{wr_joined}"
    );
    assert!(
        wr_joined.contains("ERR_BLOCKED_BY_CLIENT"),
        "webRequest.onErrorOccurred missing:\n{wr_joined}"
    );
    assert!(
        wr_joined.contains("onBeforeNavigate")
            && wr_joined.contains("onCommitted")
            && wr_joined.contains("onDOMContentLoaded"),
        "webNavigation events missing:\n{wr_joined}"
    );
    eprintln!("PASS: webRequest blocking + redirect + header rewrite + webNavigation passed!");

    // 2. Network suite: declarativeNetRequest static rules
    let dnr_log = run_cgx_suite(
        &hub_path,
        &ext_path,
        &network_dir.join("server.py"),
        &network_dir.join("site"),
        &[network_dir.join("dnr-ext")],
        "http://127.0.0.1:8765/index.html",
        8,
        "surrogate",
    );
    let dnr_joined = dnr_log.join("\n");
    assert!(
        !dnr_joined.contains("/ads/"),
        "DNR failed to block /ads/:\n{dnr_joined}"
    );
    assert!(
        dnr_joined.contains("/redirected.js"),
        "DNR failed to redirect:\n{dnr_joined}"
    );
    assert!(
        dnr_joined.contains("by-rule"),
        "DNR failed to modify headers:\n{dnr_joined}"
    );
    eprintln!("PASS: declarativeNetRequest suite passed!");
}

#[test]
fn live_captcha_subagent_and_ui_show_csp_in_real_hub() {
    let Some(hub_path) = find_hub_executable() else {
        eprintln!("skipping: ladybird-hub not built");
        return;
    };

    const PNG64: &str = "iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAAhElEQVR4nO3RQQ0AIAwEQaQhrZKRgAgeE5JNTkA7u/acr7f4BT2gCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSugCSswXvFlF1x1AZYNOv9XAAAAAElFTkSuQmCC";
    const SHELL_PAGE_CSP: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; style-src 'unsafe-inline' https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; font-src data: https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; img-src data: blob: https:; media-src data: blob: https:; connect-src https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; worker-src blob:; frame-src about:; child-src about:; form-action 'none'; base-uri 'none'";
    const PAGE_CSP: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; style-src 'unsafe-inline' https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; font-src data: https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; img-src data: blob: https:; media-src data: blob: https:; connect-src https://cdnjs.cloudflare.com https://esm.sh https://cdn.jsdelivr.net https://unpkg.com; worker-src blob:; frame-src 'none'; form-action 'none'; base-uri 'none'";

    // Local offline HTML page simulating GeeTest v4 Stage 1 ("Click to verify") -> Stage 2 ("Slide to complete the puzzle")
    // plus a Normal distorted-text CAPTCHA, running in Ladybird's real isolated Automation World.
    let page_html = format!(
        r#"<!doctype html><meta charset="utf-8"><style>
        body{{margin:16px;font:14px/1.4 sans-serif;}}
        .geetest_captcha{{width:280px;height:46px;border:1px solid #bbb;display:flex;align-items:center;padding:0 12px;}}
        .geetest_box{{width:340px;height:380px;background:#fff;border:1px solid #999;padding:12px;box-sizing:border-box;}}
        .geetest_bg{{width:300px;height:180px;background-size:cover;position:relative;}}
        .geetest_slice_bg{{width:56px;height:56px;position:absolute;left:24px;top:60px;background-size:cover;}}
        .geetest_track{{width:300px;height:42px;margin-top:16px;background:#e8ecf1;border-radius:21px;position:relative;}}
        .geetest_btn{{width:56px;height:42px;background:#4a7bf7;border-radius:21px;cursor:pointer;position:absolute;left:0;top:0;}}
        </style>
        <div id="mount"><div class="geetest_captcha"><button id="open-btn" type="button">Click to verify</button></div></div>
        <script>
        document.getElementById('open-btn').addEventListener('click', () => {{
          const wrap = document.createElement('div');
          wrap.className = 'geetest_box_wrap_ab12cd';
          wrap.style.cssText = 'position:fixed;inset:0;display:flex;align-items:center;justify-content:center;background:rgba(0,0,0,0.2);';
          wrap.innerHTML = `<div class="geetest_box geetest_box_ab12cd">
            <div class="geetest_title">Slide to complete the puzzle</div>
            <div class="geetest_bg geetest_bg_ab12cd" style="background-image:url('data:image/png;base64,{PNG64}')">
              <div class="geetest_slice_ab12cd"><div class="geetest_slice_bg" style="background-image:url('data:image/png;base64,{PNG64}')"></div></div>
              <div class="geetest_ghost_ab12cd" style="width:30px;height:30px"></div>
            </div>
            <div class="geetest_track geetest_track_ab12cd"><div class="geetest_btn geetest_btn_ab12cd"></div></div>
          </div>`;
          document.body.appendChild(wrap);
        }});
        </script>"#
    );
    let (page_url, _server_thread) = spawn_local_http_server(page_html);

    let (mut hub_child, hub_socket) = spawn_hub(
        &hub_path,
        &[
            "--temporary-profile".to_string(),
            "--disable-content-blocker".to_string(),
        ],
        test_ui_info(),
    )
    .expect("spawn ladybird-hub");

    let (hub_tx, hub_rx) = mpsc::channel();
    let hub_conn = HubConnection::new(hub_socket, move |inc| {
        let _ = hub_tx.send(inc);
    })
    .expect("HubConnection");
    struct HubGuard {
        child: std::process::Child,
        conn: std::sync::Arc<HubConnection>,
    }
    impl Drop for HubGuard {
        fn drop(&mut self) {
            self.conn.shutdown();
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
    let _guard = HubGuard {
        child: std::mem::replace(&mut hub_child, std::process::Command::new("true").spawn().unwrap()),
        conn: std::sync::Arc::clone(&hub_conn),
    };

    let _ = hub_conn.send_sync(server::Initialize).expect("Initialize");
    hub_conn.post(server::UiDidStart).expect("UiDidStart");

    let wait_load = |view_id: u64, needle: &str| {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if let Ok(Incoming::Message(msg)) = hub_rx.recv_timeout(Duration::from_millis(50))
                && let HubMessage::ViewLoadFinish(client::ViewLoadFinish { view_id: v, url: u, .. }) = *msg
                && v == view_id
                && u.as_str().contains(needle)
            {
                return;
            }
        }
        panic!("Timed out waiting for ViewLoadFinish on view {view_id} matching {needle}");
    };

    // Part 1: Verify `ui_show` SHELL_PAGE_CSP + PAGE_CSP renders `<img src="data:image/png;base64,...">`
    // into actual blue pixels inside Ladybird's sandboxed `<iframe sandbox="allow-scripts" srcdoc="...">`.
    let frame_doc = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{PAGE_CSP}\"><style>html,body{{margin:0;background:#fff;}}img{{display:block;width:240px;height:180px;}}</style></head><body><img src=\"data:image/png;base64,{PNG64}\" alt=\"The challenge on the page\"></body></html>"
    );
    let esc_frame = frame_doc.replace('&', "&amp;").replace('"', "&quot;");
    let shell_doc = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{SHELL_PAGE_CSP}\"><style>html,body{{margin:0;height:100%;overflow:hidden;}}iframe{{display:block;width:100%;height:100%;border:0;}}</style></head><body><iframe sandbox=\"allow-scripts\" srcdoc=\"{esc_frame}\"></iframe></body></html>"
    );
    // Simple standard base64 encoder without extra crate dependency in HubProtocol test target.
    fn b64_encode(bytes: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
            let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
            let n = (b0 << 16) | (b1 << 8) | b2;
            out.push(T[((n >> 18) & 63) as usize] as char);
            out.push(T[((n >> 12) & 63) as usize] as char);
            out.push(if chunk.len() > 1 {
                T[((n >> 6) & 63) as usize] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                T[(n & 63) as usize] as char
            } else {
                '='
            });
        }
        out
    }
    let ui_data_url = format!(
        "data:text/html;charset=utf-8;base64,{}",
        b64_encode(shell_doc.as_bytes())
    );
    let ui_view = hub_conn
        .send_sync(server::CreateView {
            request: test_new_view_request(false),
        })
        .expect("CreateView ui_show")
        .view_id;
    hub_conn
        .post(server::ViewSetViewport {
            view_id: ui_view,
            size: Web_DevicePixelSize {
                width: 320,
                height: 220,
            },
            device_pixel_ratio: 1.0,
        })
        .unwrap();
    hub_conn
        .post(server::ViewSetSystemVisibilityState {
            view_id: ui_view,
            visibility_state: Web_HTML_VisibilityState::Visible,
        })
        .unwrap();
    hub_conn
        .post(server::ViewLoad {
            view_id: ui_view,
            url: Some(URL_URL::from_serialization(ui_data_url)),
            history_behavior: Web_Bindings_NavigationHistoryBehavior::Auto,
        })
        .unwrap();
    wait_load(ui_view, "data:text/html");
    std::thread::sleep(Duration::from_millis(250));
    let shot_id = 777u64;
    hub_conn
        .post(server::ZendiaTakeScreenshot {
            view_id: ui_view,
            request_id: shot_id,
            screenshot_type: WebView_ViewImplementation_ScreenshotType::Visible,
        })
        .expect("ZendiaTakeScreenshot");
    let shot_deadline = Instant::now() + Duration::from_secs(5);
    let mut blue_pixels = 0usize;
    let mut got_shot = false;
    while Instant::now() < shot_deadline {
        if let Ok(Incoming::Message(msg)) = hub_rx.recv_timeout(Duration::from_millis(50))
            && let HubMessage::ZendiaScreenshotTaken(client::ZendiaScreenshotTaken {
                request_id: r, bitmap, ..
            }) = *msg
            && r == shot_id
        {
            got_shot = true;
            if let Some(bm) = bitmap.and_then(|b| b.0) {
                let len = bm.size_in_bytes();
                let bgr = matches!(bm.format, bitmap_format::BGRX8888 | bitmap_format::BGRA8888);
                let ptr = unsafe {
                    libc::mmap(
                        std::ptr::null_mut(),
                        len,
                        libc::PROT_READ,
                        libc::MAP_SHARED,
                        bm.fd.as_raw_fd(),
                        0,
                    )
                };
                if ptr != libc::MAP_FAILED && len > 0 {
                    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
                    for px in bytes.chunks_exact(4) {
                        let (red, green, blue) = if bgr {
                            (px[2], px[1], px[0])
                        } else {
                            (px[0], px[1], px[2])
                        };
                        // Our PNG64 is solid RGB(64, 128, 240).
                        if red < 100 && green > 90 && blue > 200 {
                            blue_pixels += 1;
                        }
                    }
                    unsafe {
                        libc::munmap(ptr, len);
                    }
                }
            }
            break;
        }
    }
    assert!(got_shot, "Did not receive screenshot for ui_show view");
    assert!(
        blue_pixels > 5000,
        "Expected data-URI image inside sandboxed srcdoc to render blue pixels, got only {blue_pixels}"
    );
    eprintln!("PASS: ui_show SHELL_PAGE_CSP rendered {blue_pixels} blue pixels from data-URI image in real Hub!");

    // Part 2: Verify real isolated Automation World CAPTCHA Stage 1 -> Stage 2 detection, parts cropping, and slider labels.
    let tab_view = hub_conn
        .send_sync(server::CreateView {
            request: test_new_view_request(true),
        })
        .expect("CreateView tab")
        .view_id;
    hub_conn
        .post(server::ViewSetViewport {
            view_id: tab_view,
            size: Web_DevicePixelSize {
                width: 1024,
                height: 768,
            },
            device_pixel_ratio: 1.0,
        })
        .unwrap();
    hub_conn
        .post(server::ViewSetSystemVisibilityState {
            view_id: tab_view,
            visibility_state: Web_HTML_VisibilityState::Visible,
        })
        .unwrap();
    hub_conn
        .post(server::ViewLoad {
            view_id: tab_view,
            url: Some(URL_URL::from_serialization(page_url.clone())),
            history_behavior: Web_Bindings_NavigationHistoryBehavior::Auto,
        })
        .unwrap();
    wait_load(tab_view, "/index.html");

    let eval_world = |req_id: u64, world: &str, script: String| -> String {
        hub_conn
            .post(server::ViewEmbedderMessage {
                view_id: tab_view,
                request_id: req_id,
                world: Utf8String::from(world),
                script: Utf8String::from(script),
            })
            .expect("ViewEmbedderMessage");
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(Incoming::Message(msg)) = hub_rx.recv_timeout(Duration::from_millis(20))
                && let HubMessage::ViewEmbedderReply(client::ViewEmbedderReply {
                    view_id: v,
                    request_id: r,
                    ok,
                    result_json,
                }) = *msg
                && v == tab_view
                && r == req_id
            {
                assert!(ok, "eval {req_id} failed: {:?}", result_json.as_str());
                return result_json.as_str().unwrap_or_default().to_string();
            }
        }
        panic!("Timed out waiting for eval {req_id}");
    };
    let eval_auto = |req_id: u64, req: AutomationRequest, with_rt: bool| -> serde_json::Value {
        let script = build_eval_script(&req, with_rt).expect("build_eval_script");
        let raw = eval_world(req_id, AUTOMATION_WORLD_NAME, script);
        serde_json::from_str(&raw).expect("valid automation JSON")
    };

    let _ = eval_auto(10, AutomationRequest::Init { watch_mutations: false }, true);
    let live1 = eval_auto(11, AutomationRequest::CaptchaLiveState, false);
    assert_eq!(live1["data"]["state"], "unchecked", "stage1 live state: {live1}");

    // Simulate user manually clicking the local synthetic fixture button to open the puzzle popup.
    let _ = eval_world(
        12,
        AUTOMATION_WORLD_NAME,
        "document.getElementById('open-btn').click(); 'ok'".to_string(),
    );
    // Prime background probe then re-inspect after brief decode settle.
    let _ = eval_auto(
        13,
        AutomationRequest::CaptchaInspect {
            stay: false,
            want_parts: true,
        },
        false,
    );
    std::thread::sleep(Duration::from_millis(150));

    let live2 = eval_auto(14, AutomationRequest::CaptchaLiveState, false);
    assert_eq!(live2["data"]["state"], "open", "stage2 live state: {live2}");

    let insp2 = eval_auto(
        15,
        AutomationRequest::CaptchaInspect {
            stay: true,
            want_parts: true,
        },
        false,
    );
    let cand = &insp2["data"]["candidate"];
    assert_eq!(cand["challenge"], true, "stage2 candidate must be challenge: {insp2}");
    assert_eq!(cand["drawn"], true, "stage2 candidate must be drawn: {insp2}");
    assert_eq!(
        cand["parts"]["instruction"]["text"], "Slide to complete the puzzle",
        "stage2 instruction text mismatch: {insp2}"
    );
    assert!(
        cand["parts"]["area"]["width"].as_f64().unwrap_or(0.0) >= 280.0
            && cand["parts"]["area"]["height"].as_f64().unwrap_or(0.0) >= 220.0,
        "stage2 area must span puzzle image + slider bar: {insp2}"
    );

    let jump2 = eval_auto(
        16,
        AutomationRequest::JumpScan {
            jump: zendia_automation::JumpKind::Captcha,
            pattern: String::new(),
            top_only: false,
            include_fields: false,
            watch_mutations: false,
        },
        false,
    );
    let targets = jump2["targets"].as_array().cloned().unwrap_or_default();
    assert!(
        targets.iter().any(|t| t["slider"] == true && t["drag"] == true),
        "jump.captcha must find slider handle on GeeTest v4 popup: {jump2}"
    );
    eprintln!("PASS: Real Hub isolated Automation World CAPTCHA stage1->stage2 + parts + slider verified!");
}
