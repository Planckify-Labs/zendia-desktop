/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Regression tests ensuring `Zendia/Libraries/HubProtocol/src/ipc_types.rs` never silently drifts from upstream
//! Ladybird's C++ `IPC::encode` / `IPC::decode` wire format:
//!
//! 1. Static parity checks comparing the exact encoded field sequences in upstream C++ `IPC::encode` functions
//!    against our hand-written Rust structs (catches drift immediately during `cargo test`, even before running Hub).
//! 2. A live round-trip test against the built `ladybird-hub` binary exercising `Initialize`, `CreateView`,
//!    `ZendiaCreateViewInContainer`, `ViewStateChanged` on `about:blank` (opaque `URL::Origin`), `ViewSetUserStyle`,
//!    `ViewLoad`, `ViewRequestAccessibilityTree`, and `ViewDescription` with zero decode errors or tab crashes.

use hub_protocol::ipc_types::hub_client::messages as client;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::*;
use libipc_rust::wire::Utf8String;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("Zendia/Libraries/HubProtocol is 3 levels under the repo root")
        .to_path_buf()
}

/// Extracts the body of a C++ `IPC::encode` specialization matching `signature_needle` (up to its matching `}`).
fn extract_cpp_function_body<'a>(source: &'a str, signature_needle: &str) -> &'a str {
    let start = source
        .find(signature_needle)
        .unwrap_or_else(|| panic!("Could not find `{signature_needle}` in C++ source"));
    let open = source[start..]
        .find('{')
        .map(|i| start + i)
        .expect("C++ function has opening brace");
    let mut depth = 0usize;
    for (offset, ch) in source[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[open + 1..open + offset];
                }
            }
            _ => {}
        }
    }
    panic!("Unclosed brace for `{signature_needle}`");
}

/// Extracts the argument expressions passed to `encoder.encode(...)` and `encode_shared(encoder, ...)` in order.
fn extract_encode_calls(body: &str) -> Vec<String> {
    let mut calls = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        for prefix in ["encoder.encode(", "encode_shared(encoder, "] {
            if let Some(idx) = trimmed.find(prefix) {
                let rest = &trimmed[idx + prefix.len()..];
                let mut depth = 1usize;
                let mut end = None;
                for (i, ch) in rest.char_indices() {
                    match ch {
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                end = Some(i);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(end) = end {
                    calls.push(rest[..end].trim().to_string());
                }
            }
        }
    }
    calls
}

/// Extracts field names from a `pub struct <name> { ... }` definition in `src/ipc_types.rs`.
fn extract_rust_struct_fields(source: &str, struct_name: &str) -> Vec<String> {
    let needle = format!("pub struct {struct_name} {{");
    let start = source
        .find(&needle)
        .unwrap_or_else(|| panic!("Could not find `{needle}` in ipc_types.rs"));
    let open = start + needle.len();
    let close = source[open..]
        .find('}')
        .map(|i| open + i)
        .expect("Rust struct has closing brace");
    source[open..close]
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            let rest = trimmed.strip_prefix("pub ")?;
            let field = rest.split(':').next()?.trim();
            Some(field.strip_prefix("r#").unwrap_or(field).to_string())
        })
        .collect()
}

fn assert_cpp_encode_matches(rel_cpp_path: &str, signature_needle: &str, expected_encode_args: &[&str]) {
    let path = repo_root().join(rel_cpp_path);
    let source =
        std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("Failed to read {}: {err}", path.display()));
    let body = extract_cpp_function_body(&source, signature_needle);
    let actual = extract_encode_calls(body);
    let expected: Vec<String> = expected_encode_args.iter().map(|s| (*s).to_string()).collect();
    assert_eq!(
        actual, expected,
        "C++ IPC::encode wire drift detected in `{rel_cpp_path}` (`{signature_needle}`). \
         Update `Zendia/Libraries/HubProtocol/src/ipc_types.rs` and this assertion together."
    );
}

fn assert_rust_struct_fields(ipc_types_src: &str, struct_name: &str, expected_fields: &[&str]) {
    let actual = extract_rust_struct_fields(ipc_types_src, struct_name);
    let expected: Vec<String> = expected_fields.iter().map(|s| (*s).to_string()).collect();
    assert_eq!(
        actual, expected,
        "Rust struct `{struct_name}` in `src/ipc_types.rs` drifted from expected wire field order."
    );
}

#[test]
fn cpp_handwritten_wire_parity() {
    let ipc_types_src = include_str!("../src/ipc_types.rs");

    // URL::Origin (opaque + tuple) — Libraries/LibIPC/Encoder.cpp
    assert_cpp_encode_matches(
        "Libraries/LibIPC/Encoder.cpp",
        "encode(Encoder& encoder, URL::Origin const& origin)",
        &[
            "true",
            "origin.opaque_data().nonce",
            "origin.opaque_data().type",
            "origin.opaque_data().precursor",
            "false",
            "origin.tuple()",
        ],
    );
    assert_rust_struct_fields(ipc_types_src, "URL_OpaqueOrigin", &["nonce", "kind", "precursor"]);

    assert_cpp_encode_matches(
        "Libraries/LibIPC/Encoder.cpp",
        "encode(Encoder& encoder, URL::Origin::Tuple const& tuple)",
        &["tuple.scheme", "tuple.host", "tuple.port", "tuple.domain"],
    );
    assert_rust_struct_fields(ipc_types_src, "URL_OriginTuple", &["scheme", "host", "port", "domain"]);

    assert_cpp_encode_matches(
        "Libraries/LibIPC/Encoder.cpp",
        "encode(Encoder& encoder, URL::URL const& value)",
        &["value.serialize()", "value.blob_url_entry()"],
    );
    assert_rust_struct_fields(ipc_types_src, "URL_URL", &["serialization", "blob_url_entry"]);

    // WebView::AccessibilityNodeData — Libraries/LibWebCommon/WebView/AccessibilityNodeData.cpp
    assert_cpp_encode_matches(
        "Libraries/LibWebCommon/WebView/AccessibilityNodeData.cpp",
        "IPC::encode(Encoder& encoder, WebView::AccessibilityNodeData const& node)",
        &[
            "node.id",
            "node.parent_id",
            "node.child_ids",
            "node.role",
            "node.name",
            "node.display",
            "node.bounds",
            "node.is_focused",
            "node.is_disabled",
            "node.heading_level",
            "node.hierarchical_level",
            "node.is_selected",
            "node.checked_state",
            "node.expanded_state",
            "node.is_editable",
            "node.is_multi_line",
            "node.is_password",
            "node.is_read_only",
            "node.is_required",
            "node.is_invalid",
            "node.is_multi_selectable",
            "node.pressed_state",
            "node.is_visited",
            "node.caret_offset",
            "node.selection_start",
            "node.selection_end",
            "node.details",
            "node.text_style",
            "node.text_geometry",
        ],
    );
    assert_rust_struct_fields(
        ipc_types_src,
        "WebView_AccessibilityNodeData",
        &[
            "id",
            "parent_id",
            "child_ids",
            "role",
            "name",
            "display",
            "bounds",
            "is_focused",
            "is_disabled",
            "heading_level",
            "hierarchical_level",
            "is_selected",
            "checked_state",
            "expanded_state",
            "is_editable",
            "is_multi_line",
            "is_password",
            "is_read_only",
            "is_required",
            "is_invalid",
            "is_multi_selectable",
            "pressed_state",
            "is_visited",
            "caret_offset",
            "selection_start",
            "selection_end",
            "details",
            "text_style",
            "text_geometry",
        ],
    );

    // Web::HTML::WebViewHints & PictureInPictureWindowHints
    assert_cpp_encode_matches(
        "Libraries/LibWebCommon/HTML/WebViewHints.cpp",
        "encode(Encoder& encoder, ::Web::HTML::PictureInPictureWindowHints const& hints)",
        &["hints.navigable_id", "hints.video_size", "hints.is_document"],
    );
    assert_rust_struct_fields(
        ipc_types_src,
        "Web_HTML_PictureInPictureWindowHints",
        &["navigable_id", "video_size", "is_document"],
    );
    assert_cpp_encode_matches(
        "Libraries/LibWebCommon/HTML/WebViewHints.cpp",
        "encode(Encoder& encoder, ::Web::HTML::WebViewHints const& data_holder)",
        &[
            "data_holder.popup",
            "data_holder.picture_in_picture_window",
            "data_holder.width",
            "data_holder.height",
            "data_holder.screen_x",
            "data_holder.screen_y",
        ],
    );

    // Web::HTML::PreparedNavigationDescriptor
    assert_cpp_encode_matches(
        "Libraries/LibWebCommon/HTML/PreparedNavigationDescriptor.cpp",
        "encode(Encoder& encoder, Web::HTML::PreparedNavigationDescriptor const& navigation)",
        &[
            "navigation.url",
            "navigation.document_resource",
            "navigation.history_handling",
            "navigation.navigation_api_state",
            "navigation.referrer_policy",
            "navigation.user_involvement",
            "navigation.navigation_id",
            "navigation.initial_insertion",
            "navigation.csp_navigation_type",
            "navigation.source_snapshot_params",
            "navigation.initiator_origin_snapshot",
            "navigation.initiator_base_url_snapshot",
            "navigation.source_page_id",
        ],
    );

    // Web::HTML::SessionHistoryEntryDescriptor & SessionHistoryDocumentStateDescriptor
    assert_cpp_encode_matches(
        "Libraries/LibWebCommon/HTML/SessionHistoryEntryDescriptor.cpp",
        "IPC::encode(Encoder& encoder, Web::HTML::SessionHistoryEntryDescriptor const& entry)",
        &[
            "entry.step",
            "entry.url",
            "entry.document_state",
            "entry.classic_history_api_state",
            "entry.navigation_api_state",
            "entry.navigation_api_key",
            "entry.navigation_api_id",
            "entry.scroll_restoration_mode",
            "entry.scroll_position_data",
            "entry.directive_state_id",
            "entry.directive_state_value",
        ],
    );
    assert_cpp_encode_matches(
        "Libraries/LibWebCommon/HTML/SessionHistoryEntryDescriptor.cpp",
        "IPC::encode(Encoder& encoder, Web::HTML::SessionHistoryDocumentStateDescriptor const& document_state)",
        &[
            "document_state.id",
            "document_state.history_policy_container",
            "document_state.request_referrer",
            "document_state.request_referrer_policy",
            "document_state.initiator_origin",
            "document_state.origin",
            "document_state.about_base_url",
            "document_state.resource",
            "document_state.navigation_same_site_status",
            "document_state.reload_pending",
            "document_state.reload_bypasses_cache",
            "document_state.ever_populated",
            "document_state.user_agent_initiated",
            "document_state.navigable_target_name",
        ],
    );

    // Web::HTML::SerializedEnvironmentSettingsObject & SerializedPolicyContainer
    assert_cpp_encode_matches(
        "Libraries/LibWebCommon/HTML/Scripting/SerializedEnvironmentSettingsObject.cpp",
        "encode(Encoder& encoder, Web::HTML::SerializedEnvironmentSettingsObject const& object)",
        &[
            "object.id",
            "object.environment.creation_url",
            "object.environment.top_level_creation_url",
            "object.environment.top_level_origin",
            "object.api_base_url",
            "object.origin",
            "object.has_cross_site_ancestor",
            "object.is_part_of_the_browser",
            "object.policy_container",
            "object.cross_origin_isolated_capability",
            "object.prohibits_mixed_security_contexts",
            "object.agent_cluster_id",
            "object.agent_cluster_cross_origin_isolation_mode",
            "object.time_origin",
            "object.global",
        ],
    );
    assert_cpp_encode_matches(
        "Libraries/LibWebCommon/HTML/SerializedPolicyContainer.cpp",
        "encode(Encoder& encoder, Web::HTML::SerializedPolicyContainer const& serialized_policy_container)",
        &[
            "serialized_policy_container.csp_list",
            "serialized_policy_container.embedder_policy",
            "serialized_policy_container.referrer_policy",
            "serialized_policy_container.force_load_at_top",
            "serialized_policy_container.insecure_requests_policy",
            "serialized_policy_container.upgrade_insecure_navigations_set",
        ],
    );

    // Web::MediaSession::MediaSessionState, MediaContextMenu, NotificationData, DragEvent
    assert_cpp_encode_matches(
        "Libraries/LibWebCommon/MediaSession/MediaSessionState.cpp",
        "encode(Encoder& encoder, Web::MediaSession::MediaSessionState const& state)",
        &[
            "state.activation_counter",
            "state.title",
            "state.artist",
            "state.album",
            "state.playback_state",
            "state.position",
            "state.supported_actions",
            "artwork",
        ],
    );
    assert_cpp_encode_matches(
        "Libraries/LibWebCommon/Page/MediaContextMenu.cpp",
        "encode(Encoder& encoder, Web::MediaContextMenu const& menu)",
        &[
            "menu.media_url",
            "menu.is_video",
            "menu.is_playing",
            "menu.is_muted",
            "menu.has_user_agent_controls",
            "menu.is_looping",
            "menu.is_showing_statistics",
            "menu.is_fullscreen",
            "menu.is_picture_in_picture",
            "menu.can_enter_picture_in_picture",
            "menu.playback_rate",
        ],
    );
    assert_cpp_encode_matches(
        "Libraries/LibWebCommon/NotificationsAPI/NotificationData.cpp",
        "encode(Encoder& encoder, Web::NotificationsAPI::NotificationData const& data)",
        &[
            "data.title",
            "data.body",
            "data.tag",
            "data.language",
            "data.direction",
            "data.silent",
            "data.require_interaction",
            "data.renotify",
        ],
    );
    assert_cpp_encode_matches(
        "Libraries/LibWebCommon/Page/DragEvent.cpp",
        "encode(Encoder& encoder, Web::DragEvent const& event)",
        &[
            "event.type",
            "event.position",
            "event.screen_position",
            "event.button",
            "event.buttons",
            "event.modifiers",
            "event.files",
            "event.id",
        ],
    );
}

fn default_test_ui_info() -> Hub_UIInfo {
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

fn test_new_view_request() -> Hub_NewViewRequest {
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

#[test]
fn live_hub_startup_and_view_roundtrip() {
    let Ok(hub_path) = find_hub_executable() else {
        eprintln!("hub_wire_roundtrip: skipping live Hub test (ladybird-hub not built)");
        return;
    };

    let (child, socket) =
        spawn_hub(&hub_path, &["--temporary-profile".to_string()], default_test_ui_info()).expect("spawn ladybird-hub");

    let (sender, receiver) = mpsc::channel();
    let connection = HubConnection::new(socket, move |incoming| {
        let _ = sender.send(incoming);
    })
    .expect("create HubConnection");

    // Ensure child is always cleaned up even if an assertion panics.
    struct HubGuard {
        child: std::process::Child,
        connection: std::sync::Arc<HubConnection>,
    }
    impl Drop for HubGuard {
        fn drop(&mut self) {
            self.connection.shutdown();
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
    let guard = HubGuard {
        child,
        connection: std::sync::Arc::clone(&connection),
    };

    // 1. Initialize + UI startup messages
    let init = connection.send_sync(server::Initialize).expect("Hub Initialize");
    assert!(!init.state.user_agent.as_str().unwrap_or_default().is_empty());
    connection
        .post(server::ZendiaSetDownloadOffers { enabled: true })
        .expect("ZendiaSetDownloadOffers");
    connection.post(server::UiDidStart).expect("UiDidStart");

    // 2. Create default tab view (`about:blank`) and a container-isolated view (`ZendiaCreateViewInContainer`)
    let tab1 = connection
        .send_sync(server::CreateView {
            request: test_new_view_request(),
        })
        .expect("CreateView");
    assert_ne!(tab1.view_id, 0, "CreateView returned invalid view_id 0");
    assert!(
        !tab1.state.crash_overlay_active,
        "CreateView started with crash_overlay_active=true"
    );

    let tab2 = connection
        .send_sync(server::ZendiaCreateViewInContainer {
            request: test_new_view_request(),
            container: Utf8String::from("work"),
        })
        .expect("ZendiaCreateViewInContainer");
    assert_ne!(
        tab2.view_id, 0,
        "ZendiaCreateViewInContainer returned invalid view_id 0"
    );
    assert!(
        !tab2.state.crash_overlay_active,
        "ZendiaCreateViewInContainer started with crash_overlay_active=true"
    );

    // 3. Apply Zendia's standard view setup (both CPU and GPU/DMA-BUF presentation modes, user style, session history)
    for (view_id, cpu_only) in [(tab1.view_id, true), (tab2.view_id, false)] {
        connection
            .post(server::ViewSetPresentsFromCpuMemory {
                view_id,
                presents_from_cpu_memory: cpu_only,
            })
            .expect("ViewSetPresentsFromCpuMemory");
        connection
            .post(server::ViewSetReportsSessionHistory {
                view_id,
                reports_session_history: true,
            })
            .expect("ViewSetReportsSessionHistory");
        connection
            .post(server::ViewSetUserStyle {
                view_id,
                source: Utf8String::from(":root { scrollbar-color: #9ece6a transparent; }"),
            })
            .expect("ViewSetUserStyle");
        connection
            .post(server::ViewSetViewport {
                view_id,
                size: Web_DevicePixelSize {
                    width: 800,
                    height: 600,
                },
                device_pixel_ratio: 1.0,
            })
            .expect("ViewSetViewport");
        connection
            .post(server::ViewSetSystemVisibilityState {
                view_id,
                visibility_state: Web_HTML_VisibilityState::Visible,
            })
            .expect("ViewSetSystemVisibilityState");
        connection
            .post(server::ViewSetCurrentTabOfWindow {
                view_id,
                current_tab_of_window: view_id == tab1.view_id,
            })
            .expect("ViewSetCurrentTabOfWindow");
    }
    connection
        .post(server::ActiveViewChanged {
            view_id: Some(tab1.view_id),
        })
        .expect("ActiveViewChanged");

    // 4. Load an HTML document with an input and link on tab1 so both ViewStateChanged (opaque origin) and
    //    AccessibilityNodeData / AccessibilityNodeDetails / AccessibilityTextGeometry are exercised live.
    let test_url = URL_URL::from_serialization(
        "data:text/html,<!doctype html><title>WireCheck</title><h1>Hello</h1><input value='abc'><a href='https://example.com'>Link</a>",
    );
    connection
        .post(server::ViewLoad {
            view_id: tab1.view_id,
            url: Some(test_url),
            history_behavior: Web_Bindings_NavigationHistoryBehavior::Auto,
        })
        .expect("ViewLoad");

    let mut saw_state_changed = false;
    let mut saw_opaque_origin = false;
    let mut saw_load_finish = false;
    let mut requested_a11y = false;
    let mut saw_a11y_tree = false;
    let deadline = Instant::now() + Duration::from_secs(30);

    while Instant::now() < deadline {
        if saw_state_changed && saw_load_finish && saw_a11y_tree {
            break;
        }
        let incoming = match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(incoming) => incoming,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => panic!("Hub reader channel closed unexpectedly"),
        };
        match incoming {
            Incoming::Disconnected => {
                panic!("Hub disconnected unexpectedly (likely a HubClient IPC wire-format decode error!)");
            }
            Incoming::Message(message) => match *message {
                HubMessage::ViewWebContentCrashed(client::ViewWebContentCrashed { view_id, reason }) => {
                    panic!("WebContent crashed on view {view_id} with reason {reason:?}");
                }
                HubMessage::ViewCrashOverlayStateChange(client::ViewCrashOverlayStateChange { view_id, active })
                    if active =>
                {
                    panic!("Crash overlay activated on view {view_id}");
                }
                HubMessage::ViewStateChanged(client::ViewStateChanged { view_id, state }) => {
                    assert!(
                        !state.crash_overlay_active,
                        "ViewStateChanged reported crash_overlay_active=true on view {view_id}"
                    );
                    if view_id == tab1.view_id {
                        saw_state_changed = true;
                        if matches!(state.permission_origin, Some(URL_Origin::Opaque(_))) {
                            saw_opaque_origin = true;
                        }
                    }
                }
                HubMessage::ViewLoadFinish(client::ViewLoadFinish { view_id, url, .. })
                    if view_id == tab1.view_id && url.as_str().starts_with("data:text/html,") =>
                {
                    saw_load_finish = true;
                    if !requested_a11y {
                        requested_a11y = true;
                        connection
                            .post(server::ViewRequestAccessibilityTree { view_id: tab1.view_id })
                            .expect("ViewRequestAccessibilityTree");
                    }
                }
                HubMessage::ViewAccessibilityTreeReceived(client::ViewAccessibilityTreeReceived {
                    view_id,
                    tree,
                    ..
                }) if view_id == tab1.view_id => {
                    let nodes = tree
                        .decode_nodes()
                        .expect("WebView_EncodedAccessibilityTree::decode_nodes failed (wire drift!)");
                    assert!(
                        !nodes.is_empty(),
                        "Expected non-empty accessibility tree for test HTML page"
                    );
                    saw_a11y_tree = true;
                }
                _ => {}
            },
        }
    }

    assert!(saw_state_changed, "Timed out waiting for ViewStateChanged on tab1");
    assert!(
        saw_opaque_origin,
        "Expected opaque URL_Origin on about:blank / data: page to exercise URL_OpaqueOrigin decoding"
    );
    assert!(saw_load_finish, "Timed out waiting for ViewLoadFinish on tab1");
    assert!(
        saw_a11y_tree,
        "Timed out waiting for ViewAccessibilityTreeReceived on tab1"
    );

    // 5. Verify synchronous ViewDescription and DestroyView work cleanly for both views
    for view_id in [tab1.view_id, tab2.view_id] {
        let desc = connection
            .send_sync(server::ViewDescription { view_id })
            .expect("ViewDescription");
        assert!(!desc.state.crash_overlay_active);
        connection.post(server::DestroyView { view_id }).expect("DestroyView");
    }

    drop(guard);
}

#[cfg(unix)]
#[test]
fn live_extension_popup_renders_and_initializes() {
    use libipc_rust::wire::File;
    use serde_json::json;
    use std::collections::HashMap;
    use std::os::fd::AsRawFd;
    use zendia_service::{ServiceConnection, spawn_service, verify_service_handshake};

    let Ok(hub_path) = find_hub_executable() else {
        eprintln!("hub_wire_roundtrip: skipping live extension popup test (ladybird-hub not built)");
        return;
    };

    let root = repo_root();
    let ext_server_path = [
        root.join("Zendia/target/release/zendia-extension-server"),
        root.join("Zendia/target/debug/zendia-extension-server"),
    ]
    .into_iter()
    .find(|p| p.is_file());
    let Some(ext_server_path) = ext_server_path else {
        eprintln!("hub_wire_roundtrip: skipping live extension popup test (zendia-extension-server not built)");
        return;
    };

    let fixture_dir = root
        .parent()
        .expect("workspace parent")
        .join("cgx-webext/Tests/Fixtures/storage-popup");
    if !fixture_dir.is_dir() {
        eprintln!("hub_wire_roundtrip: skipping live extension popup test (storage-popup fixture missing)");
        return;
    }

    // Spawn Hub
    let (hub_child, hub_socket) =
        spawn_hub(&hub_path, &["--temporary-profile".to_string()], default_test_ui_info()).expect("spawn ladybird-hub");
    let (hub_tx, hub_rx) = mpsc::channel();
    let hub_conn = HubConnection::new(hub_socket, move |incoming| {
        let _ = hub_tx.send(incoming);
    })
    .expect("HubConnection");

    // Spawn ExtensionServer with Hub embedder socket
    let spawned = spawn_service(&ext_server_path, &[], true).expect("spawn zendia-extension-server");
    let ext_child = spawned.child;
    let ext_hub_fd = spawned.embedder_hub_fd.expect("embedder Hub fd");

    struct BothGuard {
        hub_child: std::process::Child,
        ext_child: std::process::Child,
        hub_conn: std::sync::Arc<HubConnection>,
    }
    impl Drop for BothGuard {
        fn drop(&mut self) {
            self.hub_conn.shutdown();
            let _ = self.ext_child.kill();
            let _ = self.ext_child.wait();
            let _ = self.hub_child.kill();
            let _ = self.hub_child.wait();
        }
    }
    let _guard = BothGuard {
        hub_child,
        ext_child,
        hub_conn: std::sync::Arc::clone(&hub_conn),
    };

    let init = hub_conn.send_sync(server::Initialize).expect("Hub Initialize");
    let data_dir = String::from_utf8_lossy(&init.state.data_directory.0).into_owned();
    hub_conn
        .post(server::ConnectEmbedderChannel {
            name: Utf8String::from("extensions"),
            socket: File(ext_hub_fd),
        })
        .expect("ConnectEmbedderChannel");
    hub_conn.post(server::UiDidStart).expect("UiDidStart");

    let (ext_ev_tx, ext_ev_rx) = mpsc::channel();
    let ext_conn = ServiceConnection::start(
        spawned.ui_stream,
        "test-ext-ui",
        move |frame| {
            let _ = ext_ev_tx.send(frame.json);
        },
        || {},
    )
    .expect("attach ExtensionServer");
    verify_service_handshake(&ext_conn, "extension_server", 1).expect("ExtensionServer handshake");

    ext_conn
        .request_sync(
            json!({
                "op": "init",
                "dataDir": data_dir,
                "locale": "en-US",
                "loadExtensions": [],
                "autoAcceptPrompts": true,
            }),
            Vec::new(),
            Duration::from_secs(10),
        )
        .expect("ExtensionServer init");

    // Collect fixture files recursively
    fn collect_files(base: &Path, dir: &Path, out: &mut Vec<serde_json::Value>) {
        use std::fs;
        for entry in fs::read_dir(dir).expect("read_dir") {
            let entry = entry.expect("entry");
            let path = entry.path();
            if path.is_dir() {
                collect_files(base, &path, out);
            } else if path.is_file() {
                let rel = path
                    .strip_prefix(base)
                    .expect("strip_prefix")
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = fs::read(&path).expect("read fixture file");
                // Minimal base64 encoder to avoid extra dev-dep
                const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
                let mut b64 = String::with_capacity(bytes.len().div_ceil(3) * 4);
                for chunk in bytes.chunks(3) {
                    let b0 = chunk[0] as u32;
                    let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
                    let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
                    let n = (b0 << 16) | (b1 << 8) | b2;
                    b64.push(TABLE[((n >> 18) & 63) as usize] as char);
                    b64.push(TABLE[((n >> 12) & 63) as usize] as char);
                    b64.push(if chunk.len() > 1 {
                        TABLE[((n >> 6) & 63) as usize] as char
                    } else {
                        '='
                    });
                    b64.push(if chunk.len() > 2 {
                        TABLE[(n & 63) as usize] as char
                    } else {
                        '='
                    });
                }
                out.push(json!({ "path": rel, "data": b64 }));
            }
        }
    }
    let mut files = Vec::new();
    collect_files(&fixture_dir, &fixture_dir, &mut files);

    let installed = ext_conn
        .request_sync(
            json!({
                "op": "install_unpacked_files",
                "sourcePath": fixture_dir.to_string_lossy(),
                "files": files,
            }),
            Vec::new(),
            Duration::from_secs(10),
        )
        .expect("install_unpacked_files");
    eprintln!("ext install reply: {}", installed.json);
    let ext_id = installed
        .json
        .pointer("/data/id")
        .or_else(|| installed.json.pointer("/extension/id"))
        .or_else(|| installed.json.get("id"))
        .and_then(|v| v.as_str())
        .expect("installed extension id")
        .to_string();

    let click_reply = ext_conn
        .request_sync(
            json!({ "op": "action_clicked", "extensionId": ext_id, "tabId": 1 }),
            Vec::new(),
            Duration::from_secs(10),
        )
        .expect("action_clicked");
    eprintln!("action_clicked reply: {:?}", click_reply.json);
    let popup_url = click_reply
        .json
        .get("data")
        .and_then(|d| d.get("popup"))
        .or_else(|| click_reply.json.get("popup"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let popup_url = popup_url.unwrap_or_else(|| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Ok(ev) = ext_ev_rx.recv_timeout(Duration::from_millis(50)) {
                eprintln!("ext event before popup: {ev}");
                if ev.get("op").and_then(|v| v.as_str()) == Some("open_popup")
                    && let Some(url) = ev.get("popupUrl").and_then(|v| v.as_str())
                {
                    return url.to_string();
                }
            }
        }
        panic!("Did not receive popupUrl from ExtensionServer");
    });
    eprintln!("Opening extension popup URL: {popup_url}");

    // Create auxiliary popup view identically to Zendia's `create_extension_popup_view`
    let mut req = test_new_view_request();
    req.is_tab = false;
    let created = hub_conn
        .send_sync(server::CreateView { request: req })
        .expect("CreateView for popup");
    let view_id = created.view_id;

    ext_conn
        .request_sync(
            json!({ "op": "set_popup_view", "viewId": view_id, "isPopup": true }),
            Vec::new(),
            Duration::from_secs(5),
        )
        .expect("set_popup_view");

    hub_conn
        .post(server::ViewSetPresentsFromCpuMemory {
            view_id,
            presents_from_cpu_memory: true,
        })
        .expect("ViewSetPresentsFromCpuMemory");
    hub_conn
        .post(server::ViewSetViewport {
            view_id,
            size: Web_DevicePixelSize {
                width: 340,
                height: 280,
            },
            device_pixel_ratio: 1.0,
        })
        .expect("ViewSetViewport");
    hub_conn
        .post(server::ViewSetSystemVisibilityState {
            view_id,
            visibility_state: Web_HTML_VisibilityState::Visible,
        })
        .expect("ViewSetSystemVisibilityState");
    hub_conn
        .post(server::ViewLoad {
            view_id,
            url: Some(URL_URL::from_serialization(popup_url.clone())),
            history_behavior: Web_Bindings_NavigationHistoryBehavior::Auto,
        })
        .expect("ViewLoad popup");

    let mut backing_stores: HashMap<i32, SharedBitmap> = HashMap::new();
    let mut loaded = false;
    let mut saw_popup_size = false;
    let mut saw_popup_ready = false;
    let mut presented_non_blank = false;
    let mut probe_sent = false;
    let mut probe_reply: Option<String> = None;

    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        while let Ok(ev) = ext_ev_rx.try_recv() {
            if ev.get("op").and_then(|v| v.as_str()) == Some("popup_request") {
                match ev.get("name").and_then(|v| v.as_str()) {
                    Some("__ui.popupSize") => saw_popup_size = true,
                    Some("__ui.popupReady") => saw_popup_ready = true,
                    _ => {}
                }
            }
        }
        if loaded && saw_popup_ready && presented_non_blank && probe_reply.is_some() {
            break;
        }
        let incoming = match hub_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(incoming) => incoming,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => panic!("Hub reader closed"),
        };
        match incoming {
            Incoming::Disconnected => panic!("Hub disconnected unexpectedly during extension popup test"),
            Incoming::Message(msg) => match *msg {
                HubMessage::ViewWebContentCrashed(client::ViewWebContentCrashed { view_id: v, reason }) => {
                    panic!("Extension popup WebContent crashed (view {v}): {reason:?}");
                }
                HubMessage::ViewInstallBackingStores(client::ViewInstallBackingStores {
                    view_id: v,
                    bitmap_ids,
                    backing_stores: images,
                    ..
                }) if v == view_id => {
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
                }) if v == view_id => {
                    for (id, img) in bitmap_ids.into_iter().zip(images) {
                        if let Gfx_SharedImage::ShareableBitmap(Gfx_ShareableBitmap(Some(bmp))) = img {
                            backing_stores.insert(id, bmp);
                        }
                    }
                }
                HubMessage::ViewPresentBackingStore(present) if present.view_id == view_id => {
                    if let Some(bmp) = backing_stores.get(&present.bitmap_id) {
                        let len = bmp.size_in_bytes();
                        if len >= 4 {
                            // SAFETY: read-only mmap of Hub-owned shared bitmap, unmapped immediately.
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
                            eprintln!("Popup frame presented: {:?}, non_uniform={non_uniform}", bmp.size);
                            if non_uniform {
                                presented_non_blank = true;
                            }
                        }
                    }
                    // Hand the frame back as the UI does, or the engine paints no further one and the first,
                    // which can come before the page filled in, is all there is to judge.
                    hub_conn
                        .post(server::ReleaseBackingStore {
                            page_id: present.page_id,
                            bitmap_id: present.bitmap_id,
                        })
                        .expect("ReleaseBackingStore");
                }
                HubMessage::ViewLoadFinish(client::ViewLoadFinish { view_id: v, url, .. })
                    if v == view_id && url.as_str() == popup_url =>
                {
                    eprintln!("Popup ViewLoadFinish: {}", url.as_str());
                    loaded = true;
                    if !probe_sent {
                        probe_sent = true;
                        hub_conn
                            .post(server::ViewEmbedderMessage {
                                view_id,
                                request_id: 99,
                                world: Utf8String::from("test-probe"),
                                script: Utf8String::from(
                                    "JSON.stringify({ url: document.URL, text: document.body ? document.body.innerText : null, html: document.documentElement ? document.documentElement.outerHTML.slice(0, 400) : null, hasChrome: typeof chrome, hasBrowser: typeof browser, hasBridge: typeof __cgxBridge })",
                                ),
                            })
                            .expect("ViewEmbedderMessage");
                    }
                }
                HubMessage::ViewEmbedderReply(client::ViewEmbedderReply {
                    view_id: v,
                    request_id: 99,
                    result_json,
                    ..
                }) if v == view_id => {
                    let s = result_json.as_str().unwrap_or_default().to_string();
                    eprintln!("Popup DOM probe: {s}");
                    probe_reply = Some(s);
                }
                _ => {}
            },
        }
    }

    eprintln!(
        "Popup summary: loaded={loaded}, saw_popup_size={saw_popup_size}, saw_popup_ready={saw_popup_ready}, presented_non_blank={presented_non_blank}, probe={probe_reply:?}"
    );
    assert!(loaded, "Extension popup never finished loading {popup_url}");
    assert!(saw_popup_size, "Extension popup never reported popup_size");
    assert!(saw_popup_ready, "Extension popup never reported popup_ready");
    assert!(
        presented_non_blank,
        "Extension popup rendered only a blank uniform frame!"
    );
    let reply = probe_reply.expect("Popup DOM probe reply");
    assert!(
        reply.contains("Ticks so far:"),
        "Popup script did not populate DOM via chrome.storage/i18n: {reply}"
    );
}
