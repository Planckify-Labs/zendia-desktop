// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Which helper programs are there: the person's own copies (from Settings), Zendia's installed ones, or the
//! system's, in that order.

use crate::layout::{HelpersDir, exe};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Where a program was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// A path the person chose.
    Own,
    /// Installed by Zendia.
    Managed,
    /// On the system's `PATH`.
    System,
}

/// A program found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub path: PathBuf,
    pub source: Source,
}

/// The JavaScript runtimes yt-dlp can use for YouTube's challenges, best first.
pub const JS_RUNTIMES: [&str; 3] = ["deno", "node", "bun"];

/// The programs Zendia's video and gallery downloads use.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tools {
    pub yt_dlp: Option<Found>,
    pub ffmpeg: Option<Found>,
    pub ffprobe: Option<Found>,
    /// The runtime and its name (`deno`, `node`, `bun`).
    pub js_runtime: Option<(String, Found)>,
    pub gallery_dl: Option<Found>,
    pub seven_zip: Option<Found>,
}

/// Finds `program` on `path` (a `PATH`-style list).
pub fn on_path(program: &str, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let path = path?;
    std::env::split_paths(path)
        .map(|d| d.join(exe(program)))
        .find(|p| p.is_file())
}

/// The person's own choices of program, by helper name (`yt-dlp`, `ffmpeg`, …).
pub type OwnPaths = std::collections::BTreeMap<String, PathBuf>;

/// Finds every tool: the person's own path, then Zendia's installed copy, then the system's.
pub fn find(helpers: &HelpersDir, own: &OwnPaths, path: Option<&std::ffi::OsStr>) -> Tools {
    let pick = |helper: &str, program: &str| -> Option<Found> {
        if let Some(p) = own.get(program).or_else(|| own.get(helper)).filter(|p| p.is_file()) {
            return Some(Found {
                path: p.clone(),
                source: Source::Own,
            });
        }
        if let Some(p) = helpers.program(helper, program) {
            return Some(Found {
                path: p,
                source: Source::Managed,
            });
        }
        on_path(program, path).map(|p| Found {
            path: p,
            source: Source::System,
        })
    };
    Tools {
        yt_dlp: pick("yt-dlp", "yt-dlp"),
        ffmpeg: pick("ffmpeg", "ffmpeg"),
        ffprobe: pick("ffmpeg", "ffprobe"),
        js_runtime: JS_RUNTIMES.iter().find_map(|r| pick(r, r).map(|f| (r.to_string(), f))),
        gallery_dl: pick("gallery-dl", "gallery-dl"),
        seven_zip: ["7zz", "7z", "7za"].iter().find_map(|p| pick("7-zip", p)),
    }
}

/// The first line a program prints for its version arguments, within a few seconds.
pub fn version_of(program: &Path, args: &[String]) -> Option<String> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .env("LC_ALL", "C");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().ok()?;
    let text = String::from_utf8_lossy(if out.stdout.is_empty() {
        &out.stderr
    } else {
        &out.stdout
    })
    .into_owned();
    text.lines()
        .next()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_paths_win_then_managed_then_the_system() {
        let root = std::env::temp_dir().join(format!("zendia-helpers-detect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for p in ["ffmpeg", "node", "yt-dlp"] {
            std::fs::write(bin.join(exe(p)), "").unwrap();
        }
        let helpers = HelpersDir::new(root.join("helpers"));
        std::fs::create_dir_all(helpers.version_dir("yt-dlp", "1")).unwrap();
        std::fs::write(helpers.version_dir("yt-dlp", "1").join(exe("yt-dlp")), "").unwrap();
        helpers.switch("yt-dlp", "1").unwrap();
        let own_ffmpeg = root.join("my-ffmpeg");
        std::fs::write(&own_ffmpeg, "").unwrap();
        let own = OwnPaths::from([("ffmpeg".to_string(), own_ffmpeg.clone())]);
        let tools = find(&helpers, &own, Some(bin.as_os_str()));
        assert_eq!(tools.ffmpeg.unwrap().source, Source::Own);
        assert_eq!(tools.yt_dlp.unwrap().source, Source::Managed);
        let (name, js) = tools.js_runtime.unwrap();
        assert_eq!((name.as_str(), js.source), ("node", Source::System));
        assert!(tools.gallery_dl.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
