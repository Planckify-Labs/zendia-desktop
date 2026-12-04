// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Video downloads: resolve with yt-dlp, then fetch the chosen formats with Zendia's engine (direct, HLS, DASH)
//! and put them together with ffmpeg, or let yt-dlp download when the job needs something only it does
//! (post-processing, live recording, other protocols). Progress and the end come as for any download.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use url::Url;
use zendia_download_engine::streams::{self, FetchPlan, Fragment};
use zendia_download_engine::{EngineOptions, TransferControl, TransferOutcome, run_download};
use zendia_download_helpers::cookies::{Cookie, CookieFile};
use zendia_download_helpers::detect::{OwnPaths, Tools};
use zendia_download_helpers::ffmpeg;
use zendia_download_helpers::layout::HelpersDir;
use zendia_download_helpers::ytdlp::{self, Report};
use zendia_download_protocol::video::info::{Format, VideoInfo};
use zendia_download_protocol::video::job::{CookieSpec, VideoJob};
use zendia_download_protocol::video::options::template::CLEAN_NAME;
use zendia_download_protocol::video::options::{self, VideoOptions, template};
use zendia_download_protocol::{DownloadErrorKind, DownloadSpec, FilenameChoice, ServerToCore};

type Emit = Arc<dyn Fn(ServerToCore) + Send + Sync>;

static ROOT: OnceLock<PathBuf> = OnceLock::new();
/// Video jobs stopped by Pause: they end without an event, so the row stays paused.
static PAUSED: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// Stops a running video job for Pause (a later Resume starts it again).
pub fn pause(id: u64) {
    PAUSED.lock().unwrap_or_else(|e| e.into_inner()).push(id);
    crate::archive::cancel(id);
}

/// Live recordings asked to stop and keep what was recorded.
static STOP_KEEP: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// Ends a live recording and keeps it.
pub fn stop_keep(id: u64) {
    STOP_KEEP.lock().unwrap_or_else(|e| e.into_inner()).push(id);
    crate::archive::cancel(id);
}

fn take_stop_keep(id: u64) -> bool {
    let mut p = STOP_KEEP.lock().unwrap_or_else(|e| e.into_inner());
    let was = p.contains(&id);
    p.retain(|x| *x != id);
    was
}

/// The recording a stopped live job left in `work` (the largest partial file), moved into `folder` — remuxed to
/// MP4 when ffmpeg is there, else kept as the MPEG-TS it was written as.
fn keep_partial(work: &Path, folder: &Path, ffmpeg_tool: Option<&Path>) -> Result<PathBuf, String> {
    let part = std::fs::read_dir(work)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "part"))
        .max_by_key(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))
        .ok_or("nothing was recorded yet")?;
    // "Title [id].mp4.part" -> "Title [id]"
    let stem = part
        .file_stem()
        .map(|s| Path::new(s).file_stem().unwrap_or(s).to_string_lossy().into_owned())
        .unwrap_or_else(|| "recording".into());
    let _ = std::fs::create_dir_all(folder);
    if let Some(ff) = ffmpeg_tool {
        let tmp = work.join("kept.mp4");
        if ffmpeg::run(
            ff,
            ffmpeg::merge_args(&part, None, &tmp),
            work,
            &Arc::new(AtomicBool::new(false)),
        )
        .is_ok()
        {
            let target = zendia_download_extract::writer::unique_path(&folder.join(format!("{stem}.mp4")));
            return move_file(&tmp, &target).map(|()| target);
        }
    }
    let target = zendia_download_extract::writer::unique_path(&folder.join(format!("{stem}.ts")));
    move_file(&part, &target).map(|()| target)
}

/// Renames, or copies when `to` is on another file system.
fn move_file(from: &Path, to: &Path) -> Result<(), String> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(from);
    Ok(())
}

/// For other jobs stopped by Pause (galleries).
pub fn take_paused_public(id: u64) -> bool {
    take_paused(id)
}

fn take_paused(id: u64) -> bool {
    let mut p = PAUSED.lock().unwrap_or_else(|e| e.into_inner());
    let was = p.contains(&id);
    p.retain(|x| *x != id);
    was
}
static OWN: OnceLock<Mutex<OwnPaths>> = OnceLock::new();

/// Where installed helpers are (from `init`).
pub fn set_root(dir: PathBuf) {
    let _ = ROOT.set(dir);
}

pub fn helpers_root() -> HelpersDir {
    HelpersDir::new(
        ROOT.get()
            .cloned()
            .unwrap_or_else(|| std::env::temp_dir().join("zendia-helpers")),
    )
}

/// The person's own helper paths.
pub fn set_own(own: OwnPaths) {
    *OWN.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = own;
}

pub fn own() -> OwnPaths {
    OWN.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

fn tools() -> Tools {
    crate::helpers::tools(&helpers_root(), &own())
}

fn cookie_file(work: &Path, cookies: &[CookieSpec]) -> Option<CookieFile> {
    if cookies.is_empty() {
        return None;
    }
    let list: Vec<Cookie> = cookies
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
    CookieFile::write(work, &list).ok()
}

fn work_dir(base: &Path, tag: &str) -> PathBuf {
    base.join(format!(".zendia-video-{tag}"))
}

/// Resolves `url` and reports it.
pub fn resolve(
    runtime: &Runtime,
    request_id: u64,
    url: String,
    cookies: Vec<CookieSpec>,
    options: VideoOptions,
    flat: bool,
    emit: Emit,
) {
    runtime.spawn_blocking(move || {
        let work = work_dir(&helpers_root().root, &format!("resolve-{request_id}"));
        let _ = std::fs::create_dir_all(&work);
        let jar = cookie_file(&work, &cookies);
        let event = match options::to_args(&options) {
            Err(e) => ServerToCore::VideoResolveFailed { request_id, message: e },
            Ok(args) => match ytdlp::resolve(
                &tools(),
                &work,
                jar.as_ref().map(CookieFile::path),
                &args,
                &url,
                flat,
                &Arc::new(AtomicBool::new(false)),
            ) {
                Ok(info) => ServerToCore::VideoResolved {
                    request_id,
                    info: Box::new(info),
                },
                Err(message) => ServerToCore::VideoResolveFailed { request_id, message },
            },
        };
        drop(jar);
        let _ = std::fs::remove_dir_all(&work);
        emit(event);
    });
}

/// Why a job goes to yt-dlp rather than Zendia's engine, or `None`.
pub fn needs_yt_dlp(job: &VideoJob, chosen: &[Format], info: &VideoInfo) -> Option<String> {
    if !job.use_engine {
        return Some("chosen in the video settings".into());
    }
    if info.is_live() || info.is_upcoming() {
        return Some("a live stream is recorded by yt-dlp".into());
    }
    if job.extract_audio.is_some() {
        return Some("converting the sound needs yt-dlp".into());
    }
    // What the engine route honours itself: the format choice, names, network and fragment settings.
    let mut rest = job.options.clone();
    rest.format = Default::default();
    rest.filesystem.output = None;
    rest.network = Default::default();
    rest.geo = Default::default();
    rest.selection = Default::default();
    rest.download.concurrent_fragments = None;
    rest.download.fragment_retries = None;
    rest.download.retries = None;
    rest.download.skip_unavailable_fragments = None;
    rest.extractor = Default::default();
    rest.general.no_playlist = false;
    if rest != VideoOptions::default() {
        return Some("post-processing (subtitles, thumbnails, chapters, SponsorBlock or metadata) needs yt-dlp".into());
    }
    if chosen.is_empty() {
        return Some("yt-dlp did not say which formats to fetch".into());
    }
    if let Some(f) = chosen.iter().find(|f| !f.engine_can_fetch()) {
        return Some(format!(
            "the {} protocol is fetched by yt-dlp",
            f.protocol.as_deref().unwrap_or("unknown")
        ));
    }
    None
}

/// The container two (or one) formats go into.
pub fn container(chosen: &[Format], wanted: Option<&str>) -> String {
    let exts: Vec<&str> = chosen.iter().filter_map(|f| f.ext.as_deref()).collect();
    zendia_download_protocol::video::choices::container(&exts, wanted)
}

/// The final path: the template's preview, kept inside `folder`.
pub fn final_path(folder: &Path, options: &VideoOptions, info: &VideoInfo, ext: &str) -> PathBuf {
    let tpl = options.filesystem.output.as_deref().unwrap_or(CLEAN_NAME);
    let name = template::preview(tpl, info, ext, None);
    let mut p = folder.to_path_buf();
    for part in name
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
    {
        p.push(part.chars().filter(|c| !c.is_control()).collect::<String>());
    }
    if p == folder {
        p.push(format!("video.{ext}"));
    }
    p
}

fn failed(id: u64, message: impl Into<String>) -> ServerToCore {
    let message = message.into();
    // Copy protection is final: no tool may save it, so the row says so and offers no retry.
    let drm = message.contains("DRM protected") || message.to_ascii_lowercase().contains("drm-protected");
    ServerToCore::Failed {
        id,
        kind: DownloadErrorKind::Other,
        message: if drm {
            "This video is copy-protected (DRM); no tool may save it".into()
        } else {
            message
        },
        retryable: !drm,
        retry_at_unix: None,
    }
}

/// Starts a video job.
pub fn start(runtime: &Runtime, id: u64, mut job: VideoJob, options: EngineOptions, emit: Emit) {
    // A job is one video: an address that also names a playlist (YouTube's `watch?v=…&list=…`) must not make yt-dlp
    // look up, or fetch, the whole list.
    job.options.general.no_playlist = true;
    let cancel = crate::archive::repair_flag(id);
    let handle = runtime.handle().clone();
    runtime.spawn_blocking(move || {
        let folder = PathBuf::from(&job.folder);
        // The job's work folder (partial streams, the cookie copy) is in the profile, not among the person's files.
        let work = work_dir(&helpers_root().root, &id.to_string());
        let _ = std::fs::create_dir_all(&work);
        let jar = cookie_file(&work, &job.cookies);
        let event = run_job(
            &handle,
            id,
            &job,
            &options,
            &folder,
            &work,
            jar.as_ref().map(CookieFile::path),
            &cancel,
            &emit,
        );
        drop(jar);
        let _ = std::fs::remove_dir_all(&work);
        crate::archive::repair_done(id, &cancel);
        if take_paused(id)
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

#[allow(clippy::too_many_arguments)]
fn run_job(
    handle: &tokio::runtime::Handle,
    id: u64,
    job: &VideoJob,
    options: &EngineOptions,
    folder: &Path,
    work: &Path,
    cookies: Option<&Path>,
    cancel: &Arc<AtomicBool>,
    emit: &Emit,
) -> ServerToCore {
    let tools = tools();
    let mut args = match options::to_args(&job.options) {
        Ok(a) => a,
        Err(e) => return failed(id, e),
    };
    args.extend(["--format".into(), job.selector.clone()]);
    let info = match ytdlp::resolve(&tools, work, cookies, &args, &job.url, false, cancel) {
        Ok(i) => i,
        Err(e) => return failed(id, e),
    };
    let chosen = info.chosen_formats();
    if let Some(reason) = needs_yt_dlp(job, &chosen, &info) {
        return via_yt_dlp(
            id, job, args, &info, &tools, folder, work, cookies, cancel, emit, &reason,
        );
    }
    emit(ServerToCore::VideoRoute {
        id,
        route: format!(
            "Fetched by Zendia's engine ({}), put together with ffmpeg",
            chosen
                .iter()
                .map(|f| f.protocol.clone().unwrap_or_default())
                .collect::<Vec<_>>()
                .join(" + ")
        ),
    });
    let ext = container(&chosen, job.options.format.merge_output_format.as_deref());
    let target = final_path(folder, &job.options, &info, &ext);
    let totals: Vec<Option<u64>> = chosen.iter().map(|f| f.estimated_size(info.duration)).collect();
    let total: Option<u64> = totals.iter().try_fold(0u64, |a, t| t.map(|t| a + t));
    let progress = Arc::new(Mutex::new((
        vec![0u64; chosen.len()],
        Instant::now(),
        Instant::now() - Duration::from_secs(1),
    )));
    let mut parts = Vec::new();
    for (i, f) in chosen.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return cancelled(id);
        }
        let report = {
            let (progress, emit) = (Arc::clone(&progress), Arc::clone(emit));
            move |bytes: u64| {
                let mut g = progress.lock().unwrap_or_else(|e| e.into_inner());
                g.0[i] = bytes;
                if g.2.elapsed() < Duration::from_millis(300) {
                    return;
                }
                g.2 = Instant::now();
                let done: u64 = g.0.iter().sum();
                let secs = g.1.elapsed().as_secs_f64().max(0.1);
                emit(ServerToCore::Progress {
                    id,
                    bytes_received: done,
                    total_bytes: total,
                    speed_bytes_per_sec: Some((done as f64 / secs) as u64),
                    average_speed_bytes_per_sec: Some((done as f64 / secs) as u64),
                    eta_secs: total
                        .and_then(|t| t.checked_sub(done))
                        .map(|left| (left as f64 / (done as f64 / secs).max(1.0)) as u64),
                    active_connections: 1,
                    segments: Vec::new(),
                    is_endless: false,
                    host_connection_limit: None,
                });
            }
        };
        let part = work.join(format!(
            "f{}.{}",
            sanitize(&f.format_id),
            f.ext.as_deref().unwrap_or("bin")
        ));
        if let Err(e) = handle.block_on(fetch_format(
            f,
            job.connections,
            &job.url,
            options,
            &part,
            cancel,
            report,
        )) {
            if cancel.load(Ordering::Relaxed) {
                return cancelled(id);
            }
            // The declared fallback: what the engine cannot fetch (SAMPLE-AES, a server that refuses it, an odd
            // stream), yt-dlp's own downloader tries, and the route says so.
            for p in parts.iter().chain([&part]) {
                remove_engine_part(p);
            }
            let reason = format!(
                "Zendia's engine could not fetch the {} stream ({e})",
                f.protocol.as_deref().unwrap_or("video")
            );
            return via_yt_dlp(
                id, job, args, &info, &tools, folder, work, cookies, cancel, emit, &reason,
            );
        }
        parts.push(part);
    }
    let Some(ffmpeg_tool) = tools.ffmpeg.clone() else {
        // Without ffmpeg a single file is kept as it is; two streams cannot be put together.
        if parts.len() == 1 && chosen[0].protocol.as_deref().is_some_and(|p| p.starts_with("http")) {
            return match std::fs::rename(&parts[0], &target) {
                Ok(()) => finished(id, &target),
                Err(e) => failed(id, e.to_string()),
            };
        }
        return failed(
            id,
            "ffmpeg is needed to put the video together: install it in Settings → Downloads → Helpers",
        );
    };
    if let Some(dir) = target.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = work.join(format!("merged.{ext}"));
    let merge = ffmpeg::merge_args(&parts[0], parts.get(1).map(PathBuf::as_path), &tmp);
    if let Err(e) = ffmpeg::run(&ffmpeg_tool.path, merge, work, cancel) {
        return if e == "cancelled" {
            cancelled(id)
        } else {
            failed(id, format!("putting the video together failed: {e}"))
        };
    }
    let target = zendia_download_extract::writer::unique_path(&target);
    match move_file(&tmp, &target) {
        Ok(()) => finished(id, &target),
        Err(e) => failed(id, e),
    }
}

/// Moves everything yt-dlp left in `out` (the video and any subtitles, thumbnail or description beside it) into
/// `folder`, keeping sub-folders a template made, under names not taken yet; where the main file went.
fn move_out(out: &Path, folder: &Path, main: &Path) -> Result<PathBuf, String> {
    let mut files = Vec::new();
    let mut stack = vec![out.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).map_err(|e| e.to_string())?.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                files.push(p);
            }
        }
    }
    // The video first, so it keeps the plain name when its subtitles would clash.
    files.sort_by_key(|p| p != main);
    let mut moved_main = None;
    for f in files {
        let Ok(rel) = f.strip_prefix(out) else { continue };
        let target = folder.join(rel);
        if let Some(dir) = target.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let target = zendia_download_extract::writer::unique_path(&target);
        move_file(&f, &target)?;
        if f == main {
            moved_main = Some(target);
        }
    }
    moved_main.ok_or_else(|| "yt-dlp's file was not where it said".into())
}

/// Removes leftovers of jobs a crash or a forced close cut off: work folders in the profile, and the ones older
/// versions kept in download folders (they may hold a copy of a site's cookies). Nothing runs yet when it is called.
pub fn sweep_leftovers(helper_root: &Path, download_dirs: &[PathBuf]) {
    let sweep = |dir: &Path, prefixes: &[&str]| {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if prefixes.iter().any(|p| name.starts_with(p)) && e.path().is_dir() {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    };
    sweep(helper_root, &[".zendia-video-", ".zendia-gallery-"]);
    for d in download_dirs {
        sweep(d, &[".zendia-video-"]);
    }
}

/// Removes a stream the engine fetched, with the engine's partial file and its notes beside it.
fn remove_engine_part(path: &Path) {
    let _ = std::fs::remove_file(path);
    for suffix in [".zdl.part", ".zdl.json"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(name));
    }
}

/// The job through yt-dlp's own downloader (post-processing, live recording, protocols and encryption the engine
/// leaves to it), saying why.
#[allow(clippy::too_many_arguments)]
fn via_yt_dlp(
    id: u64,
    job: &VideoJob,
    mut args: Vec<String>,
    info: &VideoInfo,
    tools: &Tools,
    folder: &Path,
    work: &Path,
    cookies: Option<&Path>,
    cancel: &Arc<AtomicBool>,
    emit: &Emit,
    reason: &str,
) -> ServerToCore {
    emit(ServerToCore::VideoRoute {
        id,
        route: format!("Downloaded by yt-dlp: {reason}"),
    });
    let live = info.is_live();
    if live {
        // A partial recording stays playable, so Stop and keep has something to keep.
        args.push("--hls-use-mpegts".into());
    }
    if let Some(fmt) = &job.extract_audio {
        args.extend(["--extract-audio".into(), "--audio-format".into(), fmt.clone()]);
    }
    if job.options.filesystem.output.is_none() {
        args.extend(["--output".into(), CLEAN_NAME.into()]);
    }
    let started = Instant::now();
    let emit2 = Arc::clone(emit);
    // yt-dlp finishes the file in the work folder and Zendia moves it into place: a file of the same name already
    // there is never taken for this one ("already downloaded") nor replaced; the new one gets a numbered name.
    let out = work.join("out");
    let _ = std::fs::create_dir_all(&out);
    let done = ytdlp::download(tools, work, &out, cookies, &args, &job.url, cancel, move |r| {
        if let Report::Progress(p) = r {
            emit2(ServerToCore::Progress {
                id,
                bytes_received: p.downloaded_bytes.unwrap_or(0),
                total_bytes: p.total(),
                speed_bytes_per_sec: p.speed.map(|s| s as u64),
                average_speed_bytes_per_sec: p
                    .downloaded_bytes
                    .map(|d| (d as f64 / started.elapsed().as_secs_f64().max(0.1)) as u64),
                eta_secs: p.eta.map(|e| e as u64),
                active_connections: 1,
                segments: Vec::new(),
                is_endless: live,
                host_connection_limit: None,
            });
        }
    })
    .and_then(|path| move_out(&out, folder, &path));
    match done {
        Ok(path) => finished(id, &path),
        Err(e) if e == "cancelled" && take_stop_keep(id) => {
            match keep_partial(work, folder, tools.ffmpeg.as_ref().map(|f| f.path.as_path())) {
                Ok(path) => finished(id, &path),
                Err(e) => failed(id, format!("the recording could not be kept: {e}")),
            }
        }
        Err(e) if e == "cancelled" => cancelled(id),
        Err(e) => failed(id, e),
    }
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn finished(id: u64, path: &Path) -> ServerToCore {
    let total = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    ServerToCore::Finished {
        id,
        target_path: path.to_string_lossy().into_owned(),
        filename: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        total_bytes: total,
        digest: None,
    }
}

fn cancelled(id: u64) -> ServerToCore {
    ServerToCore::Failed {
        id,
        kind: DownloadErrorKind::Cancelled,
        message: "cancelled".into(),
        retryable: false,
        retry_at_unix: None,
    }
}

/// Fetches one format into `out` with Zendia's engine.
async fn fetch_format(
    f: &Format,
    connections: u32,
    page: &str,
    options: &EngineOptions,
    out: &Path,
    cancel: &Arc<AtomicBool>,
    report: impl Fn(u64) + Send + Sync + 'static,
) -> Result<(), String> {
    let folder = out.parent().unwrap_or(Path::new(".")).to_string_lossy().into_owned();
    let url = f.url.clone().ok_or("the format has no address")?;
    let connections = if connections == 0 { 8 } else { connections.clamp(1, 32) };
    let mut spec = DownloadSpec::new(url.clone(), folder).with_max_connections(connections);
    let plan = FetchPlan {
        concurrency: connections as usize,
        ..FetchPlan::default()
    };
    spec.extra_headers = f.http_headers.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    spec.referrer.get_or_insert_with(|| page.to_string());
    match f.protocol.as_deref() {
        Some("m3u8" | "m3u8_native") => {
            let u = Url::parse(&url).map_err(|e| e.to_string())?;
            streams::download_hls(&spec, options, &u, out, plan, Arc::clone(cancel), move |_, _, b| {
                report(b)
            })
            .await
            .map(|_| ())
            .map_err(|e| e.message)
        }
        Some("http_dash_segments") => {
            let base = f
                .fragment_base_url
                .as_deref()
                .map(Url::parse)
                .transpose()
                .map_err(|e| e.to_string())?;
            let frags = f
                .fragments
                .iter()
                .map(|fr| {
                    let uri = match (&fr.url, &fr.path, &base) {
                        (Some(u), _, _) => Url::parse(u).map_err(|e| e.to_string()),
                        (None, Some(p), Some(b)) => b.join(p).map_err(|e| e.to_string()),
                        _ => Err("a fragment without an address".to_string()),
                    }?;
                    Ok(Fragment {
                        uri,
                        range: None,
                        aes: None,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            streams::fetch_fragments(&spec, options, frags, out, plan, Arc::clone(cancel), move |_, _, b| {
                report(b)
            })
            .await
            .map(|_| ())
            .map_err(|e| e.message)
        }
        _ => {
            spec.filename = FilenameChoice::Explicit(
                out.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            );
            spec.overwrite_existing = true;
            let control = Arc::new(TransferControl::new());
            let (c2, ctl) = (Arc::clone(cancel), Arc::clone(&control));
            let watcher = tokio::spawn(async move {
                while !c2.load(Ordering::Relaxed) {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                ctl.request_cancel();
            });
            let r = run_download(0, &spec, None, control, options, move |ev| {
                if let ServerToCore::Progress { bytes_received, .. } = ev {
                    report(bytes_received);
                }
            })
            .await;
            watcher.abort();
            match r.map_err(|e| e.message)? {
                TransferOutcome::Completed { target_path, .. } => {
                    if target_path != out {
                        std::fs::rename(&target_path, out).map_err(|e| e.to_string())?;
                    }
                    Ok(())
                }
                _ => Err("the stream stopped before the end".into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(id: &str, ext: &str, protocol: &str) -> Format {
        Format {
            format_id: id.into(),
            ext: Some(ext.into()),
            protocol: Some(protocol.into()),
            ..Format::default()
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("zdl-video-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// yt-dlp's file moves into place beside a file of the same name, never over it, with its subtitles.
    #[test]
    fn a_finished_file_moves_in_under_a_free_name() {
        let base = scratch("move");
        let (out, folder) = (base.join("work/out"), base.join("Music"));
        std::fs::create_dir_all(&out).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Teh Hijau.m4a"), b"an older song").unwrap();
        std::fs::write(out.join("Teh Hijau.m4a"), b"the new one").unwrap();
        std::fs::write(out.join("Teh Hijau.en.vtt"), b"WEBVTT").unwrap();
        let moved = move_out(&out, &folder, &out.join("Teh Hijau.m4a")).unwrap();
        assert_eq!(moved, folder.join("Teh Hijau (2).m4a"));
        assert_eq!(std::fs::read(&moved).unwrap(), b"the new one");
        assert_eq!(std::fs::read(folder.join("Teh Hijau.m4a")).unwrap(), b"an older song");
        assert!(folder.join("Teh Hijau.en.vtt").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Work folders a crash left behind go at startup, in the profile and in download folders; nothing else does.
    #[test]
    fn leftovers_of_cut_off_jobs_are_swept() {
        let base = scratch("sweep");
        let (helpers, downloads) = (base.join("helpers"), base.join("Downloads"));
        for d in [
            helpers.join(".zendia-video-7"),
            helpers.join(".zendia-gallery-3"),
            helpers.join("yt-dlp"),
            downloads.join(".zendia-video-36"),
            downloads.join("Video"),
        ] {
            std::fs::create_dir_all(&d).unwrap();
        }
        std::fs::write(downloads.join(".zendia-video-36/cookies.txt"), b"# a site's cookies").unwrap();
        sweep_leftovers(&helpers, std::slice::from_ref(&downloads));
        assert!(!helpers.join(".zendia-video-7").exists() && !helpers.join(".zendia-gallery-3").exists());
        assert!(!downloads.join(".zendia-video-36").exists());
        assert!(helpers.join("yt-dlp").is_dir() && downloads.join("Video").is_dir());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn routes_containers_and_names() {
        let info = VideoInfo {
            id: Some("abc".into()),
            title: Some("A/B talk".into()),
            ..VideoInfo::default()
        };
        let job = VideoJob {
            use_engine: true,
            ..VideoJob::default()
        };
        let both = vec![fmt("137", "mp4", "https"), fmt("140", "m4a", "https")];
        assert_eq!(needs_yt_dlp(&job, &both, &info), None);
        assert_eq!(container(&both, None), "mp4");
        assert_eq!(
            container(&[fmt("1", "webm", "https"), fmt("2", "m4a", "https")], None),
            "mkv"
        );
        let rtmp = vec![fmt("1", "flv", "rtmp")];
        assert!(needs_yt_dlp(&job, &rtmp, &info).unwrap().contains("rtmp"));
        let mut post = job.clone();
        post.options.post.embed_chapters = true;
        assert!(needs_yt_dlp(&post, &both, &info).unwrap().contains("post-processing"));
        let drm = failed(1, "This format is DRM protected; Try selecting another format");
        assert!(
            matches!(drm, ServerToCore::Failed { retryable: false, ref message, .. } if message.contains("copy-protected"))
        );
        let mut audio = job.clone();
        audio.extract_audio = Some("mp3".into());
        assert!(needs_yt_dlp(&audio, &both, &info).is_some());
        let p = final_path(Path::new("/dl"), &VideoOptions::default(), &info, "mp4");
        assert_eq!(p, PathBuf::from("/dl/A_B talk.mp4"), "the title alone");
        let mut climb = VideoOptions::default();
        climb.filesystem.output = Some("../../%(title)s.%(ext)s".into());
        assert_eq!(
            final_path(Path::new("/dl"), &climb, &info, "mp4"),
            PathBuf::from("/dl/A_B talk.mp4")
        );
    }

    /// Real network: installs yt-dlp (signature and digest checked), then fetches a short public video through
    /// Zendia's engine and puts it together with ffmpeg. Run with `--ignored`.
    #[test]
    #[ignore = "uses the network and downloads yt-dlp"]
    fn a_real_video_through_the_engine() {
        // ZENDIA_VIDEO_URL, ZENDIA_VIDEO_SELECTOR, ZENDIA_VIDEO_ENGINE=0 (yt-dlp downloads), ZENDIA_VIDEO_AUDIO=mp3,
        // ZENDIA_VIDEO_STOP_KEEP=<seconds> (a live stream: stop and keep), ZENDIA_HELPERS_DIR (reuse installed helpers).
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let root = std::env::temp_dir().join(format!("zendia-video-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("dl")).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let emit: Emit = Arc::new(move |e| {
            let _ = tx.send(e);
        });
        match env("ZENDIA_HELPERS_DIR") {
            Some(dir) => set_root(PathBuf::from(dir)),
            None => {
                set_root(root.join("helpers"));
                rt.block_on(crate::helpers::install(
                    helpers_root(),
                    "yt-dlp".into(),
                    None,
                    EngineOptions::default(),
                    Arc::clone(&emit),
                ));
                let mut installed = false;
                while let Ok(e) = rx.try_recv() {
                    match e {
                        ServerToCore::HelperInstalled { version, .. } => {
                            eprintln!("installed yt-dlp {version}");
                            installed = true;
                        }
                        ServerToCore::HelperFailed { message, .. } => panic!("install failed: {message}"),
                        _ => {}
                    }
                }
                assert!(installed);
            }
        }
        let job = VideoJob {
            url: env("ZENDIA_VIDEO_URL").unwrap_or_else(|| "https://www.youtube.com/watch?v=jNQXAC9IVRw".into()),
            selector: env("ZENDIA_VIDEO_SELECTOR").unwrap_or_else(|| "bv*[height<=360]+ba/b[height<=360]".into()),
            extract_audio: env("ZENDIA_VIDEO_AUDIO"),
            folder: root.join("dl").to_string_lossy().into_owned(),
            use_engine: env("ZENDIA_VIDEO_ENGINE").as_deref() != Some("0"),
            connections: env("ZENDIA_VIDEO_CONNECTIONS")
                .and_then(|c| c.parse().ok())
                .unwrap_or(8),
            ..VideoJob::default()
        };
        let stop_after = env("ZENDIA_VIDEO_STOP_KEEP").and_then(|s| s.parse::<u64>().ok());
        let started = Instant::now();
        start(&rt, 1, job, EngineOptions::default(), emit);
        let mut last = 0u64;
        let mut stopped = false;
        loop {
            if let Some(secs) = stop_after
                && !stopped
                && started.elapsed() > Duration::from_secs(secs)
            {
                eprintln!("stop and keep after {secs}s ({last} bytes so far)");
                stop_keep(1);
                stopped = true;
            }
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(ServerToCore::VideoRoute { route, .. }) => eprintln!("route: {route}"),
                Ok(ServerToCore::Progress {
                    bytes_received,
                    is_endless,
                    ..
                }) => {
                    if bytes_received / 10_000_000 != last / 10_000_000 {
                        eprintln!("  {} MB (endless: {is_endless})", bytes_received / 1_000_000);
                    }
                    last = bytes_received;
                }
                Ok(ServerToCore::Finished {
                    target_path,
                    total_bytes,
                    ..
                }) => {
                    let secs = started.elapsed().as_secs_f64();
                    eprintln!(
                        "finished {target_path} ({total_bytes} bytes) in {secs:.1}s, {:.2} MB/s",
                        total_bytes as f64 / secs / 1e6
                    );
                    break;
                }
                Ok(ServerToCore::Failed { message, .. }) => panic!("the video failed: {message}"),
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    assert!(started.elapsed() < Duration::from_secs(1200), "took too long");
                }
                Err(e) => panic!("{e}"),
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Installs one helper for real (ZENDIA_HELPER_NAME, into ZENDIA_HELPERS_DIR), checked as Settings' button does.
    #[test]
    #[ignore = "uses the network"]
    fn install_a_helper_for_real() {
        let name = std::env::var("ZENDIA_HELPER_NAME").unwrap_or_else(|_| "gallery-dl".into());
        let dir = PathBuf::from(std::env::var("ZENDIA_HELPERS_DIR").expect("ZENDIA_HELPERS_DIR"));
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let emit: Emit = Arc::new(move |e| {
            let _ = tx.send(e);
        });
        rt.block_on(crate::helpers::install(
            HelpersDir::new(dir),
            name,
            None,
            EngineOptions::default(),
            emit,
        ));
        let mut ok = false;
        while let Ok(e) = rx.try_recv() {
            match e {
                ServerToCore::HelperInstalled { name, version } => {
                    eprintln!("installed {name} {version}");
                    ok = true;
                }
                ServerToCore::HelperFailed { name, message } => panic!("{name}: {message}"),
                _ => {}
            }
        }
        assert!(ok);
    }
}
