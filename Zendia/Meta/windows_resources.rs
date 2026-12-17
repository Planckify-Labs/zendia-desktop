/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

// Gives a Windows executable Zendia's icon, name and version: Explorer, the taskbar, Alt+Tab, Task Manager, firewall
// prompts and Default Apps read all three from the `.exe` itself. Every `build.rs` of a shipped program includes this
// file. The resource file is written here, so a build needs no resource compiler.

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
/// The ordinal of the icon group. The window code loads it under the same number (`ui::identity`).
const ICON_RESOURCE_ID: u16 = 1;

/// Links the resources into the package's executables. `description` is the name Windows shows for the program.
fn embed_windows_resources(description: &str) {
    let manifest = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon_path = manifest.join("../../Base/res/brand/zendia.ico");
    println!("cargo:rerun-if-changed={}", icon_path.display());
    println!(
        "cargo:rerun-if-changed={}",
        manifest.join("../../Meta/windows_resources.rs").display()
    );
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // Only Microsoft's linker and `lld-link` take a `.res` file as it is.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        println!("cargo:warning={description} gets no icon: embedding it needs an MSVC target");
        return;
    }
    let number = |name: &str| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(0)
    };
    let version = [
        number("CARGO_PKG_VERSION_MAJOR"),
        number("CARGO_PKG_VERSION_MINOR"),
        number("CARGO_PKG_VERSION_PATCH"),
        0,
    ];
    let icon = std::fs::read(&icon_path).expect("Base/res/brand/zendia.ico");

    // Every `.res` file starts with an empty resource.
    let mut resources = Vec::new();
    push_resource(&mut resources, 0, 0, 0, &[]);
    push_icon(&mut resources, &icon).expect("Base/res/brand/zendia.ico is not a valid icon");
    push_resource(
        &mut resources,
        RT_VERSION,
        1,
        0x0030,
        &version_info(description, version),
    );

    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("zendia.res");
    std::fs::write(&output, resources).expect("write zendia.res");
    println!("cargo:rustc-link-arg-bins={}", output.display());
}

/// Each picture of `ico` as an `RT_ICON`, and the `RT_GROUP_ICON` that lists them.
fn push_icon(resources: &mut Vec<u8>, ico: &[u8]) -> Option<()> {
    let u16_at = |offset: usize| Some(u16::from_le_bytes(ico.get(offset..offset + 2)?.try_into().ok()?));
    let u32_at = |offset: usize| Some(u32::from_le_bytes(ico.get(offset..offset + 4)?.try_into().ok()?));
    let count = u16_at(4)?;

    // `GRPICONDIR` is the `.ico` directory with each file offset replaced by the picture's resource ordinal.
    let mut group = ico.get(..6)?.to_vec();
    for index in 0..count {
        let entry = 6 + usize::from(index) * 16;
        let length = u32_at(entry + 8)? as usize;
        let offset = u32_at(entry + 12)? as usize;
        let ordinal = index + 1;
        let picture = ico.get(offset..offset + length)?;
        push_resource(resources, RT_ICON, ordinal, 0x1010, picture);
        group.extend_from_slice(ico.get(entry..entry + 12)?);
        group.extend_from_slice(&ordinal.to_le_bytes());
    }
    push_resource(resources, RT_GROUP_ICON, ICON_RESOURCE_ID, 0x1030, &group);
    Some(())
}

/// A `VS_VERSIONINFO` with the strings Windows shows for a program.
fn version_info(description: &str, version: [u16; 4]) -> Vec<u8> {
    let dotted = version.map(|part| part.to_string()).join(".");
    let strings = [
        ("CompanyName", "Zendia"),
        ("FileDescription", description),
        ("FileVersion", &dotted),
        ("ProductName", "Zendia"),
        ("ProductVersion", &dotted),
    ]
    .map(|(key, value)| {
        let text = utf16(value);
        version_block(key, &text, text.len() / 2, true, &[])
    });
    // US English, Unicode.
    let table = version_block("040904B0", &[], 0, true, &strings);
    let translation = version_block("Translation", &[0x09, 0x04, 0xb0, 0x04], 4, false, &[]);

    let major_minor = u32::from(version[0]) << 16 | u32::from(version[1]);
    let patch_build = u32::from(version[2]) << 16 | u32::from(version[3]);
    // `VS_FIXEDFILEINFO`: signature, structure version, file and product versions, flags mask, flags, `VOS_NT_WINDOWS32`,
    // `VFT_APP`, subtype and date.
    let fixed: Vec<u8> = [
        0xfeef_04bd,
        0x0001_0000,
        major_minor,
        patch_build,
        major_minor,
        patch_build,
        0x3f,
        0,
        0x0004_0004,
        1,
        0,
        0,
        0,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let children = [
        version_block("StringFileInfo", &[], 0, true, &[table]),
        version_block("VarFileInfo", &[], 0, true, &[translation]),
    ];
    version_block("VS_VERSION_INFO", &fixed, fixed.len(), false, &children)
}

/// The one shape every part of a version resource has: lengths, a name, a value and child blocks, each on a 4-byte
/// boundary. `value_length` counts characters for text and bytes otherwise.
fn version_block(key: &str, value: &[u8], value_length: usize, text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let mut block = vec![0; 2];
    block.extend_from_slice(&(value_length as u16).to_le_bytes());
    block.extend_from_slice(&u16::from(text).to_le_bytes());
    block.extend_from_slice(&utf16(key));
    block.resize(block.len().next_multiple_of(4), 0);
    block.extend_from_slice(value);
    for child in children {
        block.resize(block.len().next_multiple_of(4), 0);
        block.extend_from_slice(child);
    }
    let length = (block.len() as u16).to_le_bytes();
    block[..2].copy_from_slice(&length);
    block
}

/// `text` in UTF-16 with its terminating zero.
fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes).collect()
}

fn push_resource(resources: &mut Vec<u8>, kind: u16, name: u16, flags: u16, data: &[u8]) {
    resources.extend_from_slice(&(data.len() as u32).to_le_bytes());
    resources.extend_from_slice(&32u32.to_le_bytes()); // Header size.
    for ordinal in [kind, name] {
        resources.extend_from_slice(&0xffffu16.to_le_bytes());
        resources.extend_from_slice(&ordinal.to_le_bytes());
    }
    resources.extend_from_slice(&0u32.to_le_bytes()); // Data version.
    resources.extend_from_slice(&flags.to_le_bytes());
    resources.extend_from_slice(&0u16.to_le_bytes()); // Language neutral.
    resources.extend_from_slice(&0u32.to_le_bytes()); // Version.
    resources.extend_from_slice(&0u32.to_le_bytes()); // Characteristics.
    resources.extend_from_slice(data);
    resources.resize(resources.len().next_multiple_of(4), 0);
}
