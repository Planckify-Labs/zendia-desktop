/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Ladybird, with a UI written in Rust with Freya. Like the Qt UI, it is a process of its own, which starts the Hub and
//! shows the views that live there.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[macro_use]
extern crate zendia_print;

use freya::prelude::*;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::*;
use libipc_rust::wire::Utf8String;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use zendia::hub_adapter::translation::{expand_preferred_languages_for_web, system_locale};
use zendia::single_instance::{self, RunningUi};
use zendia::ui::liquid_glass::appearance::GlassAppearance;
use zendia::ui::startup_notice::{self, StartupNotice};
use zendia::{browser, hub, settings};
use zendia_browser_core::profiles::{
    ActiveProfile, CliProfileFlags, StartupProfileDecision, default_registry_roots, hub_profile_id,
    resolve_startup_profile, set_active_profile,
};

/// Where compiled shaders are kept for the next start.
fn shader_cache_folder() -> Option<PathBuf> {
    #[cfg(windows)]
    let caches = zendia_browser_core::profiles::default_registry_roots().map(|(_, data_root)| data_root);
    #[cfg(not(windows))]
    let caches = std::env::var_os("XDG_CACHE_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cache")))
        .map(|caches| caches.join("zendia"));
    Some(caches?.join("shader-cache"))
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn to_hub_capture_auth(perm: zendia_browser_core::permissions::OsCapturePermission) -> WebView_CaptureAuthorization {
    match perm {
        zendia_browser_core::permissions::OsCapturePermission::Authorized => WebView_CaptureAuthorization::Authorized,
        zendia_browser_core::permissions::OsCapturePermission::Denied => WebView_CaptureAuthorization::Denied,
        zendia_browser_core::permissions::OsCapturePermission::NotDetermined => {
            WebView_CaptureAuthorization::NotDetermined
        }
    }
}

fn system_preferred_languages(locale: &str) -> Vec<Utf8String> {
    expand_preferred_languages_for_web(&[locale.to_string()])
        .into_iter()
        .map(Utf8String::from)
        .collect()
}

fn initial_interface_color_scheme() -> Web_CSS_PreferredColorScheme {
    let saved = zendia_browser_core::settings::browser_settings_profile_path()
        .and_then(|path| zendia_browser_core::settings::load_browser_settings(&path))
        .map(|s| s.theme_scheme.trim().to_ascii_lowercase());
    match saved.as_deref() {
        Some("dark") => Web_CSS_PreferredColorScheme::Dark,
        Some("light") => Web_CSS_PreferredColorScheme::Light,
        _ => match GlassAppearance::cached_desktop_prefers_dark().flatten() {
            Some(true) => Web_CSS_PreferredColorScheme::Dark,
            Some(false) => Web_CSS_PreferredColorScheme::Light,
            None => Web_CSS_PreferredColorScheme::Auto,
        },
    }
}

/// How long starting the Hub waits for the desktop's motion and contrast settings. Zero because `send_late_settings`
/// already updates Hub asynchronously as soon as the desktop probe returns, keeping boot off D-Bus / registry latency.
const DESKTOP_SETTINGS_WAIT: Duration = Duration::ZERO;

/// The desktop's settings, when they didn't come in time for the Hub's start.
type LateDesktopSettings = mpsc::Receiver<GlassAppearance>;
type OsProbesResult = (
    bool,
    Option<Core_GeolocationAuthorization>,
    Option<WebView_CaptureAuthorization>,
    Option<WebView_CaptureAuthorization>,
);
type LateOsProbes = mpsc::Receiver<OsProbesResult>;

/// Maximum time startup waits for system D-Bus / OS permission probes after GPU probing completes before continuing
/// with defaults and delivering the probe answers asynchronously to the Hub.
const OS_PROBES_WAIT: Duration = Duration::from_millis(250);

fn ui_info(locale: &str) -> (Hub_UIInfo, Option<LateDesktopSettings>, Option<LateOsProbes>) {
    let asked_at = Instant::now();
    let (answer, desktop_settings) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = answer.send(GlassAppearance::from_desktop());
    });
    // Run geolocation and OS capture permission checks concurrently with GPU probing so D-Bus / registry queries
    // overlap with Wayland/Vulkan/DXGI probing instead of adding serial boot latency, and bound our wait so a stalled
    // system bus can never hang startup.
    let (os_tx, os_rx) = mpsc::channel();
    std::thread::spawn(move || {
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
        let _ = os_tx.send((
            has_location_source,
            location_authorization,
            microphone_authorization,
            camera_authorization,
        ));
    });

    let gpu_info = freya_winit::probe_presentation_gpu();
    let ((has_location_source, location_authorization, microphone_authorization, camera_authorization), late_os_probes) =
        match os_rx.recv_timeout(OS_PROBES_WAIT) {
            Ok(res) => (res, None),
            Err(mpsc::RecvTimeoutError::Timeout) => ((false, None, None, None), Some(os_rx)),
            Err(mpsc::RecvTimeoutError::Disconnected) => ((false, None, None, None), None),
        };
    let presentation_gpu_device = gpu_info.as_ref().map(|info| Gfx_GpuDeviceIdentity {
        bytes: info.device_identity.to_vec(),
    });
    let presentation_render_node = gpu_info
        .as_ref()
        .and_then(|info| info.render_node)
        .map(|(major, minor)| Gfx_DrmRenderNode { major, minor });
    let presentation_drm_format_modifiers = gpu_info.map(|info| info.drm_format_modifiers).unwrap_or_default();
    let desktop = if DESKTOP_SETTINGS_WAIT.is_zero() {
        desktop_settings.try_recv().ok()
    } else {
        desktop_settings
            .recv_timeout(DESKTOP_SETTINGS_WAIT.saturating_sub(asked_at.elapsed()))
            .ok()
    };
    let late_settings = desktop.is_none().then_some(desktop_settings);
    let desktop = desktop.unwrap_or_default();
    let info = Hub_UIInfo {
        browser_shortcuts: Vec::new(),
        ui_font_family: None,
        system_font_family: None,
        interface_color_scheme: initial_interface_color_scheme(),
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
        // LibWeb paints overlay scrollbars without reserving layout gutters; auto-hide them when idle across all
        // platforms (matching upstream Qt UI's platform_scrollbars_always_shown = false) so they never sit permanently
        // over tight scroll containers like single-line code blocks.
        scrollbars_always_shown: false,
        supports_system_menu_bar: false,
        supports_vertical_tabs: false,
        supports_private_browsing_windows: true,
        supports_client_side_window_decorations: false,
        reports_scroll_momentum: false,
        scrolls_elastically: false,
        scrollbar_track_press_jumps: false,
        prefers_reduced_motion: desktop.reduce_motion,
        prefers_more_contrast: desktop.increase_contrast,
        preferred_languages: system_preferred_languages(locale),
        presentation_gpu_device,
        presentation_render_node,
        presentation_drm_format_modifiers,
    };
    (info, late_settings, late_os_probes)
}

/// Tells the Hub the desktop's settings once they come, if they aren't what it was started with.
fn send_late_settings(late_settings: LateDesktopSettings) {
    std::thread::spawn(move || {
        let Ok(desktop) = late_settings.recv() else {
            return;
        };
        let desktop_dark = GlassAppearance::cached_desktop_prefers_dark().flatten();
        hub::update_ui_info(|info| {
            let mut changed = false;
            if info.prefers_reduced_motion != desktop.reduce_motion {
                info.prefers_reduced_motion = desktop.reduce_motion;
                changed = true;
            }
            if info.prefers_more_contrast != desktop.increase_contrast {
                info.prefers_more_contrast = desktop.increase_contrast;
                changed = true;
            }
            if info.interface_color_scheme == Web_CSS_PreferredColorScheme::Auto
                && let Some(is_dark) = desktop_dark
            {
                info.interface_color_scheme = if is_dark {
                    Web_CSS_PreferredColorScheme::Dark
                } else {
                    Web_CSS_PreferredColorScheme::Light
                };
                changed = true;
            }
            changed
        });
    });
}

fn send_late_os_probes(late_os_probes: LateOsProbes) {
    std::thread::spawn(move || {
        let Ok((has_location_source, location_authorization, microphone_authorization, camera_authorization)) =
            late_os_probes.recv()
        else {
            return;
        };
        hub::update_ui_info(|info| {
            let mut changed = false;
            if info.has_location_source != has_location_source {
                info.has_location_source = has_location_source;
                changed = true;
            }
            if info.location_authorization != location_authorization {
                info.location_authorization = location_authorization;
                changed = true;
            }
            if info.microphone_authorization != microphone_authorization {
                info.microphone_authorization = microphone_authorization;
                changed = true;
            }
            if info.camera_authorization != camera_authorization {
                info.camera_authorization = camera_authorization;
                changed = true;
            }
            changed
        });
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
    /// The first link, file or download that this start is to open.
    link: Option<String>,
}

/// The Hub's options whose value is the argument after them (`BrowserArguments::add_options`), which is no link.
const HUB_OPTIONS_WITH_A_VALUE: [&str; 26] = [
    "--screenshot-delay",
    "--screenshot-path",
    "--window-width",
    "--window-height",
    "--device-pixel-ratio",
    "--certificate",
    "-C",
    "--replace-unresponsive-browser-from-before",
    "--stats-log-dir",
    "--profile-process",
    "--profile-tool",
    "--profile-output",
    "--webdriver-browser-path",
    "--max-site-request-servers",
    "--web-content-memory-limit",
    "--dns-server",
    "--dns-port",
    "--default-time-zone",
    "--resource-map",
    "--user-agent-preset",
    "--debug-process",
    "--content-blocker-list",
    "--forget-extension",
    "--disable-features",
    "--force-enable-features",
    "--proxy-autoconfig-url",
];

/// The first link or file among the arguments for the Hub.
fn first_link(hub_arguments: &[String]) -> Option<&String> {
    let mut only_links = false;
    let mut previous = "";
    for argument in hub_arguments {
        let is_value = HUB_OPTIONS_WITH_A_VALUE.contains(&previous);
        previous = argument;
        if only_links || (!is_value && !argument.starts_with('-') && !argument.is_empty()) {
            return Some(argument);
        }
        only_links = argument == "--";
    }
    None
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
    let link = first_link(&hub_arguments).or(downloads.first()).cloned();
    profile_flags.opens_link = link.is_some();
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
        link,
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

/// Carries what went wrong to the process that tells the user about it.
const CRASH_NOTICE_ENV: &str = "ZENDIA_CRASH_NOTICE";

/// What the Hub ends with when it found a browser on the profile whose Hub does not answer
/// (`WebView::BrowserProcess::unresponsive_browser_exit_status`).
const UNRESPONSIVE_BROWSER_EXIT_STATUS: i32 = 86;

/// How long a Hub that did not answer gets to end. It may still be waiting for the browser that has the profile.
const HUB_EXIT_TIMEOUT: Duration = Duration::from_secs(15);

fn reexec_with_profile(profile_path: &std::path::Path, passthrough: &[String]) -> ! {
    let mut arguments = vec![
        std::ffi::OsString::from("--profile-path"),
        profile_path.into(),
        "--skip-profile-picker".into(),
    ];
    arguments.extend(passthrough.iter().map(Into::into));
    reexec(arguments)
}

/// Starts this program anew in place of this process, which has used up the one event loop it can have.
fn reexec(arguments: impl IntoIterator<Item = std::ffi::OsString>) -> ! {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(err) => {
            eprintln!("zendia: unable to determine current executable for profile launch: {err}");
            std::process::exit(1);
        }
    };
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(arguments);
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

/// What became of asking the Hub to open the browser.
enum Launch {
    /// This process is the browser of the profile, with this Hub.
    Browser(std::process::Child),
    /// There is nothing left to do, as when the browser that is running took what we were asked to open.
    Done,
    /// The browser that has the profile does not answer. We know its UI unless that is from an older version.
    Unresponsive(Option<RunningUi>),
}

fn wait_for_exit(
    child: &mut std::process::Child,
    timeout: Duration,
) -> std::io::Result<Option<std::process::ExitStatus>> {
    let deadline = Instant::now() + timeout;
    loop {
        let status = child.try_wait()?;
        if status.is_some() || Instant::now() >= deadline {
            return Ok(status);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Whether the Hub may end well without a word to the browser that is running, as it does after printing its usage.
fn may_end_without_handover(hub_arguments: &[String]) -> bool {
    hub_arguments
        .iter()
        .take_while(|argument| *argument != "--")
        .any(|argument| matches!(argument.as_str(), "--help" | "--version") || argument.starts_with("--headless"))
}

fn connect_to_hub(cli: &ParsedCliArgs) -> Result<Launch, Box<dyn std::error::Error>> {
    let env_profile_dir = std::env::var_os("ZENDIA_PROFILE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let (config_root, data_root) = default_registry_roots().ok_or("unable to determine user profile directory")?;
    let decision = resolve_startup_profile(&cli.profile_flags, &config_root, &data_root, env_profile_dir.as_deref())
        .map_err(|msg| -> Box<dyn std::error::Error> { msg.into() })?;

    let mut hub_arguments = cli.hub_arguments.clone();
    let mut hub_extra_env: Vec<(&str, PathBuf)> = Vec::new();
    let mut temporary_zendia_override: Option<Option<PathBuf>> = None;
    let mut instance_directory = None;

    match decision {
        StartupProfileDecision::ShowPicker => {
            // `winit` allows only one `EventLoop` per process, so the standalone picker runs first and re-execs
            // Zendia directly into the selected profile (or exits 0 on Exit/Cancel).
            let link = cli.link.as_deref().map(zendia::ui::profiles::link_words);
            if let Some(chosen) = zendia::ui::profiles::run_startup_profile_picker(config_root, data_root, link) {
                reexec_with_profile(&chosen.path, &cli.picker_passthrough_args);
            }
            return Ok(Launch::Done);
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

            instance_directory = Some(active.zendia_dir.clone());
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
    let (info, late_settings, late_os_probes) = ui_info(&locale);
    let running_ui = instance_directory
        .as_deref()
        .filter(|_| !may_end_without_handover(&hub_arguments))
        .and_then(RunningUi::find);
    let (mut child, socket) = spawn_hub_with_env(&hub_path, &hub_arguments, info.clone(), &hub_extra_env)
        .map_err(|error| format!("{} could not be started: {error}", hub_path.display()))?;
    zendia::perf::mark("hub_spawned");
    // NB: Start readahead and GPU driver prewarm right after Hub spawns (never before, which saturates the block
    //     queue and delays Hub spawn by 60-85 ms on cold starts) and skip both when handing off to a live UI.
    if running_ui.is_none() {
        #[cfg(target_os = "linux")]
        zendia::read_ahead::start();
        #[cfg(target_os = "linux")]
        freya_winit::prewarm_gpu_driver();
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        zendia::idle_memory::release_memory_of_the_start();
    }

    let (sender, receiver) = async_channel::unbounded();
    let connection = HubConnection::new(socket, move |incoming| {
        let _ = sender.send_blocking(incoming);
    })?;

    // NB: The Hub can find that there is nothing for this UI to do, as when another browser has the profile and takes
    //     our URLs. It ends right away then.
    let state = match connection.send_sync(server::Initialize) {
        Ok(response) => response.state,
        Err(error) => {
            let Some(status) = wait_for_exit(&mut child, HUB_EXIT_TIMEOUT)? else {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the Hub does not answer".into());
            };
            if status.code() == Some(UNRESPONSIVE_BROWSER_EXIT_STATUS) {
                return Ok(Launch::Unresponsive(running_ui));
            }
            if status.success() {
                // NB: The Hub that is running takes a launch whether or not its UI is able to show it.
                return Ok(match running_ui {
                    Some(running_ui) if !running_ui.wait_for_answer() => Launch::Unresponsive(Some(running_ui)),
                    _ => Launch::Done,
                });
            }
            return Err(format!("the Hub did not start: {error} ({status})").into());
        }
    };
    if let Some(directory) = &instance_directory {
        single_instance::claim(directory, child.id());
    }

    if running_ui.is_some() {
        #[cfg(target_os = "linux")]
        zendia::read_ahead::start();
        #[cfg(target_os = "linux")]
        freya_winit::prewarm_gpu_driver();
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        zendia::idle_memory::release_memory_of_the_start();
    }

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
    hub::set_ui_info(info);
    hub::set_startup(hub::Startup {
        connection,
        incoming: receiver,
        settings: settings::Settings::from_json(&state.settings_json.0),
        // NB: The profile was open when somebody asked for its window, and isn't any more.
        initial_urls: state
            .urls
            .into_iter()
            .filter(|url| zendia_browser_core::stub::parse_show(url.as_str()).is_none())
            .collect(),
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
        send_late_settings(late_settings);
    }
    if let Some(late_os_probes) = late_os_probes {
        send_late_os_probes(late_os_probes);
    }
    Ok(Launch::Browser(child))
}

/// Asks whether to end the browser that has the profile and does not answer, and opens Zendia in its place if so.
fn offer_to_replace(running_ui: Option<RunningUi>, launch_time: std::time::SystemTime) -> ! {
    const MESSAGE: &str = "Zendia is already running with this profile, but it is not responding";
    eprintln!("zendia: {MESSAGE}");
    if !startup_notice::can_show() {
        exit_now(1);
    }
    let running_ui = std::sync::Arc::new(running_ui);
    let asked_about = std::sync::Arc::clone(&running_ui);
    let confirmed = startup_notice::show(StartupNotice::unresponsive(), move || {
        // NB: One that was only busy takes the launch after all, and then there is nothing to ask.
        asked_about
            .as_ref()
            .as_ref()
            .is_some_and(|running_ui| running_ui.has_answered() || !running_ui.is_running())
    });
    if !confirmed {
        let was_taken = running_ui.as_ref().as_ref().is_some_and(RunningUi::has_answered);
        exit_now(if was_taken { 0 } else { 1 });
    }
    if let Some(running_ui) = running_ui.as_ref()
        && !running_ui.end()
    {
        eprintln!("zendia: the Zendia that is running could not be closed");
        exit_now(1);
    }
    let mut arguments = Vec::new();
    // FIXME: Pass this on Windows as well, once the Hub can end an unresponsive browser there.
    if cfg!(not(windows)) {
        let milliseconds = launch_time
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        arguments.push(format!("--replace-unresponsive-browser-from-before={milliseconds}").into());
    }
    let replace_option = "--replace-unresponsive-browser-from-before=";
    arguments.extend(
        std::env::args_os()
            .skip(1)
            .filter(|argument| !argument.to_string_lossy().starts_with(replace_option)),
    );
    reexec(arguments)
}

/// Lets go of the profile and has a new process tell the user about a panic. This one cannot open another window, and
/// for as long as it lives, the Hub hands every launch to a UI that is no more.
fn report_crash(error: String) {
    eprintln!("zendia: stopped because of an error: {error}");
    zendia::log_crash_event("Crash", &error);
    if startup_notice::can_show()
        && let Ok(exe) = std::env::current_exe()
        && let Err(error) = std::process::Command::new(exe)
            .args(zendia::updater::current_relaunch_args())
            .env(CRASH_NOTICE_ENV, error)
            .spawn()
    {
        eprintln!("zendia: could not report the error: {error}");
    }
    exit_now(1)
}

/// Ends the process without running exit handlers. Graphics drivers register some and are then unloaded, and calling
/// one crashes the browser on its way out.
fn exit_now(status: i32) -> ! {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    #[cfg(unix)]
    // SAFETY: Nothing is left to do for this process: the profile is saved and its helpers have ended.
    unsafe {
        libc::_exit(status)
    }
    #[cfg(not(unix))]
    std::process::exit(status)
}

#[cfg(windows)]
fn log_windows_fatal_error(title: &str, detail: &str) {
    if let Some(base) = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(std::env::temp_dir()))
    {
        let log_dir = base.join("Zendia");
        let _ = std::fs::create_dir_all(&log_dir);
        let _ = std::fs::write(log_dir.join("startup-error.log"), format!("{title}\n\n{detail}\n"));
    }
}

#[cfg(windows)]
fn report_windows_fatal_error(title: &str, detail: &str) {
    log_windows_fatal_error(title, detail);
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let title_w: Vec<u16> = OsStr::new(title).encode_wide().chain(Some(0)).collect();
    let body_w: Vec<u16> = OsStr::new(detail).encode_wide().chain(Some(0)).collect();
    // SAFETY: Both strings are valid NUL-terminated UTF-16 buffers alive for the duration of MessageBoxW.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            body_w.as_ptr(),
            title_w.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn main() {
    #[cfg(target_os = "windows")]
    zendia_browser_core::notifications::init_windows_aumid();
    #[cfg(windows)]
    {
        let prev = std::panic::take_hook();
        let main_thread = std::thread::current().id();
        std::panic::set_hook(Box::new(move |info| {
            prev(info);
            // NB: `report_crash` tells the user about a panic of the event loop. A message box on this thread would
            //     keep the stopped browser on the profile for as long as it is open.
            if cfg!(not(debug_assertions)) && std::thread::current().id() == main_thread {
                log_windows_fatal_error("Zendia crashed", &info.to_string());
            } else {
                report_windows_fatal_error("Zendia crashed", &info.to_string());
            }
        }));
    }

    #[cfg(not(windows))]
    {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            zendia::log_crash_event("Panic", &info.to_string());
            prev(info);
        }));
    }

    // NB: A program that shares our process group may use the terminal while another job has it, which stops the whole
    //     group. We never read from the terminal, and what we print to it may be lost.
    #[cfg(unix)]
    // SAFETY: This is the only thread, and ignoring a signal runs no code of ours.
    unsafe {
        libc::signal(libc::SIGTTIN, libc::SIG_IGN);
        libc::signal(libc::SIGTTOU, libc::SIG_IGN);
    }

    zendia_browser_core::install_default_rustls_provider();
    zendia::perf::mark("main");
    zendia::setup_handoff::read_environment();
    if let Some(error) = std::env::var_os(CRASH_NOTICE_ENV) {
        // SAFETY: This is the only thread.
        unsafe { std::env::remove_var(CRASH_NOTICE_ENV) };
        if startup_notice::show(StartupNotice::crashed(&error.to_string_lossy()), || false) {
            reexec(std::env::args_os().skip(1));
        }
        exit_now(0);
    }

    if let Some(folder) = shader_cache_folder() {
        freya_winit::keep_shaders_in(folder, env!("CARGO_PKG_VERSION"));
    }
    // Start warming system FontMgr (Fontconfig / DirectWrite) and GPU loader (libvulkan / ANGLE)
    // immediately so they run completely in parallel with Hub process startup and IPC handshake.
    freya_winit::prewarm_startup();

    let launch_time = std::time::SystemTime::now();
    let cli = parse_cli_args();
    let mut hub_process = match connect_to_hub(&cli) {
        Ok(Launch::Browser(process)) => process,
        Ok(Launch::Done) => exit_now(0),
        Ok(Launch::Unresponsive(running_ui)) => offer_to_replace(running_ui, launch_time),
        Err(error) => {
            eprintln!("zendia: {error}");
            zendia::log_crash_event("Startup failed", &error.to_string());
            #[cfg(not(windows))]
            if startup_notice::can_show() {
                startup_notice::show(StartupNotice::failed_to_start(&error.to_string()), || false);
            }
            #[cfg(windows)]
            report_windows_fatal_error(
                "Zendia failed to start",
                &format!(
                    "Zendia could not start its browser engine:\n\n{error}\n\nDetails were saved to %LOCALAPPDATA%\\Zendia\\startup-error.log."
                ),
            );
            exit_now(1);
        }
    };

    // Start watching live desktop dark-mode changes on a dedicated thread only once this process is the browser owner
    // (not a handover launch).
    #[cfg(target_os = "linux")]
    let _ = std::thread::Builder::new()
        .name("zendia-dark-mode".to_owned())
        .spawn(GlassAppearance::watch_desktop_prefers_dark);

    // Pre-initialize BrowserRuntime (profile loads + async ExtensionServer boot) on a background thread right after
    // Hub is ready so it overlaps completely with winit / Vulkan / ANGLE window creation instead of blocking Frame 1.
    zendia::runtime::prewarm();
    zendia::ui::liquid_glass::glass::prewarm_shaders();

    // Touchpad pinch on X11, which winit doesn't read.
    zendia::ui::page::x11_pinch::start();

    // Cap Skia's per-window GPU resource cache to 64 MiB (down from Freya's 256 MiB default)
    // so UI windows do not hoard hundreds of megabytes of stale glyph/texture caches.
    let mut launch_config = LaunchConfig::new()
        .with_gpu_resource_cache_limit(64 * 1024 * 1024)
        .with_plugin(zendia::frames::DriverChangePlugin);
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
                zendia::ui::page::gestures::emit_double_tap_gesture(zendia::ui::page::gestures::RawDoubleTapGesture {
                    cursor,
                    modifiers,
                });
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
            .with_locked_pointer_motion_handler(|window_id, delta, scale_factor| {
                zendia::ui::page::surface_store::dispatch_locked_pointer_motion(window_id, delta, scale_factor);
            })
            .with_locked_pointer_mouse_input_handler(|window_id, button, is_pressed| {
                zendia::ui::page::surface_store::dispatch_locked_pointer_mouse_input(window_id, button, is_pressed);
            })
            .with_locked_pointer_wheel_handler(|window_id, delta, source, phase, scale_factor| {
                zendia::ui::page::surface_store::dispatch_locked_pointer_wheel(
                    window_id,
                    delta,
                    source,
                    phase,
                    scale_factor,
                );
            })
            .with_panic_handler(report_crash)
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
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    if matches!(hub_process.try_wait(), Ok(None)) {
        eprintln!("zendia: the Hub did not exit after its connection closed; stopping it");
        let _ = hub_process.kill();
        let _ = hub_process.wait();
    }
    zendia::perf::mark("hub_stopped");

    if let Some(relaunch) = zendia::updater::take_pending_relaunch() {
        // On Windows the new version's setup does the rest, once this process has ended.
        #[cfg(target_os = "windows")]
        if let Some(setup) = relaunch.windows_setup.as_ref() {
            use zendia_browser_core::updater::windows_update_args;
            let args = windows_update_args(std::process::id(), &relaunch.executable, &relaunch.args);
            // NB: Not from Zendia's folder, which the setup replaces.
            match std::process::Command::new(setup)
                .args(args)
                .current_dir(std::env::temp_dir())
                .spawn()
            {
                Ok(_) => std::process::exit(0),
                // The click shouldn't just close the browser: it opens again, as it was.
                Err(err) => eprintln!("zendia: failed to start the setup {}: {err}", setup.display()),
            }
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
    exit_now(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_link_is_neither_an_option_nor_its_value() {
        let first = |arguments: &[&str]| {
            let arguments: Vec<String> = arguments.iter().map(|argument| argument.to_string()).collect();
            first_link(&arguments).cloned()
        };
        assert_eq!(first(&[]), None);
        assert_eq!(first(&["--new-window", ""]), None);
        assert_eq!(first(&["--window-width", "900"]), None);
        assert_eq!(
            first(&[
                "--window-width",
                "900",
                "https://bakery.example/",
                "https://other.example/"
            ])
            .as_deref(),
            Some("https://bakery.example/")
        );
        assert_eq!(first(&["--", "-notes.html"]).as_deref(), Some("-notes.html"));
    }
}
