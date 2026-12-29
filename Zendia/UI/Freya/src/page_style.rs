/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What pages get from the browser's look: the system theme, whose selection colors pages paint their selection
//! with, and a user style sheet for the scrollbars.
//!
//! Both are Zendia's green, the color of INSERT. Light content gets the green opaque, which the engine turns into a
//! tint that looks like it over white, so dark text stays readable on it. Dark content gets it translucent, a dark
//! green that keeps light text readable.

use hub_protocol::{Core_AnonymousBuffer, OwnedDescriptor};
#[cfg(unix)]
use std::io::{Seek, SeekFrom, Write};
use std::sync::{Arc, OnceLock};

/// INSERT's green.
const BRAND_GREEN: u32 = 0xffc3_e88d;

/// The user style every page gets. Scrollbars of pages that don't color their own take translucent Zendia green
/// (matching overlay scrollbar readability over underlying page content): a deeper green on light pages and the
/// brand green on dark ones.
pub const PAGE_USER_STYLE: &str = ":root { scrollbar-color: light-dark(rgb(158 206 106 / 0.62), rgb(195 232 141 / 0.56)) light-dark(rgb(158 206 106 / 0.10), rgb(195 232 141 / 0.08)); }";

/// The color roles of `Gfx::SystemTheme`, in the order of `ENUMERATE_COLOR_ROLES` in `Libraries/LibGfx/SystemTheme.h`,
/// with `Base/res/themes/Default.ini`'s colors as ARGB, but for the selections. A role that file leaves out is black,
/// as `Gfx::load_system_theme()` makes it.
const LIGHT_COLOR_ROLES: [(&str, u32); 36] = [
    ("Accent", 0xffab_6e4a),
    ("Base", 0xffff_ffff),
    ("BaseText", 0xff00_0000),
    ("Black", 0xff00_0000),
    ("Blue", 0xff00_0000),
    ("Button", 0xffd4_d0c8),
    ("ButtonText", 0xff00_0000),
    ("ColorSchemeBackground", 0xff00_0000),
    ("ColorSchemeForeground", 0xff00_0000),
    ("Cyan", 0xff00_0000),
    ("Green", 0xff00_0000),
    ("Gutter", 0xffd4_d0c8),
    // A window in the background keeps a quieter green on what it has selected.
    ("InactiveSelection", 0xffd9_e8c4),
    ("LightSelection", BRAND_GREEN),
    // 40% of the green: over a dark page it is a dark green that light text stays readable on.
    ("DarkSelection", 0x66c3_e88d),
    ("Link", 0xff00_00ff),
    ("Magenta", 0xff00_0000),
    ("PlaceholderText", 0xff80_8080),
    ("Red", 0xff00_0000),
    ("Selection", BRAND_GREEN),
    ("SyntaxComment", 0xffa0_a1a7),
    ("SyntaxControlKeyword", 0xffa4_2ea2),
    ("SyntaxIdentifier", 0xff00_0000),
    ("SyntaxKeyword", 0xffa4_2ea2),
    ("SyntaxNumber", 0xff97_6715),
    ("SyntaxOperator", 0xff00_0000),
    ("SyntaxPreprocessorStatement", 0xff00_a0a0),
    ("SyntaxPunctuation", 0xff00_0000),
    ("SyntaxString", 0xff53_a053),
    ("SyntaxType", 0xffa0_00a0),
    ("ThreedShadow1", 0xff80_8080),
    ("Tooltip", 0xffff_ffe1),
    ("TooltipText", 0xff00_0000),
    ("White", 0xff00_0000),
    ("Window", 0xffd4_d0c8),
    ("Yellow", 0xff00_0000),
];

/// Dark color roles matching `Base/res/themes/Dark.ini` with Zendia's green selection tint and `IsDark = true`.
const DARK_COLOR_ROLES: [(&str, u32); 36] = [
    ("Accent", 0xff4d_4d5f),
    ("Base", 0xff42_4242),
    ("BaseText", 0xffff_ffff),
    ("Black", 0xff00_0000),
    ("Blue", 0xff00_0000),
    ("Button", 0xff55_5555),
    ("ButtonText", 0xffff_ffff),
    ("ColorSchemeBackground", 0xff00_0000),
    ("ColorSchemeForeground", 0xff00_0000),
    ("Cyan", 0xff00_0000),
    ("Green", 0xff00_0000),
    ("Gutter", 0xff50_5050),
    ("InactiveSelection", 0xff60_6060),
    ("LightSelection", BRAND_GREEN),
    ("DarkSelection", 0x66c3_e88d),
    ("Link", 0xff88_88cc),
    ("Magenta", 0xff00_0000),
    ("PlaceholderText", 0xffd5_d0c7),
    ("Red", 0xff00_0000),
    ("Selection", 0x66c3_e88d),
    ("SyntaxComment", 0xff6b_8e23),
    ("SyntaxControlKeyword", 0xffda_70d6),
    ("SyntaxIdentifier", 0xff87_cefa),
    ("SyntaxKeyword", 0xff00_bfff),
    ("SyntaxNumber", 0xffad_ff2f),
    ("SyntaxOperator", 0xffff_ffff),
    ("SyntaxPreprocessorStatement", 0xffa9_a9a9),
    ("SyntaxPunctuation", 0xffff_ffff),
    ("SyntaxString", 0xffff_a500),
    ("SyntaxType", 0xffee_82ee),
    ("ThreedShadow1", 0xff3d_3e40),
    ("Tooltip", 0xff44_4444),
    ("TooltipText", 0xffff_ffff),
    ("White", 0xff00_0000),
    ("Window", 0xff32_3232),
    ("Yellow", 0xff00_0000),
];

/// The bytes of a `Gfx::SystemTheme`: a `u32` per color role, then a `bool` per flag role, padded to the struct's
/// alignment. Both enums start with `NoRole`, which takes the first slot of each.
fn system_theme_bytes(is_dark: bool) -> Vec<u8> {
    let roles = if is_dark { &DARK_COLOR_ROLES } else { &LIGHT_COLOR_ROLES };
    let mut bytes = Vec::with_capacity((roles.len() + 1) * 4 + 4);
    bytes.extend_from_slice(&0u32.to_ne_bytes());
    for (_, color) in roles {
        bytes.extend_from_slice(&color.to_ne_bytes());
    }
    // NoRole, then IsDark.
    bytes.extend_from_slice(&[0, u8::from(is_dark)]);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes
}

/// The system theme every view gets for the active light or dark scheme, each cached once in shared memory.
pub fn system_theme(is_dark: bool) -> Core_AnonymousBuffer {
    static LIGHT_THEME: OnceLock<Option<(u64, Arc<OwnedDescriptor>)>> = OnceLock::new();
    static DARK_THEME: OnceLock<Option<(u64, Arc<OwnedDescriptor>)>> = OnceLock::new();
    let slot = if is_dark { &DARK_THEME } else { &LIGHT_THEME };
    let shared_memory = slot
        .get_or_init(|| match shared_memory_with(&system_theme_bytes(is_dark)) {
            Ok(memory) => Some(memory),
            Err(error) => {
                eprintln!("zendia: Unable to make the pages' system theme: {error}");
                None
            }
        })
        .clone();
    Core_AnonymousBuffer { shared_memory }
}

#[cfg(target_os = "linux")]
fn shared_memory_with(bytes: &[u8]) -> std::io::Result<(u64, Arc<OwnedDescriptor>)> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    // SAFETY: The name is a valid C string, and a descriptor memfd_create() returns is ours to own.
    let fd = unsafe {
        libc::memfd_create(
            c"zendia-system-theme".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `fd` is a new descriptor that nothing else owns.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut file = std::fs::File::from(fd);
    file.write_all(bytes)?;
    file.seek(SeekFrom::Start(0))?;
    // The engine maps the buffer only once its size can no longer change.
    // SAFETY: fcntl() on a descriptor we own, with flags it takes.
    if unsafe {
        libc::fcntl(
            file.as_raw_fd(),
            libc::F_ADD_SEALS,
            libc::F_SEAL_GROW | libc::F_SEAL_SHRINK,
        )
    } < 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok((bytes.len() as u64, Arc::new(OwnedFd::from(file))))
}

#[cfg(all(unix, not(target_os = "linux")))]
fn shared_memory_with(bytes: &[u8]) -> std::io::Result<(u64, Arc<OwnedDescriptor>)> {
    let fd = libipc_rust::create_anonymous_file()?;
    let mut file = std::fs::File::from(fd);
    file.write_all(bytes)?;
    file.seek(SeekFrom::Start(0))?;
    Ok((bytes.len() as u64, Arc::new(OwnedDescriptor::from(file))))
}

#[cfg(windows)]
fn shared_memory_with(bytes: &[u8]) -> std::io::Result<(u64, Arc<OwnedDescriptor>)> {
    let section = libipc_rust::copy_payload_to_section(bytes)?;
    Ok((bytes.len() as u64, Arc::new(section)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_roles_follow_the_engine() {
        let header = include_str!("../../../../Libraries/LibGfx/SystemTheme.h");
        let start = header.find("#define ENUMERATE_COLOR_ROLES").expect("color roles");
        let end = start + header[start..].find("\n\n").expect("end of color roles");
        let roles: Vec<&str> = header[start..end]
            .split("C(")
            .skip(1)
            .map(|each| each.split(')').next().unwrap_or_default())
            .collect();
        let light: Vec<&str> = LIGHT_COLOR_ROLES.iter().map(|(name, _)| *name).collect();
        let dark: Vec<&str> = DARK_COLOR_ROLES.iter().map(|(name, _)| *name).collect();
        assert_eq!(light, roles);
        assert_eq!(dark, roles);
        assert!(header.contains("C(IsDark)\n"), "IsDark is the one flag role");
        assert!(
            header.contains("enum class ColorRole {\n    NoRole,")
                && header.contains("enum class FlagRole {\n    NoRole,"),
            "both role enums start with NoRole"
        );
    }

    #[test]
    fn theme_is_the_size_of_the_struct() {
        // 37 colors with NoRole, two flags with it, padded to four bytes.
        let light = system_theme_bytes(false);
        let dark = system_theme_bytes(true);
        assert_eq!(light.len(), 37 * 4 + 4);
        assert_eq!(dark.len(), 37 * 4 + 4);
        assert_eq!(light[37 * 4 + 1], 0);
        assert_eq!(dark[37 * 4 + 1], 1);
    }
}
