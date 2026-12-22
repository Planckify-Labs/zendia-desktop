/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Ladybird, with a UI written in Rust with Freya. Like the Qt UI, it is a process of its own, which starts the Hub and
//! shows the views that live there.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use freya::prelude::*;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::*;
use libipc_rust::wire::Utf8String;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use zendia::ui::liquid_glass::appearance::GlassAppearance;
use zendia::{browser, hub, settings};
use zendia_browser_core::profiles::{
    ActiveProfile, CliProfileFlags, StartupProfileDecision, default_registry_roots, hub_profile_id,
    resolve_startup_profile, set_active_profile,
};

fn system_locale() -> String {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
        let mut buf = [0u16; 85];
        let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        if len > 1 {
            let tag = String::from_utf16_lossy(&buf[..(len as usize - 1)]).trim().to_string();
            if !tag.is_empty() {
                return tag;
            }
        }
    }
    std::env::var("LANG")
        .ok()
        .and_then(|lang| lang.split('.').next().map(|tag| tag.replace('_', "-")))
        .filter(|tag| !tag.is_empty() && tag != "C" && tag != "POSIX")
        .unwrap_or_else(|| "en-US".to_string())
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn to_hub_capture_auth(
    perm: zendia_browser_core::permissions::OsCapturePermission,
) -> WebView_CaptureAuthorization {
    match perm {
        zendia_browser_core::permissions::OsCapturePermission::Authorized => WebView_CaptureAuthorization::Authorized,
        zendia_browser_core::permissions::OsCapturePermission::Denied => WebView_CaptureAuthorization::Denied,
        zendia_browser_core::permissions::OsCapturePermission::NotDetermined => {
            WebView_CaptureAuthorization::NotDetermined
        }
    }
}

/// How long starting the Hub waits for the desktop's motion and contrast settings. The Hub is told of later answers.
const DESKTOP_SETTINGS_WAIT: Duration = Duration::from_millis(100);

/// The desktop's settings, when they didn't come in time for the Hub's start.
type LateDesktopSettings = mpsc::Receiver<GlassAppearance>;

fn ui_info(locale: &str) -> (Hub_UIInfo, Option<LateDesktopSettings>) {
    let asked_at = Instant::now();
    let (answer, desktop_settings) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = answer.send(GlassAppearance::from_desktop());
    });
    let has_location_source = zendia_browser_core::geolocation::is_platform_geolocation_available();
    let location_authorization = has_location_source.then(|| {
        match zendia_browser_core::permissions::check_os_capture_permission(
            zendia_browser_core::permissions::OsCaptureKind::Location,
        ) {
            zendia_browser_core::permissions::OsCapturePermission::Denied => Core_GeolocationAuthorization::Denied,
            _ => Core_GeolocationAuthorization::Authorized,
        }
    });
    #[cfg(target_os = "windows")]
    let (microphone_authorization, camera_authorization) = (
        Some(to_hub_capture_auth(
            zendia_browser_core::permissions::check_os_capture_permission(
                zendia_browser_core::permissions::OsCaptureKind::Microphone,
            ),
        )),
        Some(to_hub_capture_auth(
            zendia_browser_core::permissions::check_os_capture_permission(
                zendia_browser_core::permissions::OsCaptureKind::Camera,
            ),
        )),
    );
    #[cfg(target_os = "linux")]
    let (microphone_authorization, camera_authorization) = (
        None,
        zendia_browser_core::permissions::is_running_in_flatpak().then(|| {
            to_hub_capture_auth(zendia_browser_core::permissions::check_os_capture_permission(
                zendia_browser_core::permissions::OsCaptureKind::Camera,
            ))
        }),
    );
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let (microphone_authorization, camera_authorization) = (None, None);

    let gpu_info = freya_winit::probe_presentation_gpu();
    let presentation_gpu_device = gpu_info.as_ref().map(|info| Gfx_GpuDeviceIdentity {
        bytes: info.device_identity.to_vec(),
    });
    let presentation_render_node = gpu_info
        .as_ref()
        .and_then(|info| info.render_node)
        .map(|(major, minor)| Gfx_DrmRenderNode { major, minor });
    let presentation_drm_format_modifiers = gpu_info.map(|info| info.drm_format_modifiers).unwrap_or_default();
    let desktop = desktop_settings
        .recv_timeout(DESKTOP_SETTINGS_WAIT.saturating_sub(asked_at.elapsed()))
        .ok();
    let late_settings = desktop.is_none().then_some(desktop_settings);
    let desktop = desktop.unwrap_or_default();
    let info = Hub_UIInfo {
        browser_shortcuts: Vec::new(),
        ui_font_family: None,
        system_font_family: None,
        interface_color_scheme: Web_CSS_PreferredColorScheme::Auto,
        supports_picture_in_picture: true,
        has_location_source,
        has_translator: true,
        has_spell_checker: true,
        spell_checker_learns_for_every_tag: true,
        spell_checker_can_suggest: false,
        microphone_authorization,
        camera_authorization,
        location_authorization,
        supports_selection_clipboard: false,
        scrollbars_always_shown: !cfg!(target_os = "macos"),
        supports_system_menu_bar: false,
        supports_vertical_tabs: false,
        supports_private_browsing_windows: true,
        supports_client_side_window_decorations: false,
        reports_scroll_momentum: false,
        scrolls_elastically: false,
        scrollbar_track_press_jumps: false,
        prefers_reduced_motion: desktop.reduce_motion,
        prefers_more_contrast: desktop.increase_contrast,
        preferred_languages: vec![Utf8String::from(locale)],
        presentation_gpu_device,
        presentation_render_node,
        presentation_drm_format_modifiers,
    };
    (info, late_settings)
}

/// Tells the Hub the desktop's settings once they come, if they aren't what it was started with.
fn send_late_settings(late_settings: LateDesktopSettings, mut info: Hub_UIInfo) {
    std::thread::spawn(move || {
        let Ok(desktop) = late_settings.recv() else {
            return;
        };
        let started_with = (info.prefers_reduced_motion, info.prefers_more_contrast);
        if (desktop.reduce_motion, desktop.increase_contrast) != started_with {
            info.prefers_reduced_motion = desktop.reduce_motion;
            info.prefers_more_contrast = desktop.increase_contrast;
            hub::connection().post_or_log(server::UiInfoChanged { info });
        }
    });
}

struct ParsedCliArgs {
    load_extensions: Vec<String>,
    auto_accept_extension_prompts: bool,
    profile_flags: CliProfileFlags,
    /// Non-profile CLI arguments forwarded to Hub (URLs, `--private-window`, etc.).
    hub_arguments: Vec<String>,
    /// Original non-profile arguments forwarded when the startup Profile Picker re-execs Zendia.
    picker_passthrough_args: Vec<String>,
}

fn looks_like_url_or_flag(arg: &str) -> bool {
    arg.starts_with('-') || arg.contains("://") || arg.starts_with("about:") || arg.starts_with("file:")
}

fn parse_cli_args() -> ParsedCliArgs {
    let mut load_extensions = Vec::new();
    let mut auto_accept_extension_prompts = false;
    let mut profile_flags = CliProfileFlags::default();
    let mut hub_arguments = Vec::new();
    let mut picker_passthrough_args = Vec::new();

    // `--download <url>` (any number) with `--folder D`, `--queue Q` or `--later`: handed to the running Zendia (or
    // this one) as download addresses it takes instead of opening tabs.
    let mut downloads: Vec<String> = Vec::new();
    let (mut folder, mut queue, mut later) = (None::<String>, None::<String>, false);
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let mut idx = 0;
    while idx < raw_args.len() {
        let arg = &raw_args[idx];
        idx += 1;

        if arg == "--ProfileManager" || arg == "--profile-manager" || arg == "-ProfileManager" {
            profile_flags.open_profile_manager = true;
            continue;
        }
        if arg == "-P" {
            if let Some(next) = raw_args.get(idx)
                && !looks_like_url_or_flag(next)
            {
                profile_flags.profile_name = Some(next.clone());
                idx += 1;
            } else {
                profile_flags.open_profile_manager = true;
            }
            continue;
        }
        if arg == "--profile" {
            if let Some(next) = raw_args.get(idx) {
                profile_flags.profile_name = Some(next.clone());
                idx += 1;
            }
            continue;
        }
        if let Some(name) = arg.strip_prefix("--profile=") {
            if !name.is_empty() {
                profile_flags.profile_name = Some(name.to_string());
            }
            continue;
        }
        if arg == "--profile-path" || arg == "-profile" {
            if let Some(next) = raw_args.get(idx) {
                profile_flags.profile_path = Some(PathBuf::from(next));
                idx += 1;
            }
            continue;
        }
        if let Some(path) = arg.strip_prefix("--profile-path=") {
            if !path.is_empty() {
                profile_flags.profile_path = Some(PathBuf::from(path));
            }
            continue;
        }
        if arg == "--temporary-profile" {
            profile_flags.temporary_profile = true;
            continue;
        }
        if arg == "--skip-profile-picker" {
            profile_flags.skip_profile_picker = true;
            continue;
        }

        if arg == "--download" {
            if let Some(url) = raw_args.get(idx) {
                downloads.push(url.clone());
                picker_passthrough_args.push(arg.clone());
                picker_passthrough_args.push(url.clone());
                idx += 1;
            }
            continue;
        }
        if let Some(url) = arg.strip_prefix("--download=") {
            downloads.push(url.to_string());
            picker_passthrough_args.push(arg.clone());
            continue;
        }
        if arg == "--folder" {
            if let Some(val) = raw_args.get(idx) {
                folder = Some(val.clone());
                picker_passthrough_args.push(arg.clone());
                picker_passthrough_args.push(val.clone());
                idx += 1;
            }
            continue;
        }
        if arg == "--queue" {
            if let Some(val) = raw_args.get(idx) {
                queue = Some(val.clone());
                picker_passthrough_args.push(arg.clone());
                picker_passthrough_args.push(val.clone());
                idx += 1;
            }
            continue;
        }
        if arg == "--later" {
            later = true;
            picker_passthrough_args.push(arg.clone());
            continue;
        }
        if arg == "--start" {
            continue;
        }
        if arg == "--load-extension" {
            if let Some(path) = raw_args.get(idx) {
                if !path.is_empty() {
                    load_extensions.push(path.clone());
                    picker_passthrough_args.push(arg.clone());
                    picker_passthrough_args.push(path.clone());
                }
                idx += 1;
            }
            continue;
        }
        if let Some(path) = arg.strip_prefix("--load-extension=") {
            if !path.is_empty() {
                load_extensions.push(path.to_string());
                picker_passthrough_args.push(arg.clone());
            }
            continue;
        }
        if arg == "--auto-accept-extension-prompts" {
            auto_accept_extension_prompts = true;
            picker_passthrough_args.push(arg.clone());
            continue;
        }

        hub_arguments.push(arg.clone());
        picker_passthrough_args.push(arg.clone());
    }

    let folder = folder.map(|f| {
        // A relative folder is the shell's, not the running browser's.
        let p = PathBuf::from(&f);
        if p.is_absolute() {
            f
        } else {
            std::env::current_dir()
                .map(|d| d.join(p).to_string_lossy().into_owned())
                .unwrap_or(f)
        }
    });
    for url in downloads {
        hub_arguments.push(zendia_browser_core::stub::handover_address(
            &url,
            folder.as_deref(),
            queue.as_deref(),
            later,
        ));
    }

    ParsedCliArgs {
        load_extensions,
        auto_accept_extension_prompts,
        profile_flags,
        hub_arguments,
        picker_passthrough_args,
    }
}

fn build_relaunch_args(profile_args: &[String], cli: &ParsedCliArgs) -> Vec<String> {
    let mut args = Vec::from(profile_args);
    args.push("--skip-profile-picker".to_string());
    for ext in &cli.load_extensions {
        args.push("--load-extension".to_string());
        args.push(ext.clone());
    }
    if cli.auto_accept_extension_prompts {
        args.push("--auto-accept-extension-prompts".to_string());
    }
    args
}

fn reexec_with_profile(profile_path: &std::path::Path, passthrough: &[String]) -> ! {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(err) => {
            eprintln!("zendia: unable to determine current executable for profile launch: {err}");
            std::process::exit(1);
        }
    };
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("--profile-path")
        .arg(profile_path)
        .arg("--skip-profile-picker")
        .args(passthrough);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        eprintln!("zendia: failed to exec {}: {err}", exe.display());
        std::process::exit(1);
    }
    #[cfg(not(unix))]
    {
        match cmd.spawn() {
            Ok(_) => std::process::exit(0),
            Err(err) => {
                eprintln!("zendia: failed to launch {}: {err}", exe.display());
                std::process::exit(1);
            }
        }
    }
}

fn connect_to_hub(cli: &ParsedCliArgs) -> Result<Option<std::process::Child>, Box<dyn std::error::Error>> {
    let env_profile_dir = std::env::var_os("ZENDIA_PROFILE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let (config_root, data_root) = default_registry_roots().ok_or("unable to determine user profile directory")?;
    let decision = resolve_startup_profile(&cli.profile_flags, &config_root, &data_root, env_profile_dir.as_deref())
        .map_err(|msg| -> Box<dyn std::error::Error> { msg.into() })?;

    let mut hub_arguments = cli.hub_arguments.clone();
    let mut hub_extra_env: Vec<(&str, PathBuf)> = Vec::new();
    let mut temporary_zendia_override: Option<Option<PathBuf>> = None;

    match decision {
        StartupProfileDecision::ShowPicker => {
            // `winit` allows only one `EventLoop` per process, so the standalone picker runs first and re-execs
            // Zendia directly into the selected profile (or exits 0 on Exit/Cancel).
            if let Some(chosen) = zendia::ui::profiles::run_startup_profile_picker(config_root, data_root) {
                reexec_with_profile(&chosen.path, &cli.picker_passthrough_args);
            }
            return Ok(None);
        }
        StartupProfileDecision::LaunchProfile(active) => {
            let root_dir = active.root_dir.clone();
            let root_str = root_dir.to_string_lossy().into_owned();
            let hub_id = hub_profile_id(&root_dir);
            let engine_root = root_dir.join("engine");
            let engine_cfg = engine_root.join("config");
            let engine_data = engine_root.join("data");
            let engine_cache = engine_root.join("cache");
            let _ = std::fs::create_dir_all(&engine_cfg);
            let _ = std::fs::create_dir_all(&engine_data);
            let _ = std::fs::create_dir_all(&engine_cache);

            set_active_profile(active);
            // Pass `--profile <short-id>` + per-profile XDG_{CONFIG,DATA,CACHE}_HOME to Hub so all engine state lives
            // under `<profile_root>/engine/` while Hub's Unix socket stays in short `$XDG_RUNTIME_DIR/Ladybird/Profiles/<id>`.
            hub_arguments.push("--profile".to_string());
            hub_arguments.push(hub_id);
            hub_extra_env.push(("XDG_CONFIG_HOME", engine_cfg.clone()));
            hub_extra_env.push(("XDG_DATA_HOME", engine_data.clone()));
            hub_extra_env.push(("XDG_CACHE_HOME", engine_cache));
            #[cfg(windows)]
            {
                hub_extra_env.push(("APPDATA", engine_cfg));
                hub_extra_env.push(("LOCALAPPDATA", engine_data));
            }
            zendia::updater::set_relaunch_args(build_relaunch_args(&["--profile-path".to_string(), root_str], cli));
        }
        StartupProfileDecision::LaunchTemporary { zendia_dir_override } => {
            temporary_zendia_override = Some(zendia_dir_override);
            hub_arguments.push("--temporary-profile".to_string());
            zendia::updater::set_relaunch_args(build_relaunch_args(&["--temporary-profile".to_string()], cli));
        }
    }

    let hub_path = find_hub_executable()?;
    #[cfg(windows)]
    {
        let has_cert_arg = hub_arguments
            .iter()
            .any(|a| a == "--certificate" || a == "-C" || a.starts_with("--certificate="));
        if !has_cert_arg && let Some(prefix) = hub_path.parent().and_then(std::path::Path::parent) {
            let cacert = prefix.join("share").join("Lagom").join("cacert.pem");
            if cacert.is_file() {
                hub_arguments.push(format!("--certificate={}", cacert.display()));
            }
        }
    }
    let locale = system_locale();
    // NB: The Hub takes the same arguments as the Qt UI does, such as the URLs to open and the profile to use.
    let (info, late_settings) = ui_info(&locale);
    let (mut child, socket) = spawn_hub_with_env(&hub_path, &hub_arguments, info.clone(), &hub_extra_env)?;
    zendia::perf::mark("hub_spawned");

    let (sender, receiver) = async_channel::unbounded();
    let connection = HubConnection::new(socket, move |incoming| {
        let _ = sender.send_blocking(incoming);
    })?;

    // NB: The Hub can find that there is nothing for this UI to do, as when another browser has the profile and takes
    //     our URLs. It ends right away then.
    let state = match connection.send_sync(server::Initialize) {
        Ok(response) => response.state,
        Err(error) => {
            let status = child.wait()?;
            if status.success() {
                return Ok(None);
            }
            return Err(format!("the Hub did not start: {error} ({status})").into());
        }
    };

    zendia::perf::mark("hub_ready");

    let data_directory = PathBuf::from(String::from_utf8_lossy(&state.data_directory.0).into_owned());
    let config_directory = PathBuf::from(String::from_utf8_lossy(&state.config_directory.0).into_owned());
    let crash_report_directory = PathBuf::from(String::from_utf8_lossy(&state.crash_report_directory.0).into_owned());

    if let Some(override_dir) = temporary_zendia_override {
        let root_dir = config_directory.parent().unwrap_or(&config_directory).to_path_buf();
        // A temporary profile keeps the engine's data in a throwaway place, and Zendia's own files in
        // `$ZENDIA_PROFILE_DIR` or else the pre-profiles `$XDG_CONFIG_HOME/zendia`, which no profile uses any more (it
        // only seeds the first one): scripts and tests prepare their settings there, and real profiles stay untouched.
        let zendia_dir = override_dir
            .or_else(zendia_browser_core::profiles::legacy_config_dir)
            .unwrap_or_else(|| config_directory.join("zendia"));
        let _ = std::fs::create_dir_all(&zendia_dir);
        set_active_profile(ActiveProfile {
            id: "temporary".to_string(),
            name: "Temporary".to_string(),
            root_dir,
            zendia_dir,
            temporary: true,
        });
    }

    let user_agent = state.user_agent.as_str().unwrap_or_default().to_string();
    let navigator_compatibility_mode = match state.navigator_compatibility_mode {
        Web_NavigatorCompatibilityMode::Chrome => zendia_browser_core::devtools::NavigatorCompatMode::Chrome,
        Web_NavigatorCompatibilityMode::Gecko => zendia_browser_core::devtools::NavigatorCompatMode::Gecko,
        Web_NavigatorCompatibilityMode::WebKit => zendia_browser_core::devtools::NavigatorCompatMode::WebKit,
    };
    hub::set_startup(hub::Startup {
        connection,
        incoming: receiver,
        settings: settings::Settings::from_json(&state.settings_json.0),
        initial_urls: state.urls,
        initial_downloads: state.downloads,
        user_agent,
        data_directory,
        config_directory,
        crash_report_directory,
        devtools_enabled: state.devtools_enabled,
        devtools_port: state.devtools_port,
        navigator_compatibility_mode,
        scripting_enabled: state.scripting_enabled,
        blocks_pop_ups: state.blocks_pop_ups,
        locale,
        load_extensions: cli.load_extensions.clone(),
        auto_accept_extension_prompts: cli.auto_accept_extension_prompts,
    });
    if let Some(late_settings) = late_settings {
        send_late_settings(late_settings, info);
    }
    Ok(Some(child))
}

#[cfg(windows)]
fn report_windows_fatal_error(title: &str, detail: &str) {
    if let Some(base) = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(std::env::temp_dir()))
    {
        let log_dir = base.join("Zendia");
        let _ = std::fs::create_dir_all(&log_dir);
        let _ = std::fs::write(log_dir.join("startup-error.log"), format!("{title}\n\n{detail}\n"));
    }
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let title_w: Vec<u16> = OsStr::new(title).encode_wide().chain(Some(0)).collect();
    let body_w: Vec<u16> = OsStr::new(detail).encode_wide().chain(Some(0)).collect();
    // SAFETY: Both strings are valid NUL-terminated UTF-16 buffers alive for the duration of MessageBoxW.
    unsafe {
        MessageBoxW(std::ptr::null_mut(), body_w.as_ptr(), title_w.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

fn main() {
    #[cfg(target_os = "windows")]
    zendia_browser_core::notifications::init_windows_aumid();
    #[cfg(windows)]
    {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            prev(info);
            report_windows_fatal_error("Zendia crashed", &info.to_string());
        }));
    }

    zendia::perf::mark("main");
    let cli = parse_cli_args();
    let mut hub_process = match connect_to_hub(&cli) {
        Ok(Some(process)) => process,
        Ok(None) => return,
        Err(error) => {
            eprintln!("zendia: {error}");
            #[cfg(windows)]
            report_windows_fatal_error(
                "Zendia failed to start",
                &format!("Zendia could not start its browser engine:\n\n{error}\n\nDetails were saved to %LOCALAPPDATA%\\Zendia\\startup-error.log."),
            );
            std::process::exit(1);
        }
    };

    // Touchpad pinch on X11, which winit doesn't read.
    zendia::ui::page::x11_pinch::start();

    let mut launch_config = LaunchConfig::new();
    if zendia::perf::enabled() {
        launch_config = launch_config.with_plugin(zendia::perf::PerfPlugin::default());
    }
    launch(
        launch_config
            .with_pinch_handler(|delta, phase, cursor, modifiers| {
                zendia::ui::page::gestures::dispatch_pinch_gesture_immediate(
                    zendia::ui::page::gestures::RawPinchGesture {
                        delta,
                        phase,
                        cursor,
                        cursor_is_physical: false,
                        modifiers,
                    },
                );
            })
            .with_double_tap_handler(|cursor, modifiers| {
                zendia::ui::page::gestures::emit_double_tap_gesture(
                    zendia::ui::page::gestures::RawDoubleTapGesture { cursor, modifiers },
                );
            })
            .with_vertical_swipe_handler(|direction_up, cursor, modifiers| {
                zendia::ui::page::gestures::emit_vertical_swipe_gesture(
                    zendia::ui::page::gestures::RawVerticalSwipeGesture {
                        direction_up,
                        cursor,
                        modifiers,
                    },
                );
            })
            .with_external_dnd_handler(|event| {
                zendia::ui::dnd::emit_external_dnd(event);
            })
            .with_outgoing_drag_status_handler(|status| {
                zendia::ui::dnd::emit_outgoing_drag_status(status);
            })
            .with_ime_handler(|event| {
                zendia::page_a11y::emit_ime_event(event);
            })
            .with_accessibility_lifecycle_handler(|window_id, active| {
                zendia::page_a11y::emit_a11y_lifecycle(window_id, active);
            })
            .with_page_accessibility_action_handler(|event| {
                zendia::page_a11y::emit_page_a11y_action(event);
            })
            .with_display_metadata_handler(|_window_id, display_id, refresh_rate_fps| {
                zendia::runtime::notify_display_metadata(display_id, refresh_rate_fps);
            })
            .with_modifiers_handler(|window_id, modifiers| {
                zendia::ui::page::surface_store::update_os_window_modifiers(window_id, modifiers);
            })
            .with_window(browser::primary_window_config()),
    );

    zendia::perf::mark("windows_closed");

    // Cleanly flush profile state and stop background services now that every OS window has closed.
    browser::shutdown_runtime();
    zendia::perf::mark("services_stopped");

    // NB: The Hub ends by itself once its connection to the UI closes, but that connection lives in a static for as
    //     long as this process does: close it, then wait. A Hub that is still there after 5 s is stopped.
    hub::connection().shutdown();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while matches!(hub_process.try_wait(), Ok(None)) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if matches!(hub_process.try_wait(), Ok(None)) {
        eprintln!("zendia: the Hub did not exit after its connection closed; stopping it");
        let _ = hub_process.kill();
        let _ = hub_process.wait();
    }
    zendia::perf::mark("hub_stopped");

    if let Some(relaunch) = zendia::updater::take_pending_relaunch() {
        #[cfg(target_os = "windows")]
        if let Some(msi_path) = relaunch.msi_installer.as_ref() {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            let pid = std::process::id();
            let script_path = std::env::temp_dir().join(format!("zendia-apply-update-{pid}.ps1"));
            let script = zendia_browser_core::updater::build_windows_msi_update_script(
                pid,
                msi_path,
                &relaunch.executable,
                &relaunch.args,
                &script_path,
            );
            if let Err(err) = std::fs::write(&script_path, script) {
                eprintln!("zendia: failed to write Windows updater script {}: {err}", script_path.display());
                std::process::exit(1);
            }
            if let Err(err) = std::process::Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-WindowStyle",
                    "Hidden",
                    "-File",
                ])
                .arg(&script_path)
                .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
                .spawn()
            {
                eprintln!("zendia: failed to spawn Windows MSI updater: {err}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }

        let mut cmd = std::process::Command::new(&relaunch.executable);
        cmd.args(&relaunch.args).env("ZENDIA_RESTORE_SESSION_ONCE", "1");
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let err = cmd.exec();
            eprintln!(
                "zendia: failed to relaunch updated binary {}: {err}",
                relaunch.executable.display()
            );
            std::process::exit(1);
        }
        #[cfg(not(unix))]
        {
            if let Err(err) = cmd.spawn() {
                eprintln!(
                    "zendia: failed to relaunch updated binary {}: {err}",
                    relaunch.executable.display()
                );
                std::process::exit(1);
            }
            std::process::exit(0);
        }
    }
}
