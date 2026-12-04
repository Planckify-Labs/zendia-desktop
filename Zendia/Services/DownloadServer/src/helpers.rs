// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Installing and updating helper programs: download with the engine, check the digest (and for yt-dlp the
//! signature of its checksum file), unpack, self-test, then switch; a failed self-test leaves the old version.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use url::Url;
use zendia_download_engine::transfer::fetch_bytes;
use zendia_download_engine::{EngineOptions, TransferControl, run_download};
use zendia_download_helpers::detect::{self, OwnPaths, Source, Tools};
use zendia_download_helpers::layout::{HelpersDir, exe};
use zendia_download_helpers::manifest::{self, HelperSpec};
use zendia_download_helpers::verify::{YT_DLP_KEY, parse_sums, sha256_file, verify_signature};
use zendia_download_protocol::video::job::HelperState;
use zendia_download_protocol::{DownloadSpec, FilenameChoice, ServerToCore};

/// The helpers this server knows, and where they are.
pub fn tools(root: &HelpersDir, own: &OwnPaths) -> Tools {
    detect::find(root, own, std::env::var_os("PATH").as_deref())
}

fn source_name(s: Source) -> String {
    match s {
        Source::Own => "own",
        Source::Managed => "managed",
        Source::System => "system",
    }
    .into()
}

/// What to report about every helper.
pub fn status(root: &HelpersDir, own: &OwnPaths) -> Vec<HelperState> {
    let m = manifest::built_in();
    let t = tools(root, own);
    let state = |name: &str, found: Option<&detect::Found>, version_args: &[String]| HelperState {
        name: name.into(),
        path: found.map(|f| f.path.to_string_lossy().into_owned()),
        source: found.map(|f| source_name(f.source)),
        version: found.and_then(|f| detect::version_of(&f.path, version_args)),
        pinned: m.get(name).map(|s| s.version.clone()),
        latest: None,
        previous: root.previous(name),
    };
    let args = |name: &str| {
        m.get(name)
            .map(|s| s.version_args.clone())
            .unwrap_or_else(|| vec!["--version".into()])
    };
    let mut out = vec![
        state("yt-dlp", t.yt_dlp.as_ref(), &args("yt-dlp")),
        state("ffmpeg", t.ffmpeg.as_ref(), &args("ffmpeg")),
        state("gallery-dl", t.gallery_dl.as_ref(), &args("gallery-dl")),
        state("7-zip", t.seven_zip.as_ref(), &[]),
    ];
    match &t.js_runtime {
        Some((name, f)) => out.push(state(name, Some(f), &["--version".into()])),
        None => out.push(state("deno", None, &[])),
    }
    out
}

fn fail(name: &str, message: impl Into<String>) -> ServerToCore {
    ServerToCore::HelperFailed {
        name: name.into(),
        message: message.into(),
    }
}

/// Installs `name` (the pinned version, or for yt-dlp `version` when given: a newer release whose checksum file is
/// signed by yt-dlp's key), reporting through `emit`.
pub async fn install(
    root: HelpersDir,
    name: String,
    version: Option<String>,
    options: EngineOptions,
    emit: Arc<dyn Fn(ServerToCore) + Send + Sync>,
) {
    let m = manifest::built_in();
    let Some(mut spec) = m.get(&name).cloned() else {
        emit(fail(&name, "Zendia does not install this program"));
        return;
    };
    if let Some(v) = version.filter(|v| *v != spec.version) {
        if spec.sums.is_none() {
            emit(fail(
                &name,
                "only signed releases can be installed outside the pinned version",
            ));
            return;
        }
        spec.version = v;
    }
    match install_spec(&root, &name, &spec, &options, &emit).await {
        Ok(v) => emit(ServerToCore::HelperInstalled { name, version: v }),
        Err(e) => emit(fail(&name, e)),
    }
}

async fn install_spec(
    root: &HelpersDir,
    name: &str,
    spec: &HelperSpec,
    options: &EngineOptions,
    emit: &Arc<dyn Fn(ServerToCore) + Send + Sync>,
) -> Result<String, String> {
    let asset = spec
        .asset()
        .ok_or_else(|| format!("no {name} build for this system ({})", manifest::platform_key()))?
        .clone();
    let probe = DownloadSpec::new(spec.url_for(&asset.file), root.root.to_string_lossy());
    // The digest: pinned, and for yt-dlp also in its signed checksum file (an unpinned version uses that alone).
    let mut digest = asset.sha256.clone();
    if let (Some(sums), Some(sig)) = (&spec.sums, &spec.signature) {
        let url = |f: &str| Url::parse(&spec.url_for(f)).map_err(|e| e.to_string());
        let sums_bytes = fetch_bytes(&probe, options, &url(sums)?, None, 1 << 20)
            .await
            .map_err(|e| e.message)?;
        let sig_bytes = fetch_bytes(&probe, options, &url(sig)?, None, 1 << 16)
            .await
            .map_err(|e| e.message)?;
        verify_signature(
            &sums_bytes,
            &sig_bytes,
            YT_DLP_KEY,
            spec.key_fingerprint.as_deref().unwrap_or(""),
        )?;
        let listed = parse_sums(&String::from_utf8_lossy(&sums_bytes))
            .remove(&asset.file)
            .ok_or("the signed checksum file does not list this build")?;
        if spec.version == manifest::built_in()[name].version && listed != digest {
            return Err("the signed checksum differs from the pinned one".into());
        }
        digest = listed;
    }
    let version_dir = root.version_dir(name, &spec.version);
    let staging = version_dir.with_extension("partial");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let mut dl = DownloadSpec::new(spec.url_for(&asset.file), staging.to_string_lossy());
    dl.filename = FilenameChoice::Explicit(asset.file.clone());
    dl.overwrite_existing = true;
    let emit2 = Arc::clone(emit);
    let name2 = name.to_string();
    let outcome = run_download(0, &dl, None, Arc::new(TransferControl::new()), options, move |ev| {
        if let ServerToCore::Progress {
            bytes_received,
            total_bytes,
            ..
        } = ev
        {
            emit2(ServerToCore::HelperProgress {
                name: name2.clone(),
                done: bytes_received,
                total: total_bytes,
            });
        }
    })
    .await
    .map_err(|e| e.message)?;
    let zendia_download_engine::TransferOutcome::Completed { target_path, .. } = outcome else {
        return Err("the download stopped before the end".into());
    };
    let file: PathBuf = target_path;
    let have = sha256_file(&file).map_err(|e| e.to_string())?;
    if have != digest {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("the download does not match its digest (got {have})"));
    }
    let _ = std::fs::remove_dir_all(&version_dir);
    std::fs::create_dir_all(&version_dir).map_err(|e| e.to_string())?;
    let programs: Vec<&str> = std::iter::once(spec.executable.as_str())
        .chain(spec.companions.iter().map(String::as_str))
        .collect();
    let lower = asset.file.to_ascii_lowercase();
    if lower.ends_with(".zip") || lower.ends_with(".tar.xz") || lower.ends_with(".tar.gz") {
        let unpacked = staging.join("unpacked");
        zendia_download_extract::extract(
            &file,
            &unpacked,
            &zendia_download_extract::ExtractOptions::default(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .map_err(|e| e.to_string())?;
        let inner = asset.inner.as_deref().map(|i| unpacked.join(i)).unwrap_or(unpacked);
        for p in &programs {
            let from = inner.join(exe(p));
            std::fs::rename(&from, version_dir.join(exe(p))).map_err(|e| format!("{}: {e}", from.display()))?;
        }
    } else {
        std::fs::rename(&file, version_dir.join(exe(&spec.executable))).map_err(|e| e.to_string())?;
    }
    for p in &programs {
        make_executable(&version_dir.join(exe(p)))?;
    }
    let _ = std::fs::remove_dir_all(&staging);
    // Self-test before switching: the program runs and says its version.
    let program = version_dir.join(exe(&spec.executable));
    if detect::version_of(&program, &spec.version_args).is_none() {
        let _ = std::fs::remove_dir_all(&version_dir);
        return Err("the new version did not start; the old one stays".into());
    }
    root.switch(name, &spec.version).map_err(|e| e.to_string())?;
    let _ = root.prune(name);
    Ok(spec.version.clone())
}

#[cfg(unix)]
fn make_executable(p: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())
}

#[cfg(not(unix))]
fn make_executable(_p: &Path) -> Result<(), String> {
    Ok(())
}

/// Asks GitHub for yt-dlp's latest release; reports it when it differs from the one in use.
pub async fn check_updates(root: HelpersDir, options: EngineOptions, emit: Arc<dyn Fn(ServerToCore) + Send + Sync>) {
    let url = Url::parse("https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest").expect("static");
    let mut spec = DownloadSpec::new(url.to_string(), root.root.to_string_lossy());
    spec.extra_headers
        .push(("Accept".into(), "application/vnd.github+json".into()));
    let Ok(body) = fetch_bytes(&spec, &options, &url, None, 1 << 22).await else {
        return;
    };
    let Some(tag) = serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .and_then(|v| v.get("tag_name").and_then(|t| t.as_str()).map(str::to_string))
        .filter(|t| t.len() <= 32 && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '.'))
    else {
        return;
    };
    let current = root
        .current("yt-dlp")
        .unwrap_or_else(|| manifest::built_in()["yt-dlp"].version.clone());
    if tag > current {
        emit(ServerToCore::HelperUpdate {
            name: "yt-dlp".into(),
            latest: tag,
        });
    }
}
