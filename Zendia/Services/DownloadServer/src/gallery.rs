// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Galleries of pictures through gallery-dl: whether one of its extractors reads an address (asked offline, from the
//! address alone), and a gallery's download into a folder of its own, with an archive so a later run fetches only the
//! new pictures.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;
use tokio::runtime::Runtime;
use zendia_download_helpers::cookies::{Cookie, CookieFile};
use zendia_download_helpers::runner::Run;
use zendia_download_protocol::video::job::GalleryJob;
use zendia_download_protocol::{DownloadErrorKind, ServerToCore};

type Emit = Arc<dyn Fn(ServerToCore) + Send + Sync>;

const FILE_MARK: &str = "[zgl-file]";
const ARCHIVE: &str = ".zendia-gallery-archive";

/// The extractor named by `gallery-dl --extractor-info` ("wikimediacommons category"), or none.
pub fn parse_extractor(stdout: &[String]) -> Option<String> {
    let at = stdout
        .iter()
        .position(|l| l.trim_start().starts_with("Category / Subcategory"))?;
    let line = stdout.get(at + 1)?;
    let names: Vec<&str> = line
        .split('/')
        .map(|p| p.trim().trim_matches('"'))
        .filter(|p| !p.is_empty())
        .collect();
    (!names.is_empty()).then(|| names.iter().take(2).copied().collect::<Vec<_>>().join(" "))
}

/// Asks gallery-dl whether it reads `url`; answers with `GalleryChecked`.
pub fn check(runtime: &Runtime, request_id: u64, url: String, emit: Emit) {
    runtime.spawn_blocking(move || {
        let tools = crate::helpers::tools(&crate::video::helpers_root(), &crate::video::own());
        let event = match tools.gallery_dl {
            None => ServerToCore::GalleryChecked {
                request_id,
                extractor: None,
                message: Some("gallery-dl is not installed".into()),
            },
            Some(g) => {
                let work = crate::video::helpers_root()
                    .root
                    .join(format!(".zendia-gallery-check-{request_id}"));
                let mut out = Vec::new();
                let mut err = Vec::new();
                let args = vec!["--ignore-config".into(), "--extractor-info".into(), "--".into(), url];
                let run = Run::new(&g.path, args, &work).run(
                    &Arc::new(AtomicBool::new(false)),
                    |l| out.push(l.to_string()),
                    |_| {},
                );
                let _ = std::fs::remove_dir_all(&work);
                match run {
                    Ok(end) => {
                        err.extend(end.stderr_tail.iter().cloned());
                        let extractor = parse_extractor(&out);
                        let message = extractor.is_none().then(|| {
                            err.iter()
                                .rev()
                                .find_map(|l| l.split("[error] ").nth(1).map(str::to_string))
                                .unwrap_or_else(|| "gallery-dl does not read this address".into())
                        });
                        ServerToCore::GalleryChecked {
                            request_id,
                            extractor,
                            message,
                        }
                    }
                    Err(e) => ServerToCore::GalleryChecked {
                        request_id,
                        extractor: None,
                        message: Some(format!("gallery-dl could not start: {e}")),
                    },
                }
            }
        };
        emit(event);
    });
}

/// The arguments of a gallery's run.
pub fn download_args(job: &GalleryJob, dir: &Path, cookies: Option<&Path>) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "--ignore-config".into(),
        // The gallery's own folder, exactly (not gallery-dl's site/category tree).
        "--directory".into(),
        dir.to_string_lossy().into_owned(),
        "--download-archive".into(),
        dir.join(ARCHIVE).to_string_lossy().into_owned(),
        "--Print".into(),
        format!("after:{FILE_MARK}{{_path}}"),
    ];
    if let Some(n) = job.limit.filter(|n| *n > 0) {
        a.extend(["--range".into(), format!("1-{n}")]);
    }
    if let Some(c) = cookies {
        a.extend(["--cookies".into(), c.to_string_lossy().into_owned()]);
    }
    a.extend(["--".into(), job.url.clone()]);
    a
}

/// The gallery's folder: `name` cleaned of path separators, inside the save folder.
pub fn gallery_dir(job: &GalleryJob) -> PathBuf {
    let name: String = job
        .name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | '\0') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let name = name.trim().trim_matches('.').to_string();
    Path::new(&job.folder).join(if name.is_empty() { "Gallery".to_string() } else { name })
}

/// Downloads a gallery; progress counts the bytes of the pictures saved so far.
pub fn start(runtime: &Runtime, id: u64, job: GalleryJob, emit: Emit) {
    let cancel = crate::archive::repair_flag(id);
    runtime.spawn_blocking(move || {
        let event = run(id, &job, &cancel, &emit);
        crate::archive::repair_done(id, &cancel);
        if crate::video::take_paused_public(id)
            && matches!(
                event,
                ServerToCore::Failed {
                    kind: DownloadErrorKind::Cancelled,
                    ..
                }
            )
        {
            return;
        }
        emit(event);
    });
}

fn run(id: u64, job: &GalleryJob, cancel: &Arc<AtomicBool>, emit: &Emit) -> ServerToCore {
    let failed = |message: String| ServerToCore::Failed {
        id,
        kind: DownloadErrorKind::Other,
        message,
        retryable: true,
        retry_at_unix: None,
    };
    let tools = crate::helpers::tools(&crate::video::helpers_root(), &crate::video::own());
    let Some(g) = tools.gallery_dl else {
        return failed("gallery-dl is needed for galleries: install it in Settings → Downloads → Helpers".into());
    };
    let dir = gallery_dir(job);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return failed(format!("the gallery's folder could not be made: {e}"));
    }
    let work = crate::video::helpers_root().root.join(format!(".zendia-gallery-{id}"));
    let _ = std::fs::create_dir_all(&work);
    let jar = (!job.cookies.is_empty())
        .then(|| {
            let list: Vec<Cookie> = job
                .cookies
                .iter()
                .map(|c| Cookie {
                    domain: c.domain.clone(),
                    path: c.path.clone(),
                    secure: c.secure,
                    expires: c.expires,
                    name: c.name.clone(),
                    value: c.value.clone(),
                    include_subdomains: c.include_subdomains,
                })
                .collect();
            CookieFile::write(&work, &list).ok()
        })
        .flatten();
    let args = download_args(job, &dir, jar.as_ref().map(CookieFile::path));
    let started = Instant::now();
    let (mut saved, mut skipped, mut bytes) = (0u64, 0u64, 0u64);
    let emit2 = Arc::clone(emit);
    let end = Run::new(&g.path, args, &work).run(
        cancel,
        |line| {
            if let Some(path) = line.strip_prefix(FILE_MARK) {
                saved += 1;
                bytes += std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                let secs = started.elapsed().as_secs_f64().max(0.1);
                emit2(ServerToCore::Progress {
                    id,
                    bytes_received: bytes,
                    total_bytes: None,
                    speed_bytes_per_sec: Some((bytes as f64 / secs) as u64),
                    average_speed_bytes_per_sec: Some((bytes as f64 / secs) as u64),
                    eta_secs: None,
                    active_connections: 1,
                    segments: Vec::new(),
                    is_endless: false,
                    host_connection_limit: None,
                });
            } else if line.starts_with("# ") {
                // Already in the folder (the archive says so): a later run fetches only the new ones.
                skipped += 1;
            }
        },
        |_| {},
    );
    drop(jar);
    let _ = std::fs::remove_dir_all(&work);
    let end = match end {
        Ok(end) => end,
        Err(e) => return failed(format!("gallery-dl could not start: {e}")),
    };
    emit(ServerToCore::VideoRoute {
        id,
        route: format!(
            "gallery-dl saved {saved} picture{} ({skipped} already in the folder)",
            if saved == 1 { "" } else { "s" }
        ),
    });
    if end.cancelled {
        return ServerToCore::Failed {
            id,
            kind: DownloadErrorKind::Cancelled,
            message: "cancelled".into(),
            retryable: false,
            retry_at_unix: None,
        };
    }
    if !end.success && saved == 0 && skipped == 0 {
        let why = end
            .stderr_tail
            .iter()
            .rev()
            .find_map(|l| l.split("[error] ").nth(1).map(str::to_string))
            .unwrap_or_else(|| format!("gallery-dl stopped (exit {})", end.code.unwrap_or(-1)));
        return failed(why);
    }
    let total = folder_size(&dir);
    ServerToCore::Finished {
        id,
        target_path: dir.to_string_lossy().into_owned(),
        filename: dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        total_bytes: total,
        digest: None,
    }
}

fn folder_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| e.file_name() != ARCHIVE)
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_gallery_dl_answers_and_builds_its_arguments() {
        let out: Vec<String> = [
            "Category / Subcategory / Basecategory",
            "  \"wikimediacommons\" / \"category\" / \"wikimedia\"",
            "",
            "Filename format (default):",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(parse_extractor(&out).as_deref(), Some("wikimediacommons category"));
        assert_eq!(
            parse_extractor(&["[gallery-dl][error] Unsupported URL 'x'".to_string()]),
            None
        );
        let job = GalleryJob {
            url: "https://example.org/gallery/1".into(),
            folder: "/pics".into(),
            name: "Birds / featured".into(),
            limit: Some(20),
            cookies: Vec::new(),
        };
        let dir = gallery_dir(&job);
        assert_eq!(dir, PathBuf::from("/pics/Birds _ featured"));
        let a = download_args(&job, &dir, None);
        assert!(a.windows(2).any(|w| w == ["--range", "1-20"]));
        assert!(
            a.windows(2)
                .any(|w| w[0] == "--download-archive" && w[1].ends_with(ARCHIVE))
        );
        assert_eq!(a.last().map(String::as_str), Some("https://example.org/gallery/1"));
        assert_eq!(
            a[a.len() - 2],
            "--",
            "an address that looks like an option stays an address"
        );
    }
}
