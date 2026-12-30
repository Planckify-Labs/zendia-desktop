/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Finding installed AI coding agent CLIs (`claude`, `codex`, `cursor-agent`, `agy`, `opencode`, `kiro-cli`)
//! even when the browser was launched from a desktop launcher without login-shell PATH initialization.
//!
//! Ported from `ZendiaAgentDetect.sys.mjs` with full Unix and Windows support (Registry PATH, Windows
//! toolchain/WinGet/nvm/fnm directories, `.exe`/`.cmd`/`.bat` probing, and `.cmd`/`.bat` shim unwrapping).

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
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

const BEGIN_MARKER: &str = "__ZENDIA_SHELL_ENV_BEGIN__";
const END_MARKER: &str = "__ZENDIA_SHELL_ENV_END__";
const SHELL_TIMEOUT: Duration = Duration::from_millis(3000);
const MANAGER_TIMEOUT: Duration = Duration::from_millis(2500);
const VERSION_TIMEOUT: Duration = Duration::from_millis(4000);
/// How long cached login-shell PATH and package-manager global bin dirs remain fresh before re-probing in background.
const ENV_CACHE_TTL_SECS: u64 = 6 * 3600;

/// Executable extensions tried within a directory on Windows, real executables before batch shims.
pub const WINDOWS_EXTENSIONS: &[&str] = &[".exe", ".cmd", ".bat"];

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
    pub win_dirs: &'static [&'static str],
    pub install: &'static str,
    pub install_win: &'static str,
}

impl AgentSpec {
    /// Returns the platform-appropriate install command for the current OS.
    pub const fn install_for_os(&self) -> &'static str {
        if cfg!(windows) { self.install_win } else { self.install }
    }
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
        win_dirs: &[r"~\.local\bin", r"~\.claude\local"],
        install: "curl -fsSL https://claude.ai/install.sh | bash",
        install_win: "irm https://claude.ai/install.ps1 | iex",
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
        win_dirs: &[r"%LOCALAPPDATA%\Programs\OpenAI\Codex\bin", "%CODEX_INSTALL_DIR%"],
        install: "npm install -g @openai/codex",
        install_win: "npm install -g @openai/codex",
    },
    AgentSpec {
        id: "cursor",
        name: "Cursor",
        description: "Cursor agent CLI",
        icon: "agent-cursor",
        accent_rgb: (168, 139, 250),
        bin: "cursor-agent",
        paths: &["~/.local/bin/cursor-agent", "~/.cursor/bin/cursor-agent"],
        win_dirs: &[r"%LOCALAPPDATA%\cursor-agent"],
        install: "curl https://cursor.com/install -fsS | bash",
        install_win: "irm 'https://cursor.com/install?win32=true' | iex",
    },
    AgentSpec {
        id: "antigravity",
        name: "Antigravity",
        description: "Google Antigravity agent CLI (agy)",
        icon: "agent-antigravity",
        accent_rgb: (74, 222, 128),
        bin: "agy",
        paths: &["~/.local/bin/agy", "/opt/homebrew/bin/agy", "/usr/local/bin/agy"],
        win_dirs: &[r"%LOCALAPPDATA%\agy\bin"],
        install: "Install the Antigravity CLI (agy) from antigravity.google",
        install_win: "irm https://antigravity.google/cli/install.ps1 | iex",
    },
    AgentSpec {
        id: "opencode",
        name: "OpenCode",
        description: "Multi-provider OpenCode agent CLI",
        icon: "agent-opencode",
        accent_rgb: (251, 191, 36),
        bin: "opencode",
        paths: &["~/.opencode/bin/opencode", "/opt/homebrew/bin/opencode"],
        win_dirs: &[
            r"~\.opencode\bin",
            r"%LOCALAPPDATA%\Programs\opencode",
            r"%LOCALAPPDATA%\opencode",
        ],
        install: "curl -fsSL https://opencode.ai/install | bash",
        install_win: "npm install -g opencode-ai",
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
        win_dirs: &[
            r"%ProgramFiles%\Kiro-Cli",
            r"%LOCALAPPDATA%\Programs\Kiro-Cli",
            r"%LOCALAPPDATA%\Kiro-Cli",
        ],
        install: "curl -fsSL https://cli.kiro.dev/install | bash",
        install_win: "irm https://cli.kiro.dev/install.ps1 | iex",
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

const WINDOWS_TOOLCHAIN_DIRS: &[&str] = &[
    r"%APPDATA%\npm",
    r"~\.local\bin",
    r"~\.bun\bin",
    r"%LOCALAPPDATA%\pnpm",
    "%PNPM_HOME%",
    r"%VOLTA_HOME%\bin",
    r"%LOCALAPPDATA%\Volta\bin",
    r"%LOCALAPPDATA%\Yarn\bin",
    r"%LOCALAPPDATA%\Microsoft\WinGet\Links",
    r"%BUN_INSTALL%\bin",
    "%NPM_CONFIG_PREFIX%",
    r"%SCOOP%\shims",
    r"~\scoop\shims",
    r"%SCOOP_GLOBAL%\shims",
    r"%ProgramData%\scoop\shims",
    r"%ProgramFiles%\WinGet\Links",
    r"%LOCALAPPDATA%\mise\shims",
    r"%MISE_DATA_DIR%\shims",
    r"%ChocolateyInstall%\bin",
    r"%ProgramData%\chocolatey\bin",
    r"%ProgramFiles%\nodejs",
    "%NVM_SYMLINK%",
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

/// Instant zero-subprocess detection snapshot returned by [`detect_agents_fast`].
#[derive(Clone, Debug)]
pub struct FastDetectResult {
    pub result: DetectResult,
    /// True when login-shell PATH / package-manager bin dirs have never been cached, expired, or zero agents were found.
    pub needs_slow_env_probe: bool,
    /// True when at least one installed agent's executable stamp changed or has no cached version yet.
    pub needs_version_probe: bool,
}

/// Unwrapped target of a Windows `.cmd` / `.bat` shim so it can be spawned directly without `cmd.exe`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnwrappedCommand {
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct DetectCache {
    #[serde(default)]
    entries: BTreeMap<String, DetectCacheEntry>,
    /// Cached login-shell PATH directories on Unix so startups skip spawning an interactive login shell.
    #[serde(default)]
    shell_dirs: Vec<String>,
    /// Cached global bin directories discovered from npm/pnpm/yarn/bun.
    #[serde(default)]
    manager_dirs: Vec<String>,
    /// Unix timestamp (seconds) of the last slow environment probe (login shell + package managers).
    #[serde(default)]
    env_probed_at_unix: u64,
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
    #[cfg(windows)]
    {
        if let Some(profile) = env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            return PathBuf::from(profile);
        }
        if let (Some(drive), Some(path)) = (env::var_os("HOMEDRIVE"), env::var_os("HOMEPATH")) {
            let mut combined = drive;
            combined.push(path);
            if !combined.is_empty() {
                return PathBuf::from(combined);
            }
        }
    }
    if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home);
    }
    PathBuf::from("/")
}

fn env_var_lookup(name: &str) -> Option<String> {
    if let Ok(val) = env::var(name)
        && !val.is_empty()
    {
        return Some(val);
    }
    #[cfg(windows)]
    {
        for (k, v) in env::vars() {
            if k.eq_ignore_ascii_case(name) && !v.is_empty() {
                return Some(v);
            }
        }
    }
    None
}

/// Whether `path` starts at a Windows drive (`C:\` / `C:/`) or UNC share (`\\`).
pub fn is_windows_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/'))
        || path.starts_with(r"\\")
}

/// Expands a leading `~/` or `~\` and `%VAR%` placeholders using `getenv`.
pub fn expand_path_with<F>(raw: &str, mut getenv: F) -> Option<String>
where
    F: FnMut(&str) -> Option<String>,
{
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix(r"~\")) {
        let mut path = home_dir();
        for component in rest.split(['/', '\\']).filter(|c| !c.is_empty()) {
            path.push(component);
        }
        return Some(path.to_string_lossy().into_owned());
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
    expand_path_with(raw, env_var_lookup)
}

/// Parses a semicolon-separated Windows PATH string into expanded absolute directories.
pub fn parse_windows_path_with<F>(value: &str, mut getenv: F) -> Vec<String>
where
    F: FnMut(&str) -> Option<String>,
{
    value
        .split(';')
        .filter_map(|raw| {
            let trimmed = raw.trim();
            let unquoted = trimmed
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(trimmed)
                .trim();
            if unquoted.is_empty() {
                return None;
            }
            let expanded = expand_path_with(unquoted, &mut getenv)?;
            is_windows_absolute(&expanded).then_some(expanded)
        })
        .collect()
}

/// Returns candidate executable file paths for `bin` inside `dir`.
pub fn candidates_in(dir: &str, bin: &str, windows: bool) -> Vec<String> {
    if windows {
        let base = dir.trim_end_matches(['\\', '/']);
        WINDOWS_EXTENSIONS
            .iter()
            .map(|ext| format!("{base}\\{bin}{ext}"))
            .collect()
    } else {
        vec![Path::new(dir).join(bin).to_string_lossy().into_owned()]
    }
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
        let lower = path.to_string_lossy().to_ascii_lowercase();
        WINDOWS_EXTENSIONS.iter().any(|ext| lower.ends_with(ext))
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

/// Parses commands forwarding `%*` in a Windows npm/pnpm/yarn `.cmd` / `.bat` shim.
pub fn parse_batch_shim(text: &str) -> Vec<Vec<String>> {
    static WORD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""([^"]*)"|([^\s"]+)"#).unwrap());
    let mut commands = Vec::new();
    for line in text.lines() {
        let Some(end) = line.rfind("%*") else {
            continue;
        };
        let prefix = &line[..end];
        let after_amp = prefix.rfind('&').map(|i| &prefix[i + 1..]).unwrap_or(prefix);
        let command = after_amp.trim().trim_start_matches('@');
        let words: Vec<String> = WORD_RE
            .captures_iter(command)
            .filter_map(|cap| cap.get(1).or_else(|| cap.get(2)).map(|m| m.as_str().to_string()))
            .collect();
        if !words.is_empty() {
            commands.push(words);
        }
    }
    commands
}

fn shim_program(text: &str) -> String {
    static PROG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)SET\s+"_prog=([^"]+)""#).unwrap());
    PROG_RE
        .captures_iter(text)
        .filter_map(|cap| cap.get(1).map(|m| m.as_str()))
        .filter(|name| !name.contains('%'))
        .last()
        .unwrap_or("node")
        .to_string()
}

/// Picks the newest Cursor version directory (`YYYY.M.D-commit` or `YYYY.M.D-HH-MM-SS-commit`).
pub fn newest_cursor_version(names: &[String]) -> Option<&str> {
    static VER_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(\d{4})\.(\d{1,2})\.(\d{1,2})(-\d{2}-\d{2}-\d{2})?-[a-f0-9]+$").unwrap());
    let mut dated: Vec<(u32, &str)> = names
        .iter()
        .filter_map(|name| {
            let cap = VER_RE.captures(name)?;
            let y: u32 = cap[1].parse().ok()?;
            let m: u32 = cap[2].parse().ok()?;
            let d: u32 = cap[3].parse().ok()?;
            Some((y * 10000 + m * 100 + d, name.as_str()))
        })
        .collect();
    dated.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(a.1)));
    dated.first().map(|(_, name)| *name)
}

fn find_windows_exe(bin: &str, search_path: &str, extra_dirs: &[&str]) -> Option<String> {
    let stem = bin
        .strip_suffix(".exe")
        .or_else(|| bin.strip_suffix(".EXE"))
        .unwrap_or(bin);
    let mut dirs: Vec<String> = extra_dirs.iter().map(|s| (*s).to_string()).collect();
    dirs.extend(parse_windows_path_with(search_path, env_var_lookup));
    for dir in dirs {
        let candidate = format!("{}\\{stem}.exe", dir.trim_end_matches(['\\', '/']));
        if Path::new(&candidate).is_file() {
            return Some(candidate);
        }
    }
    None
}

fn unwrap_cursor_launcher(file: &Path, text: &str) -> Option<UnwrappedCommand> {
    static PS1_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)-File\s+"%SCRIPT_DIR%\\cursor-agent\.ps1"\s+%\*"#).unwrap());
    if !PS1_RE.is_match(text) {
        return None;
    }
    let dir = file.parent()?;
    let mut root = dir.to_path_buf();
    if !dir.join("node.exe").is_file() {
        let versions_dir = dir.join("versions");
        let names: Vec<String> = fs::read_dir(&versions_dir)
            .ok()?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        let newest = newest_cursor_version(&names)?;
        root = versions_dir.join(newest);
    }
    let command = root.join("node.exe");
    let script = root.join("index.js");
    if !command.is_file() || !script.is_file() {
        return None;
    }
    let mut env_pairs = Vec::new();
    if let Some(fname) = file.file_name().and_then(|s| s.to_str()) {
        env_pairs.push(("CURSOR_INVOKED_AS".to_string(), fname.to_string()));
    }
    if env_var_lookup("NODE_COMPILE_CACHE").is_none()
        && let Some(local) = env_var_lookup("LOCALAPPDATA")
    {
        env_pairs.push((
            "NODE_COMPILE_CACHE".to_string(),
            format!("{}\\cursor-compile-cache", local.trim_end_matches(['\\', '/'])),
        ));
    }
    Some(UnwrappedCommand {
        command: command.to_string_lossy().into_owned(),
        args: vec![script.to_string_lossy().into_owned()],
        env: env_pairs,
    })
}

fn normalize_windows_slashes(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_sep = false;
    for (idx, ch) in raw.chars().enumerate() {
        let is_sep = ch == '/' || ch == '\\';
        if is_sep {
            // Preserve leading UNC `\\`, collapse duplicate internal separators.
            if idx <= 1 || !prev_sep {
                out.push('\\');
            }
            prev_sep = true;
        } else {
            out.push(ch);
            prev_sep = false;
        }
    }
    out
}

/// Unwraps a Windows `.cmd` / `.bat` shim (npm, pnpm, yarn, Cursor) into a direct executable + leading args
/// so spawning avoids `cmd.exe` quoting/newline truncation.
pub fn unwrap_batch_shim(file: &Path, search_path: &str) -> Option<UnwrappedCommand> {
    unwrap_batch_shim_inner(file, search_path, 2)
}

fn unwrap_batch_shim_inner(file: &Path, search_path: &str, depth: usize) -> Option<UnwrappedCommand> {
    let text = fs::read_to_string(file).ok()?;
    if let Some(cursor) = unwrap_cursor_launcher(file, &text) {
        return Some(cursor);
    }
    let dir = file.parent()?.to_string_lossy().into_owned();
    let dir_prefix = format!("{}\\", dir.trim_end_matches(['\\', '/']));
    let program = shim_program(&text);
    static DP0_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)%dp0%|%~dp0").unwrap());
    static BARE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w.-]+$").unwrap());

    for words in parse_batch_shim(&text) {
        let mut resolved = Vec::with_capacity(words.len());
        let mut ok = true;
        for word in words {
            let mut value = DP0_RE.replace_all(&word, dir_prefix.as_str()).into_owned();
            if value.eq_ignore_ascii_case("%_prog%") {
                value = program.clone();
            }
            if value.contains('%') {
                ok = false;
                break;
            }
            if resolved.is_empty() && BARE_RE.is_match(&value) {
                let Some(found) = find_windows_exe(&value, search_path, &[dir.as_str()]) else {
                    ok = false;
                    break;
                };
                value = found;
            } else if value.contains('\\') || value.contains('/') {
                value = normalize_windows_slashes(&value);
            }
            resolved.push(value);
        }
        if !ok || resolved.is_empty() || !Path::new(&resolved[0]).is_file() {
            continue;
        }
        let command = resolved.remove(0);
        let lower = command.to_ascii_lowercase();
        if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            if depth == 0 {
                return None;
            }
            let mut inner = unwrap_batch_shim_inner(Path::new(&command), search_path, depth - 1)?;
            inner.args.extend(resolved);
            return Some(inner);
        }
        return Some(UnwrappedCommand {
            command,
            args: resolved,
            env: Vec::new(),
        });
    }
    None
}

/// Builds a [`Command`] for running an agent or tool executable, unwrapping Windows `.cmd`/`.bat` shims,
/// setting `CREATE_NO_WINDOW` on Windows, and deduplicating case-variant `Path`/`PATH` entries.
pub fn prepare_command(
    executable: &str,
    args: &[String],
    path_env: Option<&str>,
    extra_env: &[(&str, &str)],
) -> Command {
    let effective_path = path_env
        .map(str::to_string)
        .or_else(|| env_var_lookup("PATH"))
        .unwrap_or_default();

    let mut actual_exe = executable.to_string();
    let mut actual_args: Vec<String> = Vec::with_capacity(args.len() + 4);
    let mut shim_env: Vec<(String, String)> = Vec::new();

    if cfg!(windows) {
        let lower = executable.to_ascii_lowercase();
        if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            if let Some(unwrapped) = unwrap_batch_shim(Path::new(executable), &effective_path) {
                actual_exe = unwrapped.command;
                actual_args.extend(unwrapped.args);
                shim_env = unwrapped.env;
            } else {
                // Never pass untrusted prompt or shell-metacharacter arguments through `cmd.exe /c`, where
                // `&`, `|`, `%`, `^`, `!`, `<`, `>`, or newlines can execute arbitrary commands.
                let args_safe_for_cmd = args.iter().all(|a| {
                    !a.bytes().any(|b| {
                        matches!(
                            b,
                            b'\r' | b'\n' | b'\0' | b'&' | b'|' | b'<' | b'>' | b'%' | b'^' | b'!' | b'"'
                        )
                    })
                });
                if args_safe_for_cmd {
                    actual_exe = env_var_lookup("ComSpec").unwrap_or_else(|| "cmd.exe".to_string());
                    actual_args.push("/d".to_string());
                    actual_args.push("/s".to_string());
                    actual_args.push("/c".to_string());
                    actual_args.push(executable.to_string());
                }
            }
        }
    }
    actual_args.extend(args.iter().cloned());

    let mut cmd = Command::new(&actual_exe);
    cmd.args(&actual_args);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    // Never trick nested CLIs into thinking they are inside a Claude Code terminal, and on Windows
    // clear differently-cased `Path` entries before setting `PATH`.
    for (k, _) in env::vars() {
        if k == "CLAUDECODE" || k.starts_with("CLAUDE_CODE_") {
            cmd.env_remove(&k);
        }
        if cfg!(windows) && path_env.is_some() && k.eq_ignore_ascii_case("PATH") && k != "PATH" {
            cmd.env_remove(&k);
        }
    }
    if let Some(p) = path_env {
        cmd.env("PATH", p);
    }
    cmd.env("NO_COLOR", "1");
    for (k, v) in &shim_env {
        cmd.env(k, v);
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd
}

/// The commands that [`run_capture`] waits for. `None` once the server is ending, when no more may start.
static RUNNING_PROBES: Mutex<Option<BTreeSet<u32>>> = Mutex::new(Some(BTreeSet::new()));

/// Ends every command that [`run_capture`] waits for, and lets no other start. Nobody is left to wait for them once
/// this process is gone.
pub fn stop_probes() {
    // NB: The lock is held to the end, so that no process here is reaped, and its PID given away, before we end it.
    let mut running = RUNNING_PROBES.lock().unwrap_or_else(|e| e.into_inner());
    for pid in running.take().into_iter().flatten() {
        crate::harness::kill_process_tree(pid);
    }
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
    let mut cmd = prepare_command(executable, args, path_env, extra_env);
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });

    #[cfg(unix)]
    zendia_service::detach_from_terminal(&mut cmd);

    let mut child = {
        let mut running = RUNNING_PROBES.lock().unwrap_or_else(|e| e.into_inner());
        let Some(running) = running.as_mut() else {
            return (String::new(), None);
        };
        let Ok(child) = cmd.spawn() else {
            return (String::new(), None);
        };
        running.insert(child.id());
        child
    };

    if let Some(payload) = input
        && let Some(mut stdin) = child.stdin.take()
    {
        let _ = stdin.write_all(payload.as_bytes());
        let _ = stdin.flush();
        drop(stdin);
    }

    let mut stdout_pipe = child.stdout.take();
    let (out_tx, out_rx) = std::sync::mpsc::channel();
    let _reader = std::thread::spawn(move || {
        const MAX_CAPTURE_BYTES: u64 = 1024 * 1024;
        let mut buf = Vec::new();
        if let Some(pipe) = stdout_pipe.take() {
            let _ = pipe.take(MAX_CAPTURE_BYTES).read_to_end(&mut buf);
        }
        let _ = out_tx.send(String::from_utf8_lossy(&buf).into_owned());
    });

    let deadline = Instant::now() + timeout;
    let exit_code;
    let mut timed_out;
    loop {
        {
            // NB: Reaping it gives its PID away, so it leaves the list under the same lock.
            let mut running = RUNNING_PROBES.lock().unwrap_or_else(|e| e.into_inner());
            timed_out = Instant::now() >= deadline;
            if timed_out {
                crate::harness::kill_child_process(&mut child);
            }
            let status = if timed_out {
                child.wait().map(Some)
            } else {
                child.try_wait()
            };
            if !matches!(status, Ok(None)) {
                if let Some(running) = running.as_mut() {
                    running.remove(&child.id());
                }
                exit_code = status
                    .ok()
                    .flatten()
                    .filter(|_| !timed_out)
                    .and_then(|status| status.code());
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    let drain_wait = if timed_out {
        Duration::from_millis(250)
    } else {
        Duration::from_secs(2)
    };
    let stdout = out_rx.recv_timeout(drain_wait).unwrap_or_default();
    (stdout, exit_code)
}

/// Asks the user's login shell for its PATH once on Unix, guarded against recursion via `ZENDIA_RESOLVING_ENVIRONMENT=1`.
fn resolve_login_shell_path() -> Option<String> {
    if cfg!(windows) || env::var("ZENDIA_RESOLVING_ENVIRONMENT").is_ok() {
        return None;
    }
    let shell = env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
    if !Path::new(&shell).is_absolute() || !is_executable_file(Path::new(&shell)) {
        return None;
    }
    let base = Path::new(&shell).file_name().and_then(|s| s.to_str()).unwrap_or("sh");
    // `printenv PATH` prints the colon-separated env var identically in bash, zsh, fish, sh, csh, and nushell.
    let script = format!("echo '{BEGIN_MARKER}'; printenv PATH; echo '{END_MARKER}'");
    let args = match base {
        "fish" | "bash" | "zsh" => vec!["-l".to_string(), "-i".to_string(), "-c".to_string(), script],
        _ => vec!["-l".to_string(), "-c".to_string(), script],
    };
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

#[cfg(windows)]
fn read_windows_registry_path() -> String {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ, RegCloseKey, RegOpenKeyExW,
        RegQueryValueExW,
    };

    fn read_value(root: HKEY, subkey: &str, value_name: &str) -> String {
        let subkey_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
        let value_w: Vec<u16> = value_name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: Null-terminated UTF-16 registry subkey; closed below if open succeeds.
        if unsafe { RegOpenKeyExW(root, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
            return String::new();
        }
        let mut kind: u32 = 0;
        let mut bytes: u32 = 0;
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                value_w.as_ptr(),
                std::ptr::null_mut(),
                &mut kind,
                std::ptr::null_mut(),
                &mut bytes,
            )
        };
        let mut out = String::new();
        if status == 0 && bytes >= 2 && (kind == REG_SZ || kind == REG_EXPAND_SZ) {
            let mut buf = vec![0u16; (bytes as usize + 1) / 2];
            let mut actual = (buf.len() * 2) as u32;
            if unsafe {
                RegQueryValueExW(
                    hkey,
                    value_w.as_ptr(),
                    std::ptr::null_mut(),
                    &mut kind,
                    buf.as_mut_ptr().cast(),
                    &mut actual,
                )
            } == 0
            {
                let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                out = String::from_utf16_lossy(&buf[..len]);
            }
        }
        unsafe {
            RegCloseKey(hkey);
        }
        out
    }

    let machine = read_value(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        "Path",
    );
    let user = read_value(HKEY_CURRENT_USER, "Environment", "Path");
    match (machine.is_empty(), user.is_empty()) {
        (false, false) => format!("{machine};{user}"),
        (false, true) => machine,
        (true, false) => user,
        (true, true) => String::new(),
    }
}

#[cfg(not(windows))]
fn read_windows_registry_path() -> String {
    String::new()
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
                    if cfg!(windows) {
                        return Some(expanded.trim_end_matches(['\\', '/']).to_string());
                    }
                    return Some(format!("{}/bin", expanded.trim_end_matches('/')));
                }
            }
        }
    }
    None
}

fn version_sub_dirs(root: &str, sub: Option<&str>) -> Vec<String> {
    let Some(expanded) = expand_path(root) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&expanded) else {
        return Vec::new();
    };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let target = match sub {
                Some(s) => e.path().join(s),
                None => e.path(),
            };
            target.is_dir().then_some((name, target))
        })
        .collect();
    sort_version_dirs_desc(&mut dirs);
    dirs.into_iter()
        .map(|(_, p)| p.to_string_lossy().into_owned())
        .collect()
}

fn semver_sort_key(name: &str) -> (u64, u64, u64, String) {
    let trimmed = name.trim_start_matches(['v', 'V']);
    let mut parts = trimmed.split('.');
    let major = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let patch = parts
        .next()
        .and_then(|s| s.split('-').next())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    (major, minor, patch, name.to_string())
}

fn sort_version_dirs_desc(dirs: &mut [(String, PathBuf)]) {
    dirs.sort_by_key(|a| std::cmp::Reverse(semver_sort_key(&a.0)));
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
    sort_version_dirs_desc(&mut dirs);
    dirs.into_iter()
        .map(|(_, p)| p.to_string_lossy().into_owned())
        .collect()
}

fn windows_node_bins() -> Vec<String> {
    let mut dirs = Vec::new();
    if let Some(prefix) = npm_rc_prefix() {
        dirs.push(prefix);
    }
    dirs.extend(version_sub_dirs("%NVM_HOME%", None));
    dirs.extend(version_sub_dirs(r"%APPDATA%\nvm", None));
    dirs.extend(version_sub_dirs(r"%APPDATA%\fnm\node-versions", Some("installation")));
    dirs.extend(version_sub_dirs(
        r"%LOCALAPPDATA%\fnm\node-versions",
        Some("installation"),
    ));
    dirs
}

fn winget_package_dirs_from(entries: &[(String, String)], spec: &AgentSpec) -> Vec<String> {
    let needles = [spec.id.to_ascii_lowercase(), spec.bin.to_ascii_lowercase()];
    entries
        .iter()
        .filter(|(lower_name, _)| needles.iter().any(|needle| lower_name.contains(needle)))
        .map(|(_, path)| path.clone())
        .collect()
}

fn load_winget_packages() -> Vec<(String, String)> {
    let Some(root) = expand_path(r"%LOCALAPPDATA%\Microsoft\WinGet\Packages") else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if !path.is_dir() {
                return None;
            }
            let lower_name = e.file_name().to_string_lossy().to_ascii_lowercase();
            Some((lower_name, path.to_string_lossy().into_owned()))
        })
        .collect()
}

/// Parses the global bin directory printed by `npm`/`pnpm`/`yarn`/`bun`.
pub fn parse_manager_dir(output: &str, prefix: bool) -> Option<String> {
    parse_manager_dir_for(output, prefix, cfg!(windows))
}

/// Platform-parameterized version of [`parse_manager_dir`] for deterministic unit testing.
pub fn parse_manager_dir_for(output: &str, prefix: bool, windows: bool) -> Option<String> {
    let line = output
        .lines()
        .map(|l| l.trim().trim_matches('"'))
        .rfind(|l| !l.is_empty())?;
    let valid = if windows {
        is_windows_absolute(line)
    } else {
        line.starts_with('/')
    };
    if !valid {
        return None;
    }
    if prefix && !windows {
        Some(format!("{}/bin", line.trim_end_matches('/')))
    } else {
        Some(line.to_string())
    }
}

/// Extracts a version string from `--version` output (e.g. `1.2.3`).
pub fn parse_version(output: &str) -> Option<String> {
    static VER_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d+\.\d+(?:\.\d+)?(?:[-+][\w.-]+)?\b").unwrap());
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
        for candidate in candidates_in(dir, bin, cfg!(windows)) {
            if is_executable_file(Path::new(&candidate)) {
                return Some(candidate);
            }
        }
    }
    None
}

fn path_separator() -> &'static str {
    if cfg!(windows) { ";" } else { ":" }
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn push_unique_existing_dir(dirs: &mut Vec<String>, seen: &mut BTreeSet<String>, dir: String) {
    let cleaned = dir.trim().trim_end_matches(['/', '\\']).to_string();
    if cleaned.is_empty() {
        return;
    }
    let valid = if cfg!(windows) {
        is_windows_absolute(&cleaned)
    } else {
        cleaned.starts_with('/')
    };
    if !valid {
        return;
    }
    let key = if cfg!(windows) {
        cleaned.to_ascii_lowercase()
    } else {
        cleaned.clone()
    };
    if !seen.contains(&key) && Path::new(&cleaned).is_dir() {
        seen.insert(key);
        dirs.push(cleaned);
    }
}

/// Builds search directories using purely in-process lookups (env PATH, Windows Registry PATH, cached shell/manager
/// dirs, and standard toolchain directories) with zero subprocess spawns. Non-existent toolchain directories are
/// filtered out once up front so per-agent probing and child `PATH` stay lean on both Linux and Windows.
fn build_fast_search_dirs(cached_shell_dirs: &[String], cached_manager_dirs: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut dirs = Vec::new();

    if cfg!(windows) {
        if let Some(env_path) = env_var_lookup("PATH") {
            for dir in parse_windows_path_with(&env_path, env_var_lookup) {
                push_unique_existing_dir(&mut dirs, &mut seen, dir);
            }
        }
        let reg_path = read_windows_registry_path();
        if !reg_path.is_empty() {
            for dir in parse_windows_path_with(&reg_path, env_var_lookup) {
                push_unique_existing_dir(&mut dirs, &mut seen, dir);
            }
        }
        for dir in WINDOWS_TOOLCHAIN_DIRS {
            if let Some(expanded) = expand_path(dir) {
                push_unique_existing_dir(&mut dirs, &mut seen, expanded);
            }
        }
        for dir in windows_node_bins() {
            push_unique_existing_dir(&mut dirs, &mut seen, dir);
        }
    } else {
        for dir in cached_shell_dirs {
            push_unique_existing_dir(&mut dirs, &mut seen, dir.clone());
        }
        if let Ok(env_path) = env::var("PATH") {
            for part in env_path.split(':') {
                push_unique_existing_dir(&mut dirs, &mut seen, part.to_string());
            }
        }
        for dir in TOOLCHAIN_DIRS {
            if let Some(expanded) = expand_path(dir) {
                push_unique_existing_dir(&mut dirs, &mut seen, expanded);
            }
        }
        if let Some(prefix_bin) = npm_rc_prefix() {
            push_unique_existing_dir(&mut dirs, &mut seen, prefix_bin);
        }
        for bin in nvm_node_bins() {
            push_unique_existing_dir(&mut dirs, &mut seen, bin);
        }
    }
    for dir in cached_manager_dirs {
        push_unique_existing_dir(&mut dirs, &mut seen, dir.clone());
    }
    dirs
}

/// Probes login-shell PATH (Unix) and installed package-manager global bin dirs (`npm`, `pnpm`, `yarn`, `bun`)
/// concurrently so cold environment discovery pays `max(...)` instead of `sum(...)`.
fn discover_env_dirs_parallel(current_dirs: &[String], current_path: &str) -> (Vec<String>, Vec<String>) {
    let managers_present: Vec<(&'static PackageManagerSpec, String)> = PACKAGE_MANAGERS
        .iter()
        .filter_map(|mgr| find_in_dirs(mgr.bin, current_dirs).map(|exe| (mgr, exe)))
        .collect();

    std::thread::scope(|scope| {
        let shell_handle = (!cfg!(windows)).then(|| {
            scope.spawn(|| {
                resolve_login_shell_path()
                    .map(|p| {
                        p.split(':')
                            .map(str::trim)
                            .filter(|s| s.starts_with('/'))
                            .map(str::to_string)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            })
        });

        let mgr_handles: Vec<_> = managers_present
            .into_iter()
            .map(|(mgr, exe)| {
                scope.spawn(move || {
                    let args: Vec<String> = mgr.args.iter().map(|s| (*s).to_string()).collect();
                    let (stdout, code) = run_capture(&exe, &args, Some(current_path), &[], None, MANAGER_TIMEOUT);
                    if code == Some(0) {
                        parse_manager_dir(&stdout, mgr.prefix)
                    } else {
                        None
                    }
                })
            })
            .collect();

        let shell_dirs = shell_handle.and_then(|h| h.join().ok()).unwrap_or_default();
        let manager_dirs = mgr_handles
            .into_iter()
            .filter_map(|h| h.join().ok().flatten())
            .collect();
        (shell_dirs, manager_dirs)
    })
}

fn find_agent_executable(
    spec: &AgentSpec,
    dirs: &[String],
    cache: &DetectCache,
    winget_packages: &mut Option<Vec<(String, String)>>,
) -> Option<String> {
    // Fast-path: check the previously verified executable path first (1 stat call).
    if let Some(entry) = cache.entries.get(spec.id)
        && is_executable_file(Path::new(&entry.executable))
    {
        return Some(entry.executable.clone());
    }
    find_in_dirs(spec.bin, dirs).or_else(|| {
        if cfg!(windows) {
            let win_dirs: Vec<String> = spec.win_dirs.iter().filter_map(|d| expand_path(d)).collect();
            find_in_dirs(spec.bin, &win_dirs).or_else(|| {
                let packages = winget_packages.get_or_insert_with(load_winget_packages);
                let pkg_dirs = winget_package_dirs_from(packages, spec);
                find_in_dirs(spec.bin, &pkg_dirs)
            })
        } else {
            spec.paths
                .iter()
                .filter_map(|p| expand_path(p))
                .find(|p| is_executable_file(Path::new(p)))
        }
    })
}

fn ensure_parent_on_dirs(dirs: &mut Vec<String>, exe: &str) -> bool {
    let Some(parent) = Path::new(exe).parent().map(|p| p.to_string_lossy().into_owned()) else {
        return false;
    };
    let exists = dirs.iter().any(|existing| {
        if cfg!(windows) {
            existing.eq_ignore_ascii_case(&parent)
        } else {
            existing == &parent
        }
    });
    if !exists {
        dirs.push(parent);
        true
    } else {
        false
    }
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
        let tmp = cache_path.with_extension(format!("json.{}.tmp", std::process::id()));
        if fs::write(&tmp, &json).is_ok() && fs::rename(&tmp, cache_path).is_err() {
            let _ = fs::write(cache_path, &json);
            let _ = fs::remove_file(&tmp);
        }
    }
}

/// Instant, zero-subprocess CLI detection using `detect-cache.json`, env/registry PATH, and standard toolchain dirs.
///
/// Typical latency is < 3ms, allowing `AgentServer` to publish the agent catalog immediately on startup before any
/// optional background login-shell, package-manager, or `--version` probes run.
pub fn detect_agents_fast(cache_dir: &Path) -> FastDetectResult {
    let cache_path = cache_dir.join("detect-cache.json");
    let cache = load_cache(&cache_path);
    let mut dirs = build_fast_search_dirs(&cache.shell_dirs, &cache.manager_dirs);
    let sep = path_separator();

    let mut agents = Vec::with_capacity(ZENDIA_AGENTS.len());
    let mut installed_count = 0usize;
    let mut needs_version_probe = false;
    let mut winget_packages: Option<Vec<(String, String)>> = None;

    for spec in ZENDIA_AGENTS {
        let executable = find_agent_executable(spec, &dirs, &cache, &mut winget_packages);
        let mut version = None;
        if let Some(ref exe) = executable {
            installed_count += 1;
            ensure_parent_on_dirs(&mut dirs, exe);
            let stamp = file_stamp(Path::new(exe)).unwrap_or_default();
            if let Some(entry) = cache.entries.get(spec.id)
                && entry.executable == *exe
                && entry.stamp == stamp
            {
                version = entry.version.clone();
            } else {
                needs_version_probe = true;
            }
        }
        agents.push(DetectedAgent {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            description: spec.description.to_string(),
            icon: spec.icon.to_string(),
            accent_rgb: spec.accent_rgb,
            bin: spec.bin.to_string(),
            install: spec.install_for_os().to_string(),
            installed: executable.is_some(),
            executable,
            version,
        });
    }

    let now = now_unix_secs();
    let env_cache_stale =
        cache.env_probed_at_unix == 0 || now.saturating_sub(cache.env_probed_at_unix) >= ENV_CACHE_TTL_SECS;
    let missing_any = installed_count < ZENDIA_AGENTS.len();
    let needs_slow_env_probe = installed_count == 0 || (missing_any && env_cache_stale);

    FastDetectResult {
        result: DetectResult {
            agents,
            path: dirs.join(sep),
        },
        needs_slow_env_probe,
        needs_version_probe,
    }
}

/// Detects all supported coding agent CLIs, running login-shell / package-manager discovery and `--version` probes
/// concurrently and caching discovered environment paths + version stamps in `detect-cache.json`.
/// When `force_env_probe` is false, re-probing login-shell and package-manager directories is skipped while the
/// cached environment snapshot is still within `ENV_CACHE_TTL_SECS`.
pub fn detect_agents_with_options(cache_dir: &Path, probe_versions: bool, force_env_probe: bool) -> DetectResult {
    let cache_path = cache_dir.join("detect-cache.json");
    let mut cache = load_cache(&cache_path);
    let mut dirs = build_fast_search_dirs(&cache.shell_dirs, &cache.manager_dirs);
    let sep = path_separator();
    let mut path_str = dirs.join(sep);

    let mut found_execs: BTreeMap<&'static str, Option<String>> = BTreeMap::new();
    let mut missing_any = false;
    let mut installed_count = 0usize;
    let mut winget_packages: Option<Vec<(String, String)>> = None;
    for spec in ZENDIA_AGENTS {
        let exe = find_agent_executable(spec, &dirs, &cache, &mut winget_packages);
        if exe.is_some() {
            installed_count += 1;
        } else {
            missing_any = true;
        }
        found_execs.insert(spec.id, exe);
    }

    let mut cache_dirty = false;
    let now = now_unix_secs();
    let env_cache_stale =
        cache.env_probed_at_unix == 0 || now.saturating_sub(cache.env_probed_at_unix) >= ENV_CACHE_TTL_SECS;

    // Only pay for login-shell / package-manager probing when forced, stale, or no agents were found yet —
    // and run all probes concurrently in one scope.
    if missing_any && (force_env_probe || env_cache_stale || installed_count == 0) {
        let (shell_dirs, manager_dirs) = discover_env_dirs_parallel(&dirs, &path_str);
        let mut seen: BTreeSet<String> = dirs
            .iter()
            .map(|d| {
                if cfg!(windows) {
                    d.to_ascii_lowercase()
                } else {
                    d.clone()
                }
            })
            .collect();
        for d in shell_dirs.iter().chain(manager_dirs.iter()) {
            push_unique_existing_dir(&mut dirs, &mut seen, d.clone());
        }
        path_str = dirs.join(sep);
        if cache.shell_dirs != shell_dirs || cache.manager_dirs != manager_dirs || cache.env_probed_at_unix != now {
            cache.shell_dirs = shell_dirs;
            cache.manager_dirs = manager_dirs;
            cache.env_probed_at_unix = now;
            cache_dirty = true;
        }
        for spec in ZENDIA_AGENTS {
            if found_execs.get(spec.id).and_then(|v| v.as_ref()).is_none()
                && let Some(exe) = find_in_dirs(spec.bin, &dirs)
            {
                found_execs.insert(spec.id, Some(exe));
            }
        }
    }

    // Ensure every found executable's parent directory is on PATH before running any `--version` probes.
    let mut path_changed = false;
    for exe in found_execs.values().flatten() {
        if ensure_parent_on_dirs(&mut dirs, exe) {
            path_changed = true;
        }
    }
    if path_changed {
        path_str = dirs.join(sep);
    }

    // Collect agents that need a live `--version` probe (uncached or executable stamp changed) and run them in parallel.
    let mut cached_versions: BTreeMap<&'static str, Option<String>> = BTreeMap::new();
    let mut to_probe: Vec<(&'static str, String, String)> = Vec::new();
    for spec in ZENDIA_AGENTS {
        if let Some(Some(exe)) = found_execs.get(spec.id) {
            let stamp = file_stamp(Path::new(exe)).unwrap_or_default();
            if let Some(entry) = cache.entries.get(spec.id)
                && entry.executable == *exe
                && entry.stamp == stamp
            {
                cached_versions.insert(spec.id, entry.version.clone());
            } else if probe_versions {
                to_probe.push((spec.id, exe.clone(), stamp));
            }
        }
    }

    if !to_probe.is_empty() {
        let probed: Vec<(&'static str, String, String, Option<String>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = to_probe
                .into_iter()
                .map(|(id, exe, stamp)| {
                    let path_ref = path_str.as_str();
                    scope.spawn(move || {
                        let (stdout, code) = run_capture(
                            &exe,
                            &["--version".to_string()],
                            Some(path_ref),
                            &[],
                            None,
                            VERSION_TIMEOUT,
                        );
                        let version = (code == Some(0)).then(|| parse_version(&stdout)).flatten();
                        (id, exe, stamp, version)
                    })
                })
                .collect();
            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        });
        for (id, exe, stamp, version) in probed {
            if version.is_some() {
                cache.entries.insert(
                    id.to_string(),
                    DetectCacheEntry {
                        executable: exe,
                        stamp,
                        version: version.clone(),
                    },
                );
                cache_dirty = true;
            }
            cached_versions.insert(id, version);
        }
    }

    let mut agents = Vec::with_capacity(ZENDIA_AGENTS.len());
    for spec in ZENDIA_AGENTS {
        let executable = found_execs.get(spec.id).cloned().flatten();
        let version = cached_versions.remove(spec.id).flatten();
        agents.push(DetectedAgent {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            description: spec.description.to_string(),
            icon: spec.icon.to_string(),
            accent_rgb: spec.accent_rgb,
            bin: spec.bin.to_string(),
            install: spec.install_for_os().to_string(),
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

    #[cfg(target_os = "linux")]
    #[test]
    fn probes_run_outside_our_session() {
        let script = "read -r stat < /proc/$$/stat; set -- $stat; echo $$ $5 $6".to_string();
        let (output, code) = run_capture(
            "/bin/sh",
            &["-c".to_string(), script],
            None,
            &[],
            None,
            Duration::from_secs(10),
        );
        assert_eq!(code, Some(0));
        let ids: Vec<&str> = output.split_whitespace().collect();
        // The process, its group and its session.
        assert_eq!(ids.len(), 3, "{output}");
        assert!(ids.iter().all(|id| *id == ids[0]), "{output}");
    }

    #[cfg(unix)]
    #[test]
    fn a_probe_that_hangs_is_ended_with_its_children() {
        let marker = format!("{}.25", 100_000 + std::process::id());
        let started = Instant::now();
        let (_, code) = run_capture(
            "/bin/sh",
            &["-c".to_string(), format!("sleep {marker} & sleep {marker}; true")],
            None,
            &[],
            None,
            Duration::from_millis(300),
        );
        assert_eq!(code, None);
        assert!(started.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(200));
        let left = Command::new("pgrep").args(["-f", &format!("^sleep {marker}")]).output();
        if let Ok(left) = left {
            assert_eq!(String::from_utf8_lossy(&left.stdout), "");
        }
    }

    #[test]
    fn expands_tilde_and_env_vars() {
        let expanded = expand_path_with("%CUSTOM_BIN%/bin", |k| {
            (k == "CUSTOM_BIN").then(|| "/opt/custom".to_string())
        });
        assert_eq!(expanded.as_deref(), Some("/opt/custom/bin"));
        assert_eq!(expand_path_with("%UNSET_VAR%/bin", |_| None), None);
        let win_tilde = expand_path_with(r"~\.bun\bin", |_| None).unwrap();
        assert!(win_tilde.ends_with(".bun/bin") || win_tilde.ends_with(r".bun\bin"));
    }

    #[test]
    fn parses_marked_shell_path_and_versions() {
        let raw = "banner\n__ZENDIA_SHELL_ENV_BEGIN__\n/usr/local/bin:/usr/bin\n__ZENDIA_SHELL_ENV_END__\ntrailer\n";
        assert_eq!(extract_marked_path(raw).as_deref(), Some("/usr/local/bin:/usr/bin"));
        assert_eq!(parse_version("2.1.42 (Claude Code)\n").as_deref(), Some("2.1.42"));
        assert_eq!(
            parse_manager_dir_for("/home/me/.npm-global\n", true, false).as_deref(),
            Some("/home/me/.npm-global/bin")
        );
        assert_eq!(
            parse_manager_dir_for("C:\\Users\\me\\AppData\\Roaming\\npm\r\n", true, true).as_deref(),
            Some(r"C:\Users\me\AppData\Roaming\npm")
        );
        assert_eq!(parse_manager_dir_for("error: unknown command\n", false, false), None);
    }

    #[test]
    fn windows_path_candidates_and_shim_parsing() {
        assert!(is_windows_absolute(r"C:\Users\me\.bun\bin"));
        assert!(is_windows_absolute(r"\\server\share\bin"));
        assert!(!is_windows_absolute("relative\\bin"));

        let parsed = parse_windows_path_with(r#""%APPDATA%\npm";C:\Tools;relative;%MISSING%\bin"#, |k| {
            (k == "APPDATA").then(|| r"C:\Users\me\AppData\Roaming".to_string())
        });
        assert_eq!(parsed, vec![r"C:\Users\me\AppData\Roaming\npm", r"C:\Tools"]);

        assert_eq!(
            candidates_in(r"C:\Users\me\.bun\bin\", "opencode", true),
            vec![
                r"C:\Users\me\.bun\bin\opencode.exe",
                r"C:\Users\me\.bun\bin\opencode.cmd",
                r"C:\Users\me\.bun\bin\opencode.bat",
            ]
        );

        let npm_shim = r#"@ECHO off
SET "_prog=node"
endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & "%_prog%"  "%dp0%\node_modules\@openai\codex\bin\codex.js" %*
"#;
        let cmds = parse_batch_shim(npm_shim);
        assert_eq!(
            cmds,
            vec![vec![
                "%_prog%".to_string(),
                r"%dp0%\node_modules\@openai\codex\bin\codex.js".to_string(),
            ]]
        );
        assert_eq!(shim_program(npm_shim), "node");

        let versions = vec![
            "2026.2.10-abc123".to_string(),
            "2026.10.1-def456".to_string(),
            "2026.10.1-999999".to_string(),
        ];
        assert_eq!(newest_cursor_version(&versions), Some("2026.10.1-def456"));
    }

    #[test]
    fn spec_lookup_normalizes_claude_code_alias() {
        assert_eq!(spec_by_id("claude-code").map(|s| s.id), Some("claude"));
        assert_eq!(spec_by_id("antigravity").map(|s| s.bin), Some("agy"));
    }

    #[test]
    fn fast_detect_uses_cached_versions_and_respects_env_ttl() {
        let dir = env::temp_dir().join(format!(
            "zendia-detect-fast-test-{}-{}",
            std::process::id(),
            now_unix_secs()
        ));
        let _ = fs::create_dir_all(&dir);
        let fake_exe = dir.join(if cfg!(windows) {
            "fake-claude.exe"
        } else {
            "fake-claude"
        });
        fs::write(&fake_exe, "#!/bin/sh\necho 9.9.9\n").unwrap();
        #[cfg(unix)]
        {
            let mut perms = fs::metadata(&fake_exe).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&fake_exe, perms).unwrap();
        }
        let stamp = file_stamp(&fake_exe).unwrap();
        let mut cache = DetectCache {
            entries: BTreeMap::new(),
            shell_dirs: vec![dir.to_string_lossy().into_owned()],
            manager_dirs: Vec::new(),
            env_probed_at_unix: now_unix_secs(),
        };
        cache.entries.insert(
            "claude".to_string(),
            DetectCacheEntry {
                executable: fake_exe.to_string_lossy().into_owned(),
                stamp,
                version: Some("9.9.9".to_string()),
            },
        );
        save_cache(&dir.join("detect-cache.json"), &cache);

        let fast = detect_agents_fast(&dir);
        let claude = fast.result.agents.iter().find(|a| a.id == "claude").unwrap();
        assert!(claude.installed);
        assert_eq!(claude.executable.as_deref(), Some(fake_exe.to_string_lossy().as_ref()));
        assert_eq!(claude.version.as_deref(), Some("9.9.9"));
        assert!(!fast.needs_slow_env_probe);

        // Stale env timestamp should schedule a background env probe when not all agents are installed.
        cache.env_probed_at_unix = 1;
        save_cache(&dir.join("detect-cache.json"), &cache);
        let stale = detect_agents_fast(&dir);
        if stale.result.agents.iter().any(|a| !a.installed) {
            assert!(stale.needs_slow_env_probe);
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
