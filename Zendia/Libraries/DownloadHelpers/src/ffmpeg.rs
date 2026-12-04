// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! ffmpeg runs: putting a video and its sound together without re-encoding, remuxing a stream into a container,
//! and cutting a part.

use crate::runner::Run;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

fn path(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// The arguments to merge `video` and `audio` into `out` (`-c copy`).
pub fn merge_args(video: &Path, audio: Option<&Path>, out: &Path) -> Vec<String> {
    let mut a: Vec<String> = vec!["-hide_banner".into(), "-loglevel".into(), "error".into(), "-y".into()];
    a.extend(["-i".into(), path(video)]);
    if let Some(au) = audio {
        a.extend([
            "-i".into(),
            path(au),
            "-map".into(),
            "0:v:0?".into(),
            "-map".into(),
            "1:a:0?".into(),
        ]);
    }
    a.extend(["-c".into(), "copy".into()]);
    // MP4 keeps working when cut short, and moves its index to the front for players.
    if out.extension().is_some_and(|e| e == "mp4" || e == "m4a" || e == "mov") {
        a.extend(["-movflags".into(), "+faststart".into()]);
    }
    a.push(path(out));
    a
}

/// The arguments to cut `from`..`to` seconds: at keyframes (`fast`, `-c copy`) or exactly (re-encoding).
pub fn cut_args(input: &Path, from: f64, to: f64, fast: bool, out: &Path) -> Vec<String> {
    let mut a: Vec<String> = vec!["-hide_banner".into(), "-loglevel".into(), "error".into(), "-y".into()];
    a.extend([
        "-ss".into(),
        format!("{from:.3}"),
        "-to".into(),
        format!("{to:.3}"),
        "-i".into(),
        path(input),
    ]);
    if fast {
        a.extend(["-c".into(), "copy".into()]);
    }
    a.push(path(out));
    a
}

/// Runs ffmpeg with `args` in `work`.
pub fn run(ffmpeg: &Path, args: Vec<String>, work: &Path, cancel: &Arc<AtomicBool>) -> Result<(), String> {
    let end = Run::new(ffmpeg, args, work)
        .run(cancel, |_| {}, |_| {})
        .map_err(|e| format!("ffmpeg could not start: {e}"))?;
    if end.success {
        Ok(())
    } else if end.cancelled {
        Err("cancelled".into())
    } else {
        Err(end
            .stderr_tail
            .last()
            .cloned()
            .unwrap_or_else(|| "ffmpeg failed".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_and_cut_arguments() {
        let a = merge_args(
            Path::new("/w/v.mp4"),
            Some(Path::new("/w/a.m4a")),
            Path::new("/o/x.mp4"),
        );
        assert!(a.windows(2).any(|w| w == ["-c", "copy"]));
        assert!(a.windows(2).any(|w| w == ["-movflags", "+faststart"]));
        assert_eq!(a.last().unwrap(), "/o/x.mp4");
        let c = cut_args(Path::new("/w/v.mkv"), 75.0, 90.5, true, Path::new("/o/part.mkv"));
        assert!(c.windows(2).any(|w| w == ["-ss", "75.000"]) && c.windows(2).any(|w| w == ["-to", "90.500"]));
    }

    /// Runs only where ffmpeg is installed: a real video and sound put together without re-encoding.
    #[test]
    fn a_real_merge_when_ffmpeg_is_installed() {
        let Some(ffmpeg) = crate::detect::on_path("ffmpeg", std::env::var_os("PATH").as_deref()) else {
            eprintln!("ffmpeg is not installed; skipping");
            return;
        };
        let work = std::env::temp_dir().join(format!("zendia-ffmpeg-{}", std::process::id()));
        std::fs::create_dir_all(&work).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let make = |args: &[&str]| {
            let mut a: Vec<String> = vec!["-hide_banner".into(), "-loglevel".into(), "error".into(), "-y".into()];
            a.extend(args.iter().map(|s| s.to_string()));
            run(&ffmpeg, a, &work, &cancel).unwrap();
        };
        let v = work.join("v.mp4");
        let au = work.join("a.m4a");
        make(&[
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x120:rate=10:duration=2",
            "-c:v",
            "mpeg4",
            v.to_str().unwrap(),
        ]);
        make(&[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
            "-c:a",
            "aac",
            au.to_str().unwrap(),
        ]);
        let out = work.join("out.mp4");
        run(&ffmpeg, merge_args(&v, Some(&au), &out), &work, &cancel).unwrap();
        let probe = std::process::Command::new(ffmpeg.with_file_name("ffprobe"))
            .args(["-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
            .arg(&out)
            .output()
            .unwrap();
        let streams = String::from_utf8_lossy(&probe.stdout);
        assert!(streams.contains("video") && streams.contains("audio"), "{streams}");
        let _ = std::fs::remove_dir_all(&work);
    }
}
