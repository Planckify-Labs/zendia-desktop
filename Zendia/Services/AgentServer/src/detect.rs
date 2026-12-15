/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Finding installed AI coding agent CLIs (`claude`, `codex`, `cursor-agent`, `agy`, `opencode`, `kiro-cli`)
//! even when the browser was launched from a desktop launcher without login-shell PATH initialization.
//!
//! Ported from `ZendiaAgentDetect.sys.mjs`.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant, UNIX_EPOCH};

const BEGIN_MARKER: &str = "__ZENDIA_SHELL_ENV_BEGIN__";
const END_MARKER: &str = "__ZENDIA_SHELL_ENV_END__";
const SHELL_TIMEOUT: Duration = Duration::from_millis(5000);
const MANAGER_TIMEOUT: Duration = Duration::from_millis(4000);
const VERSION_TIMEOUT: Duration = Duration::from_millis(5000);

/// Static catalog descriptor for a supported coding agent CLI.
#[derive(Clone, Debug)]
pub struct AgentSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub icon: &'static str,
    pub accent_rgb: (u8, u8, u8),
    pub bin: &'static str,
    pub paths: &'static [&'static str],
    pub install: &'static str,
}

/// Supported coding agents in the order offered to the user.
pub const ZENDIA_AGENTS: &[AgentSpec] = &[
    AgentSpec {
        id: "claude",
        name: "Claude Code",
        description: "Anthropic's coding and browsing agent CLI",
        icon: "agent-claude",
        accent_rgb: (217, 119, 87),
        bin: "claude",
        paths: &[
            "~/.claude/local/claude",
            "~/.local/bin/claude",
            "/opt/homebrew/bin/claude",
            "/usr/local/bin/claude",
        ],
        install: "curl -fsSL https://claude.ai/install.sh | bash",
    },
    AgentSpec {
        id: "codex",
        name: "Codex",
        description: "OpenAI's Codex coding and browsing agent CLI",
        icon: "agent-codex",
        accent_rgb: (130, 170, 255),
        bin: "codex",
        paths: &[
            "~/.local/bin/codex",
            "~/.codex/bin/codex",
            "~/.npm-global/bin/codex",
            "/opt/homebrew/bin/codex",
            "/usr/local/bin/codex",
        ],
        install: "npm install -g @openai/codex",
    },
    AgentSpec {
        id: "cursor",
        name: "Cursor",
        description: "Cursor agent CLI",
        icon: "agent-cursor",
        accent_rgb: (168, 139, 250),
        bin: "cursor-agent",
        paths: &["~/.local/bin/cursor-agent", "~/.cursor/bin/cursor-agent"],
        install: "curl https://cursor.com/install -fsS | bash",
    },
    AgentSpec {
        id: "antigravity",
        name: "Antigravity",
        description: "Google Antigravity agent CLI (agy)",
        icon: "agent-antigravity",
        accent_rgb: (74, 222, 128),
        bin: "agy",
        paths: &["~/.local/bin/agy", "/opt/homebrew/bin/agy", "/usr/local/bin/agy"],
        install: "Install the Antigravity CLI (agy) from antigravity.google",
    },
    AgentSpec {
        id: "opencode",
        name: "OpenCode",
        description: "Multi-provider OpenCode agent CLI",
        icon: "agent-opencode",
        accent_rgb: (251, 191, 36),
        bin: "opencode",
        paths: &["~/.opencode/bin/opencode", "/opt/homebrew/bin/opencode"],
        install: "curl -fsSL https://opencode.ai/install | bash",
    },
    AgentSpec {
        id: "kiro",
        name: "Kiro",
        description: "Kiro agent CLI",
        icon: "agent-kiro",
        accent_rgb: (192, 132, 252),
        bin: "kiro-cli",
        paths: &[
            "~/.local/bin/kiro-cli",
            "~/.kiro/bin/kiro-cli",
            "/opt/homebrew/bin/kiro-cli",
            "/usr/local/bin/kiro-cli",
        ],
        install: "curl -fsSL https://cli.kiro.dev/install | bash",
    },
];

const TOOLCHAIN_DIRS: &[&str] = &[
    "~/.local/bin",
    "~/.bun/bin",
    "~/.volta/bin",
    "~/.npm-global/bin",
    "~/.local/share/pnpm",
    "~/Library/pnpm",
    "~/.yarn/bin",
    "~/.config/yarn/global/node_modules/.bin",
    "~/.local/share/mise/shims",
    "~/.asdf/shims",
    "~/.nix-profile/bin",
    "/nix/var/nix/profiles/default/bin",
    "/home/linuxbrew/.linuxbrew/bin",
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "%BUN_INSTALL%/bin",
    "%PNPM_HOME%",
    "%NPM_CONFIG_PREFIX%/bin",
    "%VOLTA_HOME%/bin",
    "%MISE_DATA_DIR%/shims",
    "%ASDF_DATA_DIR%/shims",
];

struct PackageManagerSpec {
    bin: &'static str,
    args: &'static [&'static str],
    prefix: bool,
}

const PACKAGE_MANAGERS: &[PackageManagerSpec] = &[
    PackageManagerSpec {
        bin: "npm",
        args: &["config", "get", "prefix"],
        prefix: true,
    },
    PackageManagerSpec {
        bin: "pnpm",
        args: &["bin", "-g"],
        prefix: false,
    },
    PackageManagerSpec {
        bin: "yarn",
        args: &["global", "bin"],
        prefix: false,
    },
    PackageManagerSpec {
        bin: "bun",
        args: &["pm", "bin", "-g"],
        prefix: false,
    },
];

/// Detection result for a single agent CLI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedAgent {
    pub id: String,
    pub name: String,
    pub description: String,
    pub icon: String,
    pub accent_rgb: (u8, u8, u8),
    pub bin: String,
    pub install: String,
    pub installed: bool,
    pub executable: Option<String>,
    pub version: Option<String>,
}

/// Complete detection snapshot returned by [`detect_agents`].
#[derive(Clone, Debug)]
pub struct DetectResult {
    pub agents: Vec<DetectedAgent>,
    pub path: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct DetectCache {
    #[serde(default)]
    entries: BTreeMap<String, DetectCacheEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct DetectCacheEntry {
    executable: String,
    stamp: String,
    version: Option<String>,
}

/// Looks up an [`AgentSpec`] by id (normalizing `"claude-code"` -> `"claude"`).
pub fn spec_by_id(id: &str) -> Option<&'static AgentSpec> {
    let norm = normalize_agent_id(id);
    ZENDIA_AGENTS.iter().find(|s| s.id == norm)
}

/// Normalizes legacy/sample agent ids to canonical Zendia ids.
pub fn normalize_agent_id(id: &str) -> &str {
    match id {
        "claude-code" => "claude",
        other => other,
    }
}

fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Expands a leading `~/` and `%VAR%` placeholders using `getenv`.
pub fn expand_path_with<F>(raw: &str, mut getenv: F) -> Option<String>
where
    F: FnMut(&str) -> Option<String>,
{
    if let Some(rest) = raw.strip_prefix("~/") {
        return Some(home_dir().join(rest).to_string_lossy().into_owned());
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            out.push('%');
            rest = after;
            continue;
        };
        let var_name = &after[..end];
        if var_name.is_empty() || var_name.contains('/') || var_name.contains('\\') {
            out.push('%');
            out.push_str(var_name);
            out.push('%');
        } else {
            let val = getenv(var_name)?;
            if val.is_empty() {
                return None;
            }
            out.push_str(&val);
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

fn expand_path(raw: &str) -> Option<String> {
    expand_path_with(raw, |k| env::var(k).ok())
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn file_stamp(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    Some(format!("{mtime}:{}", meta.len()))
}

/// Runs a command with an optional stdin payload and timeout, returning `(stdout, exit_code)`.
pub fn run_capture(
    executable: &str,
    args: &[String],
    path_env: Option<&str>,
    extra_env: &[(&str, &str)],
    input: Option<&str>,
    timeout: Duration,
) -> (String, Option<i32>) {
    let mut cmd = Command::new(executable);
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    if let Some(p) = path_env {
        cmd.env("PATH", p);
    }
    cmd.env("NO_COLOR", "1");
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    // Never trick nested CLIs into thinking they are inside a Claude Code terminal.
    for (k, _) in env::vars() {
        if k == "CLAUDECODE" || k.starts_with("CLAUDE_CODE_") {
            cmd.env_remove(&k);
        }
    }

    let Ok(mut child) = cmd.spawn() else {
        return (String::new(), None);
    };

    if let Some(payload) = input
        && let Some(mut stdin) = child.stdin.take()
    {
        let _ = stdin.write_all(payload.as_bytes());
        let _ = stdin.flush();
        drop(stdin);
    }

    let mut stdout_pipe = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe.take() {
            let _ = pipe.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let deadline = Instant::now() + timeout;
    let mut exit_code = None;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = status.code();
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break,
        }
    }

    let stdout = reader.join().unwrap_or_default();
    (stdout, exit_code)
}

/// Asks the user's login shell for its PATH once, guarded against recursion via `ZENDIA_RESOLVING_ENVIRONMENT=1`.
fn resolve_login_shell_path() -> Option<String> {
    if env::var("ZENDIA_RESOLVING_ENVIRONMENT").is_ok() {
        return None;
    }
    let shell = env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
    if !Path::new(&shell).is_absolute() || !is_executable_file(Path::new(&shell)) {
        return None;
    }
    let script = format!("printf '%s\\n%s\\n%s\\n' '{BEGIN_MARKER}' \"$PATH\" '{END_MARKER}'");
    let args = vec!["-l".to_string(), "-i".to_string(), "-c".to_string(), script];
    let (stdout, _) = run_capture(
        &shell,
        &args,
        None,
        &[("ZENDIA_RESOLVING_ENVIRONMENT", "1")],
        None,
        SHELL_TIMEOUT,
    );
    extract_marked_path(&stdout)
}

/// Extracts PATH between `BEGIN_MARKER` and `END_MARKER`.
pub fn extract_marked_path(stdout: &str) -> Option<String> {
    let start = stdout.find(BEGIN_MARKER)?;
    let rest = &stdout[start + BEGIN_MARKER.len()..];
    let end = rest.find(END_MARKER)?;
    let value = rest[..end].trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn npm_rc_prefix() -> Option<String> {
    let content = fs::read_to_string(home_dir().join(".npmrc")).ok()?;
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("prefix") {
            let rest = rest.trim_start();
            if let Some(val) = rest.strip_prefix('=') {
                let raw = val.trim().trim_matches('"');
                if let Some(expanded) = expand_path(raw) {
                    return Some(format!("{}/bin", expanded.trim_end_matches('/')));
                }
            }
        }
    }
    None
}

fn nvm_node_bins() -> Vec<String> {
    let base = env::var("NVM_DIR")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".nvm"));
    let versions_dir = base.join("versions").join("node");
    let Ok(entries) = fs::read_dir(&versions_dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let bin = e.path().join("bin");
            bin.is_dir().then_some((name, bin))
        })
        .collect();
    // Newest version first.
    dirs.sort_by(|a, b| b.0.cmp(&a.0));
    dirs.into_iter()
        .map(|(_, p)| p.to_string_lossy().into_owned())
        .collect()
}

/// Parses the global bin directory printed by `npm`/`pnpm`/`yarn`/`bun`.
pub fn parse_manager_dir(output: &str, prefix: bool) -> Option<String> {
    let line = output
        .lines()
        .map(|l| l.trim().trim_matches('"'))
        .rfind(|l| !l.is_empty())?;
    if !line.starts_with('/') {
        return None;
    }
    if prefix {
        Some(format!("{}/bin", line.trim_end_matches('/')))
    } else {
        Some(line.to_string())
    }
}

/// Extracts a version string from `--version` output (e.g. `1.2.3`).
pub fn parse_version(output: &str) -> Option<String> {
    static VER_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d+\.\d+\.\d+(?:[-+][\w.-]+)?\b").unwrap());
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(m) = VER_RE.find(trimmed) {
        return Some(m.as_str().to_string());
    }
    trimmed
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|s| s.chars().take(60).collect())
}

fn find_in_dirs(bin: &str, dirs: &[String]) -> Option<String> {
    for dir in dirs {
        let candidate = Path::new(dir).join(bin);
        if is_executable_file(&candidate) {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }
    None
}

fn build_search_dirs(extra_paths: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut dirs = Vec::new();
    let mut push = |dir: String| {
        let cleaned = dir.trim().trim_end_matches('/').to_string();
        if !cleaned.is_empty() && cleaned.starts_with('/') && seen.insert(cleaned.clone()) {
            dirs.push(cleaned);
        }
    };

    if let Some(shell_path) = resolve_login_shell_path() {
        for part in shell_path.split(':') {
            push(part.to_string());
        }
    }
    if let Ok(env_path) = env::var("PATH") {
        for part in env_path.split(':') {
            push(part.to_string());
        }
    }
    for dir in TOOLCHAIN_DIRS {
        if let Some(expanded) = expand_path(dir) {
            push(expanded);
        }
    }
    if let Some(prefix_bin) = npm_rc_prefix() {
        push(prefix_bin);
    }
    for bin in nvm_node_bins() {
        push(bin);
    }
    for dir in extra_paths {
        push(dir.clone());
    }
    dirs
}

fn discover_package_manager_dirs(current_dirs: &[String], current_path: &str) -> Vec<String> {
    let mut extra = Vec::new();
    for mgr in PACKAGE_MANAGERS {
        let Some(exe) = find_in_dirs(mgr.bin, current_dirs) else {
            continue;
        };
        let args: Vec<String> = mgr.args.iter().map(|s| (*s).to_string()).collect();
        let (stdout, code) = run_capture(&exe, &args, Some(current_path), &[], None, MANAGER_TIMEOUT);
        if code == Some(0)
            && let Some(dir) = parse_manager_dir(&stdout, mgr.prefix)
        {
            extra.push(dir);
        }
    }
    extra
}

fn load_cache(cache_path: &Path) -> DetectCache {
    fs::read_to_string(cache_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_cache(cache_path: &Path, cache: &DetectCache) {
    if let Some(parent) = cache_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(cache) {
        let _ = fs::write(cache_path, json);
    }
}

/// Detects all supported coding agent CLIs, probing `--version` only when the executable stamp changed.
pub fn detect_agents(cache_dir: &Path, probe_versions: bool) -> DetectResult {
    let cache_path = cache_dir.join("detect-cache.json");
    let mut cache = load_cache(&cache_path);
    let mut dirs = build_search_dirs(&[]);
    let mut path_str = dirs.join(":");

    let mut found_execs: BTreeMap<&'static str, Option<String>> = BTreeMap::new();
    let mut missing_any = false;
    for spec in ZENDIA_AGENTS {
        let exe = find_in_dirs(spec.bin, &dirs).or_else(|| {
            spec.paths
                .iter()
                .filter_map(|p| expand_path(p))
                .find(|p| is_executable_file(Path::new(p)))
        });
        if exe.is_none() {
            missing_any = true;
        }
        found_execs.insert(spec.id, exe);
    }

    // Only pay for package manager probing if at least one agent wasn't found in PATH/toolchains.
    if missing_any {
        let extra = discover_package_manager_dirs(&dirs, &path_str);
        if !extra.is_empty() {
            for d in extra {
                if !dirs.contains(&d) {
                    dirs.push(d);
                }
            }
            path_str = dirs.join(":");
            for spec in ZENDIA_AGENTS {
                if found_execs.get(spec.id).and_then(|v| v.as_ref()).is_none()
                    && let Some(exe) = find_in_dirs(spec.bin, &dirs)
                {
                    found_execs.insert(spec.id, Some(exe));
                }
            }
        }
    }

    let mut cache_dirty = false;
    let mut agents = Vec::with_capacity(ZENDIA_AGENTS.len());
    for spec in ZENDIA_AGENTS {
        let executable = found_execs.get(spec.id).cloned().flatten();
        let mut version = None;
        if let Some(ref exe) = executable {
            // Ensure the directory holding the found executable is on PATH too.
            if let Some(parent) = Path::new(exe).parent().map(|p| p.to_string_lossy().into_owned())
                && !dirs.contains(&parent)
            {
                dirs.push(parent);
                path_str = dirs.join(":");
            }
            let stamp = file_stamp(Path::new(exe)).unwrap_or_default();
            if let Some(entry) = cache.entries.get(spec.id)
                && entry.executable == *exe
                && entry.stamp == stamp
            {
                version = entry.version.clone();
            } else if probe_versions {
                let (stdout, _) = run_capture(
                    exe,
                    &["--version".to_string()],
                    Some(&path_str),
                    &[],
                    None,
                    VERSION_TIMEOUT,
                );
                version = parse_version(&stdout);
                cache.entries.insert(
                    spec.id.to_string(),
                    DetectCacheEntry {
                        executable: exe.clone(),
                        stamp,
                        version: version.clone(),
                    },
                );
                cache_dirty = true;
            }
        }
        agents.push(DetectedAgent {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            description: spec.description.to_string(),
            icon: spec.icon.to_string(),
            accent_rgb: spec.accent_rgb,
            bin: spec.bin.to_string(),
            install: spec.install.to_string(),
            installed: executable.is_some(),
            executable,
            version,
        });
    }

    if cache_dirty {
        save_cache(&cache_path, &cache);
    }

    DetectResult { agents, path: path_str }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_tilde_and_env_vars() {
        let expanded = expand_path_with("%CUSTOM_BIN%/bin", |k| {
            (k == "CUSTOM_BIN").then(|| "/opt/custom".to_string())
        });
        assert_eq!(expanded.as_deref(), Some("/opt/custom/bin"));
        assert_eq!(expand_path_with("%UNSET_VAR%/bin", |_| None), None);
    }

    #[test]
    fn parses_marked_shell_path_and_versions() {
        let raw = "banner\n__ZENDIA_SHELL_ENV_BEGIN__\n/usr/local/bin:/usr/bin\n__ZENDIA_SHELL_ENV_END__\ntrailer\n";
        assert_eq!(extract_marked_path(raw).as_deref(), Some("/usr/local/bin:/usr/bin"));
        assert_eq!(parse_version("2.1.42 (Claude Code)\n").as_deref(), Some("2.1.42"));
        assert_eq!(
            parse_manager_dir("/home/me/.npm-global\n", true).as_deref(),
            Some("/home/me/.npm-global/bin")
        );
        assert_eq!(parse_manager_dir("error: unknown command\n", false), None);
    }

    #[test]
    fn spec_lookup_normalizes_claude_code_alias() {
        assert_eq!(spec_by_id("claude-code").map(|s| s.id), Some("claude"));
        assert_eq!(spec_by_id("antigravity").map(|s| s.bin), Some("agy"));
    }
}
