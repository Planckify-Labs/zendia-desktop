// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! `zendia-download-cli`: downloads without a window, through Zendia's download engine (several connections, resume
//! from where a previous run stopped), or a video through yt-dlp. `--json` prints progress and the end as JSON lines.
//! Exit codes: 0 done, 1 a download failed, 2 usage, 130 interrupted.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use zendia_download_engine::{EngineOptions, TransferControl, TransferOutcome, run_download};
use zendia_download_helpers::detect::{self, OwnPaths};
use zendia_download_helpers::layout::HelpersDir;
use zendia_download_helpers::ytdlp::{self, Report};
use zendia_download_protocol::{DownloadSpec, FilenameChoice, ServerToCore};

const USAGE: &str = "\
Usage:
  zendia-download-cli get <address>... [-o FOLDER] [-c CONNECTIONS] [--name NAME] [--json]
  zendia-download-cli resume <address>... [-o FOLDER]     (the same as get: a partial file goes on)
  zendia-download-cli video <address> [-q QUALITY] [-o FOLDER] [--json]
                                    QUALITY: best (default), 1080p, 720p, 480p, audio
To add a download to the running Zendia instead: zendia --download <address>";

struct Args {
    command: String,
    addresses: Vec<String>,
    folder: PathBuf,
    connections: u32,
    name: Option<String>,
    quality: String,
    json: bool,
}

fn parse() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let command = it.next().ok_or("no command")?;
    let mut a = Args {
        command,
        addresses: Vec::new(),
        folder: std::env::current_dir().map_err(|e| e.to_string())?,
        connections: 8,
        name: None,
        quality: "best".into(),
        json: false,
    };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-o" | "--folder" => a.folder = PathBuf::from(it.next().ok_or("-o needs a folder")?),
            "-c" | "--connections" => {
                a.connections = it.next().and_then(|c| c.parse().ok()).ok_or("-c needs a number")?;
            }
            "--name" => a.name = Some(it.next().ok_or("--name needs a name")?),
            "-q" | "--quality" => a.quality = it.next().ok_or("-q needs a quality")?,
            "--json" => a.json = true,
            "-h" | "--help" => return Err(String::new()),
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            s => a.addresses.push(s.to_string()),
        }
    }
    if a.addresses.is_empty() {
        return Err("no address".into());
    }
    if !matches!(a.command.as_str(), "get" | "resume" | "video") {
        return Err(format!("unknown command {}", a.command));
    }
    Ok(a)
}

fn say(json: bool, event: serde_json::Value, human: impl FnOnce() -> String) {
    if json {
        println!("{event}");
    } else {
        eprintln!("{}", human());
    }
}

fn mb(b: u64) -> String {
    format!("{:.1} MB", b as f64 / 1e6)
}

async fn get(a: &Args, url: &str, cancel: &Arc<AtomicBool>) -> Result<(), String> {
    let mut spec = DownloadSpec::new(url, a.folder.to_string_lossy().into_owned())
        .with_max_connections(a.connections.clamp(1, 32));
    if let Some(n) = &a.name {
        spec.filename = FilenameChoice::Explicit(n.clone());
    }
    let control = Arc::new(TransferControl::new());
    {
        let (c, ctl) = (Arc::clone(cancel), Arc::clone(&control));
        tokio::spawn(async move {
            while !c.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            ctl.request_cancel();
        });
    }
    let json = a.json;
    let url_owned = url.to_string();
    let mut last = Instant::now() - Duration::from_secs(1);
    let out = run_download(1, &spec, None, control, &EngineOptions::default(), move |e| {
        if let ServerToCore::Progress { bytes_received, total_bytes, speed_bytes_per_sec, active_connections, .. } = e
            && last.elapsed() >= Duration::from_millis(if json { 1000 } else { 250 })
        {
            last = Instant::now();
            let speed = speed_bytes_per_sec.unwrap_or(0);
            if json {
                println!(
                    "{}",
                    serde_json::json!({"event": "progress", "url": url_owned, "done": bytes_received, "total": total_bytes, "speed": speed, "connections": active_connections})
                );
            } else {
                let pct = total_bytes.filter(|t| *t > 0).map(|t| format!("{:>3}% ", bytes_received * 100 / t)).unwrap_or_default();
                eprint!("\r{pct}{} of {} · {}/s · {active_connections} connections   ", mb(bytes_received), total_bytes.map(mb).unwrap_or("?".into()), mb(speed));
                let _ = std::io::stderr().flush();
            }
        }
    })
    .await;
    if !a.json {
        eprintln!();
    }
    match out {
        Ok(TransferOutcome::Completed { target_path, .. }) => {
            let bytes = std::fs::metadata(&target_path).map(|m| m.len()).unwrap_or(0);
            say(
                a.json,
                serde_json::json!({"event": "done", "url": url, "path": target_path, "bytes": bytes}),
                || format!("Saved {} ({})", target_path.display(), mb(bytes)),
            );
            Ok(())
        }
        Ok(_) => Err("stopped".into()),
        Err(e) => Err(e.message),
    }
}

/// Zendia's own helpers folder (the default profile), when present.
fn helpers_dir() -> HelpersDir {
    if let Ok(dir) = std::env::var("ZENDIA_HELPERS_DIR") {
        return HelpersDir::new(PathBuf::from(dir));
    }
    let data = std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share"));
    HelpersDir::new(data.join("Ladybird/Profiles/default/download-helpers"))
}

async fn video(a: &Args, url: &str, cancel: &Arc<AtomicBool>) -> Result<(), String> {
    let tools = detect::find(
        &helpers_dir(),
        &OwnPaths::default(),
        std::env::var_os("PATH").as_deref(),
    );
    if tools.yt_dlp.is_none() {
        return Err(
            "yt-dlp is not installed: Zendia installs it (Settings -> Downloads -> Helpers), or put it on PATH".into(),
        );
    }
    let selector = match a.quality.as_str() {
        "best" => "bv*+ba/b".to_string(),
        "audio" => "ba/b".to_string(),
        q if q.ends_with('p') && q[..q.len() - 1].parse::<u32>().is_ok() => {
            let h = &q[..q.len() - 1];
            format!("bv*[height<={h}]+ba/b[height<={h}]")
        }
        q => return Err(format!("unknown quality {q}")),
    };
    let work = std::env::temp_dir().join(format!("zendia-download-cli-{}", std::process::id()));
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let args = vec![
        "--format".to_string(),
        selector,
        "--output".into(),
        "%(title)s [%(id)s].%(ext)s".into(),
    ];
    let json = a.json;
    let result = ytdlp::download(&tools, &work, &a.folder, None, &args, url, cancel, move |r| {
        if let Report::Progress(p) = r {
            let done = p.downloaded_bytes.unwrap_or(0);
            if json {
                println!(
                    "{}",
                    serde_json::json!({"event": "progress", "done": done, "total": p.total(), "speed": p.speed.map(|s| s as u64)})
                );
            } else {
                eprint!("\r{} of {}   ", mb(done), p.total().map(mb).unwrap_or("?".into()));
            }
        }
    });
    let _ = std::fs::remove_dir_all(&work);
    if !a.json {
        eprintln!();
    }
    let path = result?;
    let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    say(
        a.json,
        serde_json::json!({"event": "done", "url": url, "path": path, "bytes": bytes}),
        || format!("Saved {} ({})", path.display(), mb(bytes)),
    );
    Ok(())
}

#[tokio::main]
async fn main() {
    let a = match parse() {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("zendia-download-cli: {e}");
            }
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let c = Arc::clone(&cancel);
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                c.store(true, Ordering::Relaxed);
            }
        });
    }
    let mut failed = false;
    for url in &a.addresses {
        let r = if a.command == "video" {
            video(&a, url, &cancel).await
        } else {
            get(&a, url, &cancel).await
        };
        if cancel.load(Ordering::Relaxed) {
            say(a.json, serde_json::json!({"event": "interrupted", "url": url}), || {
                "Interrupted: run the same command again to go on".to_string()
            });
            std::process::exit(130);
        }
        if let Err(e) = r {
            failed = true;
            say(
                a.json,
                serde_json::json!({"event": "error", "url": url, "message": e}),
                || format!("{url}: {e}"),
            );
        }
    }
    std::process::exit(if failed { 1 } else { 0 });
}
