// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Standalone CLI wrapper around [`zendia_download_lab::LabServer`] for manual and Xvfb end-to-end testing.

use std::path::PathBuf;
use std::process::ExitCode;
use zendia_download_lab::LabServer;

#[tokio::main]
async fn main() -> ExitCode {
    let mut bind_addr = "127.0.0.1:0".to_string();
    let mut root_dir: Option<PathBuf> = None;
    let mut ftp = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bind" => {
                if let Some(v) = args.next() {
                    bind_addr = v;
                }
            }
            "--port" => {
                if let Some(p) = args.next() {
                    bind_addr = format!("127.0.0.1:{p}");
                }
            }
            // Also serve `--dir` over anonymous FTP (on a port of its own, printed as `FTP …`).
            "--ftp" => ftp = true,
            "--dir" => {
                if let Some(d) = args.next() {
                    root_dir = Some(PathBuf::from(d));
                }
            }
            other => {
                eprintln!("zendia-download-lab: unknown flag `{other}`");
                return ExitCode::FAILURE;
            }
        }
    }

    let mut server = match LabServer::start(&bind_addr, root_dir.clone()).await {
        Ok(s) => s,
        Err(err) => {
            eprintln!("zendia-download-lab: failed to bind `{bind_addr}`: {err}");
            return ExitCode::FAILURE;
        }
    };

    println!("LISTENING {}", server.base_url());
    let mut ftp_server = None;
    if ftp {
        let f = match zendia_download_lab::ftp::FtpLabServer::start(
            zendia_download_lab::ftp::FtpTls::None,
            Vec::new(),
            true,
        )
        .await
        {
            Ok(f) => f,
            Err(err) => {
                eprintln!("zendia-download-lab: FTP failed to start: {err}");
                return ExitCode::FAILURE;
            }
        };
        if let Some(root) = &root_dir {
            let mut stack = vec![root.clone()];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if let (Ok(rel), Ok(bytes)) = (path.strip_prefix(root), std::fs::read(&path)) {
                        f.add_file(
                            &format!("/{}", rel.to_string_lossy()),
                            zendia_download_lab::ftp::FtpFile::Bytes(bytes),
                        );
                    }
                }
            }
        }
        println!("FTP {}", f.url("/"));
        ftp_server = Some(f);
    }
    let _ = tokio::signal::ctrl_c().await;
    if let Some(mut f) = ftp_server {
        f.shutdown();
    }
    server.shutdown();
    ExitCode::SUCCESS
}
