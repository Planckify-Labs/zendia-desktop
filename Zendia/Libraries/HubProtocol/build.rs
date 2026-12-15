/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

use std::env;
use std::error::Error;
use std::path::PathBuf;
use std::process::Command;

fn main() -> Result<(), Box<dyn Error>> {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    let output = out_dir.join("HubProtocol.rs");
    let depfile = out_dir.join("HubProtocol.inputs");

    let script = manifest_dir.join("generate.py");
    let messages = manifest_dir.join("messages.txt");
    let handwritten = manifest_dir.join("src/ipc_types.rs");
    let args = [
        script.as_os_str(),
        "--messages".as_ref(),
        messages.as_os_str(),
        "--handwritten".as_ref(),
        handwritten.as_os_str(),
        "--output".as_ref(),
        output.as_os_str(),
        "--depfile".as_ref(),
        depfile.as_os_str(),
    ];
    let status = run_python(&args)?;
    if !status.success() {
        return Err("Generating the Hub protocol failed".into());
    }

    println!("cargo:rerun-if-changed={}", manifest_dir.join("generate.py").display());
    println!(
        "cargo:rerun-if-changed={}",
        manifest_dir.join("src/ipc_types.rs").display()
    );
    for input in std::fs::read_to_string(&depfile)?.lines() {
        println!("cargo:rerun-if-changed={input}");
    }
    Ok(())
}

fn run_python(args: &[&std::ffi::OsStr]) -> Result<std::process::ExitStatus, Box<dyn Error>> {
    if let Some(py) = env::var_os("PYTHON").filter(|v| !v.is_empty()) {
        return Ok(Command::new(py).args(args).status()?);
    }
    let candidates: &[(&str, &[&str])] = if cfg!(windows) {
        &[("python", &[]), ("py", &["-3"]), ("python3", &[])]
    } else {
        &[("python3", &[]), ("python", &[])]
    };
    let mut last_err = None;
    for (prog, prefix) in candidates {
        match Command::new(prog).args(*prefix).args(args).status() {
            Ok(status) => return Ok(status),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err
        .map(Box::<dyn Error>::from)
        .unwrap_or_else(|| "Unable to find a Python 3 interpreter".into()))
}
