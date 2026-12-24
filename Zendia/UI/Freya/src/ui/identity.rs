/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What the window system knows a Zendia window by. Every window is made with [`window_config`], so that none of them
//! shows up in a taskbar, dock or switcher without Zendia's icon.

use freya::prelude::*;

/// [`WindowConfig::new_app`], with Zendia's application id and icon.
pub fn window_config(app: impl App + 'static) -> WindowConfig {
    // Wayland finds the icon through the `.desktop` entry of this name; X11 takes it as `WM_CLASS`.
    let config = WindowConfig::new_app(app).with_app_id(zendia_browser_core::desktop::app_id());
    with_window_icons(config)
}

fn png_icon() -> freya::winit::window::Icon {
    static ICON: std::sync::OnceLock<freya::winit::window::Icon> = std::sync::OnceLock::new();
    ICON.get_or_init(|| LaunchConfig::window_icon(include_bytes!("../../../../Base/res/brand/zendia-128.png")))
        .clone()
}

#[cfg(not(windows))]
fn with_window_icons(config: WindowConfig) -> WindowConfig {
    config.with_icon(png_icon())
}

/// Windows has a small icon for the title bar and a large one for the taskbar and Alt+Tab, and `winit` sets neither by
/// itself. Both come from the executable's resource (`build.rs`), which holds a drawing for each size.
#[cfg(windows)]
fn with_window_icons(config: WindowConfig) -> WindowConfig {
    use freya::winit::dpi::PhysicalSize;
    use freya::winit::platform::windows::IconExtWindows;
    use freya::winit::window::Icon;

    let resource = |size| Icon::from_resource(1, Some(PhysicalSize::new(size, size))).unwrap_or_else(|_| png_icon());
    config.with_icon(resource(32)).with_taskbar_icon(resource(256))
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_window_is_made_here() {
        let mut directories = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
        let mut offenders = Vec::new();
        while let Some(directory) = directories.pop() {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    directories.push(path);
                } else if path.extension().is_some_and(|extension| extension == "rs")
                    && !path.ends_with("ui/identity.rs")
                {
                    let source = std::fs::read_to_string(&path).unwrap();
                    if source.contains("WindowConfig::new") {
                        offenders.push(path);
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "use `ui::identity::window_config` in {offenders:?}"
        );
    }
}
