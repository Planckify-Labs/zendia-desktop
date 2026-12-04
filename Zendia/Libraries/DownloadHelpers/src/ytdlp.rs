// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! yt-dlp runs: resolving an address (`-J`), and downloading with yt-dlp itself for what Zendia's engine does not
//! take (RTMP, live recording, DRM-free protocols it does not speak) or when post-processing needs it.

use crate::detect::Tools;
use crate::info::VideoInfo;
use crate::progress::{Line, ProgressLine, read_line, reporting_args};
use crate::runner::{Run, RunEnd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// The arguments every run gets: where ffmpeg and the JavaScript runtime are, the cookie file, no config files.
pub fn common_args(tools: &Tools, cookies: Option<&Path>) -> Vec<String> {
    let mut a = vec!["--ignore-config".into(), "--no-color".into()];
    if let Some(f) = &tools.ffmpeg {
        a.push("--ffmpeg-location".into());
        a.push(f.path.to_string_lossy().into_owned());
    }
    if let Some((name, js)) = &tools.js_runtime {
        a.push("--js-runtimes".into());
        a.push(format!("{name}:{}", js.path.display()));
    }
    if let Some(c) = cookies {
        a.push("--cookies".into());
        a.push(c.to_string_lossy().into_owned());
    }
    a
}

/// The arguments to resolve `url` (`flat` lists a playlist's entries without resolving each).
pub fn resolve_args(tools: &Tools, cookies: Option<&Path>, options: &[String], url: &str, flat: bool) -> Vec<String> {
    let mut a = common_args(tools, cookies);
    a.extend(options.iter().cloned());
    a.extend([
        "--dump-single-json".into(),
        "--no-download".into(),
        "--no-warnings".into(),
    ]);
    if flat {
        a.push("--flat-playlist".into());
    }
    a.push("--".into());
    a.push(url.to_string());
    a
}

/// Resolves `url`.
pub fn resolve(
    tools: &Tools,
    work: &Path,
    cookies: Option<&Path>,
    options: &[String],
    url: &str,
    flat: bool,
    cancel: &Arc<AtomicBool>,
) -> Result<VideoInfo, String> {
    let yt = tools.yt_dlp.as_ref().ok_or("yt-dlp is not installed")?;
    let mut json = String::new();
    let end = Run::new(&yt.path, resolve_args(tools, cookies, options, url, flat), work)
        .run(
            cancel,
            |l| {
                json.push_str(l);
                json.push('\n');
            },
            |_| {},
        )
        .map_err(|e| format!("yt-dlp could not start: {e}"))?;
    if end.cancelled {
        return Err("cancelled".into());
    }
    if !end.success {
        return Err(failure_reason(&end));
    }
    VideoInfo::parse(&json)
}

/// yt-dlp's own explanation of a failure.
pub fn failure_reason(end: &RunEnd) -> String {
    end.stderr_tail
        .iter()
        .rev()
        .find_map(|l| l.strip_prefix("ERROR: "))
        .map(str::to_string)
        .unwrap_or_else(|| format!("yt-dlp stopped (exit {})", end.code.unwrap_or(-1)))
}

/// What a yt-dlp download reports.
#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    Progress(ProgressLine),
    Warning(String),
}

/// Downloads with yt-dlp itself into `dir`, returning the final file.
#[allow(clippy::too_many_arguments)]
pub fn download(
    tools: &Tools,
    work: &Path,
    dir: &Path,
    cookies: Option<&Path>,
    options: &[String],
    url: &str,
    cancel: &Arc<AtomicBool>,
    mut report: impl FnMut(Report),
) -> Result<PathBuf, String> {
    let yt = tools.yt_dlp.as_ref().ok_or("yt-dlp is not installed")?;
    let mut a = common_args(tools, cookies);
    a.extend(options.iter().cloned());
    a.extend(reporting_args());
    a.extend([
        "--paths".into(),
        dir.to_string_lossy().into_owned(),
        // Partial files stay in the job's own folder until yt-dlp moves the finished file into `dir`.
        "--paths".into(),
        format!("temp:{}", work.to_string_lossy()),
        "--".into(),
        url.to_string(),
    ]);
    let mut file = None;
    let end = Run::new(&yt.path, a, work)
        .run(
            cancel,
            |l| match read_line(l) {
                Line::Progress(p) => report(Report::Progress(p)),
                Line::File(f) => file = Some(PathBuf::from(f)),
                Line::Warning(w) => report(Report::Warning(w)),
                _ => {}
            },
            |_| {},
        )
        .map_err(|e| format!("yt-dlp could not start: {e}"))?;
    if end.cancelled {
        return Err("cancelled".into());
    }
    if !end.success {
        return Err(failure_reason(&end));
    }
    file.ok_or_else(|| "yt-dlp finished without saying where the file went".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::{Found, Source};

    #[test]
    fn resolve_arguments_name_the_helpers_and_end_with_the_address() {
        let tools = Tools {
            ffmpeg: Some(Found {
                path: "/usr/bin/ffmpeg".into(),
                source: Source::System,
            }),
            js_runtime: Some((
                "node".into(),
                Found {
                    path: "/usr/bin/node".into(),
                    source: Source::System,
                },
            )),
            ..Tools::default()
        };
        let a = resolve_args(
            &tools,
            Some(Path::new("/w/cookies.txt")),
            &["--proxy".into(), "socks5://p".into()],
            "-x",
            true,
        );
        assert_eq!(a.first().map(String::as_str), Some("--ignore-config"));
        assert!(a.windows(2).any(|w| w == ["--js-runtimes", "node:/usr/bin/node"]));
        assert!(a.windows(2).any(|w| w == ["--cookies", "/w/cookies.txt"]));
        assert!(a.contains(&"--flat-playlist".to_string()));
        // An address that looks like an option stays an address.
        assert_eq!(&a[a.len() - 2..], ["--", "-x"]);
    }

    #[test]
    fn the_reason_is_yt_dlps_own_error() {
        let end = RunEnd {
            success: false,
            code: Some(1),
            stderr_tail: vec!["WARNING: x".into(), "ERROR: [vimeo] 123: This video is private".into()],
            cancelled: false,
        };
        assert_eq!(failure_reason(&end), "[vimeo] 123: This video is private");
    }
}
