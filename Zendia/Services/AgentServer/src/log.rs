/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Per-conversation JSONL trace log in `<profile>/zendia/agent/logs/`, pruning to 50 files and redacting Bearer tokens.
//!
//! Ported from `ZendiaAgentLog.sys.mjs`.

use rand::RngCore;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const MAX_LOGS: usize = 50;
const SUMMARY_LENGTH: usize = 160;

fn utc_stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Civil date from Unix seconds (Howard Hinnant algorithm).
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if mo <= 2 { y + 1 } else { y };
    format!("{yr:04}{mo:02}{d:02}-{h:02}{m:02}{s:02}")
}

fn iso_now() -> String {
    let dur = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = dur.as_secs();
    let millis = dur.subsec_millis();
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if mo <= 2 { y + 1 } else { y };
    format!("{yr:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}.{millis:03}Z")
}

fn rand_suffix() -> String {
    let mut b = [0u8; 4];
    rand::rng().fill_bytes(&mut b);
    format!("{:02x}{:02x}{:02x}", b[0], b[1], b[2])
}

fn one_line(v: &Value) -> String {
    let raw = match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let mut out = String::new();
    let mut ws = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() && !ws {
                out.push(' ');
                ws = true;
            }
        } else {
            out.push(ch);
            ws = false;
        }
    }
    let trimmed = out.trim();
    if trimmed.chars().count() > SUMMARY_LENGTH {
        let cut: String = trimmed.chars().take(SUMMARY_LENGTH).collect();
        format!("{cut}…")
    } else {
        trimmed.to_string()
    }
}

pub fn summarize(entry: &Value) -> Option<String> {
    let kind = entry.get("kind").and_then(Value::as_str).unwrap_or("");
    match kind {
        "turn" => Some(format!(
            "turn {} on {}: {}",
            entry.get("turn").and_then(Value::as_u64).unwrap_or(0),
            entry.get("url").and_then(Value::as_str).unwrap_or(""),
            one_line(entry.get("request").unwrap_or(&Value::Null))
        )),
        "spawn" => Some(format!(
            "spawn {} ({} args)",
            entry.get("executable").and_then(Value::as_str).unwrap_or(""),
            entry.get("args").and_then(Value::as_array).map_or(0, Vec::len)
        )),
        "stdout" => None,
        "event" => {
            let ev = entry.get("event")?;
            let ty = ev.get("type").and_then(Value::as_str).unwrap_or("");
            if matches!(ty, "session" | "done") {
                return None;
            }
            let detail = ev.get("text").or_else(|| ev.get("name")).unwrap_or(&Value::Null);
            Some(format!("{ty} {}", one_line(detail)))
        }
        "done" => {
            let ms = entry.get("ms").and_then(Value::as_u64).unwrap_or(0);
            if let Some(err) = entry.get("error").filter(|v| !v.is_null()) {
                Some(format!("turn FAILED after {ms}ms: {}", one_line(err)))
            } else {
                Some(format!("turn done after {ms}ms"))
            }
        }
        "tool" => Some(format!(
            "{} {} → {} {}ms {}",
            entry.get("name").and_then(Value::as_str).unwrap_or(""),
            one_line(entry.get("args").unwrap_or(&Value::Null)),
            if entry.get("isError").and_then(Value::as_bool) == Some(true) {
                "ERROR"
            } else {
                "ok"
            },
            entry.get("ms").and_then(Value::as_u64).unwrap_or(0),
            one_line(entry.get("title").unwrap_or(&Value::Null))
        )),
        "mcp" => {
            let method = entry.get("method").and_then(Value::as_str).unwrap_or("");
            let err = entry.get("error").and_then(Value::as_str);
            if method.starts_with("notifications/") && err.is_none() {
                return None;
            }
            Some(match err {
                Some(e) => format!("mcp {method} ERROR {e}"),
                None => format!("mcp {method}"),
            })
        }
        "stderr" => Some(format!(
            "stderr {}",
            one_line(entry.get("text").unwrap_or(&Value::Null))
        )),
        "exit" => {
            let code = entry
                .get("exitCode")
                .and_then(Value::as_i64)
                .map(|c| c.to_string())
                .unwrap_or_else(|| "-".to_string());
            let ms = entry.get("ms").and_then(Value::as_u64).unwrap_or(0);
            let err = entry
                .get("error")
                .filter(|v| !v.is_null())
                .map(|v| format!(": {}", one_line(v)))
                .unwrap_or_default();
            Some(format!("exit {code} after {ms}ms{err}"))
        }
        "confirm" => Some(format!(
            "asked \"{}\": {}",
            entry.get("question").and_then(Value::as_str).unwrap_or(""),
            if entry.get("allowed").and_then(Value::as_bool) == Some(true) {
                "allowed"
            } else {
                "declined"
            }
        )),
        _ => Some(format!("{kind} {}", one_line(entry))),
    }
}

pub struct AgentLog {
    path: Option<PathBuf>,
    label: String,
    start: Instant,
    stdout_enabled: bool,
    secrets: Mutex<BTreeSet<String>>,
    file: Mutex<Option<fs::File>>,
}

impl AgentLog {
    pub fn new(logs_dir: &Path, agent: &str, enabled: bool, stdout_enabled: bool) -> Self {
        let mut path = None;
        let mut handle = None;
        if enabled && fs::create_dir_all(logs_dir).is_ok() {
            #[cfg(unix)]
            let _ = fs::set_permissions(logs_dir, fs::Permissions::from_mode(0o700));
            let file_path = logs_dir.join(format!("{}-{}-{}.jsonl", utc_stamp(), agent, rand_suffix()));
            if let Ok(f) = OpenOptions::new().create(true).append(true).open(&file_path) {
                #[cfg(unix)]
                let _ = fs::set_permissions(&file_path, fs::Permissions::from_mode(0o600));
                prune_logs(logs_dir);
                path = Some(file_path);
                handle = Some(f);
            }
        }
        Self {
            path,
            label: agent.to_string(),
            start: Instant::now(),
            stdout_enabled,
            secrets: Mutex::new(BTreeSet::new()),
            file: Mutex::new(handle),
        }
    }

    pub fn path_str(&self) -> Option<String> {
        self.path.as_ref().map(|p| p.to_string_lossy().into_owned())
    }

    pub fn hide(&self, secret: &str) {
        if !secret.is_empty() {
            self.secrets
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(secret.to_string());
        }
    }

    pub fn write(&self, kind: &str, data: Value) {
        let mut map = match data {
            Value::Object(m) => m,
            _ => serde_json::Map::new(),
        };
        map.insert("t".to_string(), json!(iso_now()));
        map.insert("at".to_string(), json!(self.start.elapsed().as_millis() as u64));
        map.insert("kind".to_string(), json!(kind));
        let entry = Value::Object(map);

        let secrets: Vec<String> = self
            .secrets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect();

        let mut line = entry.to_string();
        for secret in &secrets {
            line = line.replace(secret, "<token>");
        }

        if self.stdout_enabled
            && let Some(mut summary) = summarize(&entry)
        {
            for secret in &secrets {
                summary = summary.replace(secret, "<token>");
            }
            eprintln!("[zendia:{}] {summary}", self.label);
        }

        if let Some(ref path) = self.path {
            let mut guard = self.file.lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_none() {
                *guard = OpenOptions::new().create(true).append(true).open(path).ok();
            }
            if let Some(ref mut file) = *guard {
                let _ = writeln!(file, "{line}");
            }
        }
    }
}

pub fn prune_logs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("jsonl"))
        .collect();
    files.sort();
    if files.len() > MAX_LOGS {
        for old in &files[..files.len() - MAX_LOGS] {
            let _ = fs::remove_file(old);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_in_written_jsonl() {
        let dir = std::env::temp_dir().join(format!("zendia-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let log = AgentLog::new(&dir, "claude", true, false);
        log.hide("secret-bearer-token-999");
        log.write("spawn", json!({ "header": "Bearer secret-bearer-token-999" }));
        let path = log.path_str().unwrap();
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains("Bearer <token>"));
        assert!(!contents.contains("secret-bearer-token-999"));
        let _ = fs::remove_dir_all(&dir);
    }
}
