/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Cross-platform text-to-speech (TTS) interface for Reader View's Read Aloud (Narrate).
//!
//! Ladybird's Web Speech `speechSynthesis` API is currently an unimplemented stub (`LibWeb/Bindings/Rust/src/speech`),
//! so Zendia drives native TTS behind [`TtsBackend`]. On Linux this talks directly to `speech-dispatcher` over SSIP
//! (Unix domain socket or `SPEECHD_ADDRESS`), falling back to `espeak-ng`/`espeak` if installed; macOS and Windows
//! backends plug into the same trait.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// A synthesis voice reported by the platform TTS backend.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TtsVoice {
    /// Stable voice identifier persisted in settings (speech-dispatcher voice name or platform URI).
    pub id: String,
    /// Human-readable voice display name.
    pub name: String,
    /// BCP-47 language tag (e.g. `"en-US"`, `"ar"`, `"fr-FR"`).
    pub lang: String,
    /// Whether this voice is the platform's default voice.
    #[serde(default)]
    pub is_default: bool,
}

impl TtsVoice {
    /// Human-readable label matching Firefox's `NarrateControls._createVoiceLabel` (`narrate.properties: voiceLabel`).
    pub fn display_label(&self) -> String {
        if self.lang.is_empty() {
            self.name.clone()
        } else if self.name.eq_ignore_ascii_case(&self.lang) {
            self.lang.clone()
        } else {
            format!("{} ({})", self.name, self.lang)
        }
    }

    /// Primary language subtag in lowercase (e.g. `"en-US"` → `"en"`).
    pub fn primary_lang(&self) -> String {
        self.lang.split(['-', '_']).next().unwrap_or("").to_ascii_lowercase()
    }
}

/// Asynchronous playback and voice-discovery events emitted by a [`TtsBackend`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TtsEvent {
    /// Speech output for `utterance_id` has begun.
    Started { utterance_id: u64 },
    /// Speech output for `utterance_id` finished naturally (not cancelled).
    Finished { utterance_id: u64 },
    /// Speech output for `utterance_id` failed.
    Error { utterance_id: u64, message: String },
    /// The available voice list changed.
    VoicesChanged(Vec<TtsVoice>),
}

/// Callback receiving asynchronous [`TtsEvent`] notifications from the TTS backend.
pub type TtsEventCallback = Arc<dyn Fn(TtsEvent) + Send + Sync>;

/// Cross-platform text-to-speech synthesis backend for Reader View Narrate.
pub trait TtsBackend: Send + Sync {
    /// Returns the currently discovered synthesis voices.
    fn list_voices(&self) -> Vec<TtsVoice>;

    /// Whether a speech synthesizer is reachable on this machine.
    fn is_available(&self) -> bool {
        !self.list_voices().is_empty()
    }

    /// Speaks `text` for `utterance_id`, cancelling any previous utterance.
    ///
    /// `rate` uses Firefox's & speech-dispatcher's shared `-100..=100` integer scale (`0` = default 1.0x speed).
    fn speak(&self, utterance_id: u64, text: &str, voice_id: Option<&str>, lang: Option<&str>, rate: i32);

    /// Pauses the active utterance if supported.
    fn pause(&self);

    /// Resumes a paused utterance if supported.
    fn resume(&self);

    /// Stops and clears any queued or active speech immediately.
    fn stop(&self);
}

/// No-op TTS backend used in headless unit tests, gallery fixtures, and platforms not wired yet.
#[derive(Default)]
pub struct NoopTtsBackend;

impl TtsBackend for NoopTtsBackend {
    fn list_voices(&self) -> Vec<TtsVoice> {
        Vec::new()
    }

    fn speak(&self, _utterance_id: u64, _text: &str, _voice_id: Option<&str>, _lang: Option<&str>, _rate: i32) {}

    fn pause(&self) {}

    fn resume(&self) {}

    fn stop(&self) {}
}

/// Returns the default platform [`TtsBackend`] for the live browser window.
pub fn platform_tts_backend(callback: TtsEventCallback) -> Arc<dyn TtsBackend> {
    #[cfg(target_os = "linux")]
    {
        Arc::new(linux::LinuxSpeechDispatcherBackend::new(callback))
    }
    #[cfg(target_os = "windows")]
    {
        Arc::new(windows::WindowsSpeechBackend::new(callback))
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = callback;
        Arc::new(NoopTtsBackend)
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::{TtsBackend, TtsEvent, TtsEventCallback, TtsVoice};
    use std::io::{BufRead, BufReader, Write};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::sync::{Arc, Mutex};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// Persistent hidden PowerShell SAPI5 (`System.Speech.Synthesis.SpeechSynthesizer`) worker.
    /// Avoids per-utterance process startup latency and supports live pause, resume, cancel, rate, and voice selection.
    const WORKER_SCRIPT: &str = r#"
Add-Type -AssemblyName System.Speech
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
$currentId = 0
$cancelled = $false

$voices = @()
foreach ($v in $synth.GetInstalledVoices()) {
    if ($v.Enabled) {
        $info = $v.VoiceInfo
        $voices += "$($info.Name)`t$($info.Culture.Name)"
    }
}
[Console]::Out.WriteLine("VOICES " + ($voices -join "|"))
[Console]::Out.Flush()

$synth.add_SpeakCompleted({
    param($s, $e)
    if ($e.Cancelled) { return }
    if ($e.Error) {
        [Console]::Out.WriteLine("ERROR $currentId $($e.Error.Message)")
    } else {
        [Console]::Out.WriteLine("FINISHED $currentId")
    }
    [Console]::Out.Flush()
})

while ($true) {
    $line = [Console]::In.ReadLine()
    if ($null -eq $line) { break }
    if ($line -eq "STOP") {
        $synth.SpeakAsyncCancelAll()
    } elseif ($line -eq "PAUSE") {
        $synth.Pause()
    } elseif ($line -eq "RESUME") {
        $synth.Resume()
    } elseif ($line.StartsWith("SPEAK ")) {
        $parts = $line.Substring(6).Split("`t", 4)
        if ($parts.Length -ge 4) {
            $synth.SpeakAsyncCancelAll()
            $currentId = [uint64]$parts[0]
            $rate = [int]$parts[1]
            $voice = $parts[2]
            $text = [System.Text.Encoding]::UTF8.GetString([System.Convert]::FromBase64String($parts[3]))
            $synth.Rate = [Math]::Max(-10, [Math]::Min(10, $rate))
            if ($voice.Length -gt 0) {
                try { $synth.SelectVoice($voice) } catch {}
            }
            [Console]::Out.WriteLine("STARTED $currentId")
            [Console]::Out.Flush()
            [void]$synth.SpeakAsync($text)
        }
    }
}
$synth.Dispose()
"#;

    struct WorkerState {
        _child: Option<Child>,
        stdin: Option<ChildStdin>,
        voices: Vec<TtsVoice>,
    }

    pub struct WindowsSpeechBackend {
        state: Arc<Mutex<WorkerState>>,
    }

    impl WindowsSpeechBackend {
        pub fn new(callback: TtsEventCallback) -> Self {
            let state = Arc::new(Mutex::new(WorkerState {
                _child: None,
                stdin: None,
                voices: Vec::new(),
            }));

            let spawn = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    WORKER_SCRIPT,
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn();

            if let Ok(mut child) = spawn {
                let stdin = child.stdin.take();
                let stdout = child.stdout.take();
                {
                    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    guard._child = Some(child);
                    guard.stdin = stdin;
                }
                if let Some(stdout) = stdout {
                    let state_bg = Arc::clone(&state);
                    let _ = std::thread::Builder::new()
                        .name("zendia-win-tts".into())
                        .spawn(move || {
                            let reader = BufReader::new(stdout);
                            for line in reader.lines().map_while(Result::ok) {
                                if let Some(rest) = line.strip_prefix("VOICES ") {
                                    let mut list = Vec::new();
                                    for (idx, item) in rest.split('|').filter(|s| !s.is_empty()).enumerate() {
                                        let mut cols = item.splitn(2, '\t');
                                        let name = cols.next().unwrap_or("").trim();
                                        let lang = cols.next().unwrap_or("").trim();
                                        if !name.is_empty() {
                                            list.push(TtsVoice {
                                                id: name.to_string(),
                                                name: name.to_string(),
                                                lang: lang.to_string(),
                                                is_default: idx == 0,
                                            });
                                        }
                                    }
                                    state_bg.lock().unwrap_or_else(|e| e.into_inner()).voices = list.clone();
                                    callback(TtsEvent::VoicesChanged(list));
                                } else if let Some(id_str) = line.strip_prefix("STARTED ")
                                    && let Ok(utterance_id) = id_str.trim().parse::<u64>()
                                {
                                    callback(TtsEvent::Started { utterance_id });
                                } else if let Some(id_str) = line.strip_prefix("FINISHED ")
                                    && let Ok(utterance_id) = id_str.trim().parse::<u64>()
                                {
                                    callback(TtsEvent::Finished { utterance_id });
                                } else if let Some(rest) = line.strip_prefix("ERROR ")
                                    && let Some((id_str, msg)) = rest.split_once(' ')
                                    && let Ok(utterance_id) = id_str.trim().parse::<u64>()
                                {
                                    callback(TtsEvent::Error {
                                        utterance_id,
                                        message: msg.to_string(),
                                    });
                                }
                            }
                        });
                }
            }

            Self { state }
        }

        fn send_line(&self, line: &str) {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(stdin) = guard.stdin.as_mut() {
                let _ = writeln!(stdin, "{line}");
                let _ = stdin.flush();
            }
        }
    }

    impl TtsBackend for WindowsSpeechBackend {
        fn list_voices(&self) -> Vec<TtsVoice> {
            self.state.lock().unwrap_or_else(|e| e.into_inner()).voices.clone()
        }

        fn is_available(&self) -> bool {
            self.state.lock().unwrap_or_else(|e| e.into_inner()).stdin.is_some()
        }

        fn speak(&self, utterance_id: u64, text: &str, voice_id: Option<&str>, _lang: Option<&str>, rate: i32) {
            use base64::Engine as _;
            // Map `-100..=100` to SAPI's `-10..=10`.
            let sapi_rate = (rate.clamp(-100, 100) as f32 / 10.0).round() as i32;
            let voice = voice_id.unwrap_or("").replace(['\t', '\r', '\n'], " ");
            let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
            self.send_line(&format!("SPEAK {utterance_id}\t{sapi_rate}\t{voice}\t{encoded}"));
        }

        fn pause(&self) {
            self.send_line("PAUSE");
        }

        fn resume(&self) {
            self.send_line("RESUME");
        }

        fn stop(&self) {
            self.send_line("STOP");
        }
    }
}

/// Formats SSIP data text safely: flattens newlines into spaces and dot-stuffs leading periods per SSIP §4.
pub fn ssip_escape_text(text: &str) -> String {
    let clean = text.replace(['\r', '\n'], " ");
    let trimmed = clean.trim();
    if trimmed.starts_with('.') {
        format!(".{trimmed}")
    } else {
        trimmed.to_string()
    }
}

/// Parses one `249-<name>\t<lang>\t<variant>` line from speech-dispatcher's `LIST SYNTHESIS_VOICES` reply.
pub fn parse_ssip_voice_line(line: &str) -> Option<TtsVoice> {
    let body = line.strip_prefix("249-")?;
    let mut parts = body.split('\t');
    let name = parts.next()?.trim();
    if name.is_empty() {
        return None;
    }
    let lang = parts.next().unwrap_or("").trim();
    let lang = if lang.eq_ignore_ascii_case("none") { "" } else { lang };
    Some(TtsVoice {
        id: name.to_string(),
        name: name.to_string(),
        lang: lang.to_string(),
        is_default: false,
    })
}

#[cfg(target_os = "linux")]
pub mod linux {
    use super::{TtsBackend, TtsEvent, TtsEventCallback, TtsVoice, parse_ssip_voice_line, ssip_escape_text};
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

    enum WorkerCmd {
        RefreshVoices,
        Speak {
            utterance_id: u64,
            text: String,
            voice_id: Option<String>,
            lang: Option<String>,
            rate: i32,
        },
        Pause,
        Resume,
        Stop,
    }

    enum StreamKind {
        Unix(UnixStream),
        Tcp(TcpStream),
    }

    impl StreamKind {
        fn try_clone_reader(&self) -> std::io::Result<Box<dyn std::io::Read + Send>> {
            match self {
                Self::Unix(s) => Ok(Box::new(s.try_clone()?)),
                Self::Tcp(s) => Ok(Box::new(s.try_clone()?)),
            }
        }

        fn write_all_flush(&mut self, data: &[u8]) -> std::io::Result<()> {
            match self {
                Self::Unix(s) => {
                    s.write_all(data)?;
                    s.flush()
                }
                Self::Tcp(s) => {
                    s.write_all(data)?;
                    s.flush()
                }
            }
        }

        fn shutdown_both(&self) {
            match self {
                Self::Unix(s) => {
                    let _ = s.shutdown(std::net::Shutdown::Both);
                }
                Self::Tcp(s) => {
                    let _ = s.shutdown(std::net::Shutdown::Both);
                }
            }
        }
    }

    struct SsipReply {
        code: u16,
        lines: Vec<String>,
    }

    struct SsipClient {
        writer: StreamKind,
        reply_rx: mpsc::Receiver<SsipReply>,
        msg_to_utterance: Arc<Mutex<HashMap<u64, u64>>>,
        pending_utterance: Arc<Mutex<Option<u64>>>,
    }

    impl Drop for SsipClient {
        fn drop(&mut self) {
            self.writer.shutdown_both();
        }
    }

    impl SsipClient {
        fn connect(socket_override: Option<PathBuf>, callback: TtsEventCallback) -> Option<Self> {
            let stream = connect_ssip_stream(socket_override)?;
            let reader_stream = stream.try_clone_reader().ok()?;
            let (reply_tx, reply_rx) = mpsc::channel::<SsipReply>();
            let msg_to_utterance = Arc::new(Mutex::new(HashMap::<u64, u64>::new()));
            let pending_utterance = Arc::new(Mutex::new(None::<u64>));
            let map_for_reader = Arc::clone(&msg_to_utterance);
            let pending_for_reader = Arc::clone(&pending_utterance);

            let _ = std::thread::Builder::new()
                .name("zendia-ssip-rx".into())
                .spawn(move || {
                    let mut reader = BufReader::new(reader_stream);
                    let mut pending_lines: Vec<String> = Vec::new();
                    let mut notif_lines: Vec<String> = Vec::new();
                    let mut line = String::new();
                    loop {
                        line.clear();
                        match reader.read_line(&mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                        let trimmed = line.trim_end_matches(['\r', '\n']);
                        if trimmed.len() < 4 {
                            continue;
                        }
                        let bytes = trimmed.as_bytes();
                        let Ok(code) = trimmed[0..3].parse::<u16>() else {
                            continue;
                        };
                        let sep = bytes[3] as char;
                        if (700..800).contains(&code) {
                            notif_lines.push(trimmed.to_string());
                            if sep == ' ' {
                                handle_ssip_notification(code, &notif_lines, &map_for_reader, &callback);
                                notif_lines.clear();
                            }
                        } else {
                            pending_lines.push(trimmed.to_string());
                            if sep == ' ' {
                                let lines = std::mem::take(&mut pending_lines);
                                // Register `msg_id -> utterance_id` on the reader thread as soon as `225` arrives,
                                // before the reader can possibly process subsequent `701`/`702` notifications.
                                if code == 225
                                    && let Some(uid) =
                                        pending_for_reader.lock().unwrap_or_else(|e| e.into_inner()).take()
                                    && let Some(msg_id) = lines.iter().find_map(|l| {
                                        l.strip_prefix("225-").and_then(|rest| rest.trim().parse::<u64>().ok())
                                    })
                                {
                                    map_for_reader
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .insert(msg_id, uid);
                                }
                                if reply_tx.send(SsipReply { code, lines }).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                });

            let mut client = Self {
                writer: stream,
                reply_rx,
                msg_to_utterance,
                pending_utterance,
            };
            let _ = client.command("SET SELF CLIENT_NAME zendia:reader:main");
            let _ = client.command("SET SELF NOTIFICATION ALL ON");
            Some(client)
        }

        fn command(&mut self, cmd: &str) -> Option<SsipReply> {
            let wire = format!("{cmd}\r\n");
            self.writer.write_all_flush(wire.as_bytes()).ok()?;
            self.reply_rx.recv_timeout(Duration::from_secs(2)).ok()
        }

        fn list_voices(&mut self) -> Vec<TtsVoice> {
            let Some(reply) = self.command("LIST SYNTHESIS_VOICES") else {
                return Vec::new();
            };
            if reply.code != 249 {
                return Vec::new();
            }
            let mut voices: Vec<TtsVoice> = reply
                .lines
                .iter()
                .filter_map(|line| parse_ssip_voice_line(line))
                .collect();
            if let Some(first) = voices.first_mut() {
                first.is_default = true;
            }
            voices
        }

        fn speak(
            &mut self,
            utterance_id: u64,
            text: &str,
            voice_id: Option<&str>,
            lang: Option<&str>,
            rate: i32,
        ) -> bool {
            let _ = self.command("CANCEL SELF");
            let clamped = rate.clamp(-100, 100);
            let _ = self.command(&format!("SET SELF RATE {clamped}"));
            if let Some(voice) = voice_id.filter(|v| !v.is_empty() && *v != "automatic") {
                let safe_voice = voice.replace(['\r', '\n'], "");
                let _ = self.command(&format!("SET SELF SYNTHESIS_VOICE {safe_voice}"));
            } else if let Some(l) = lang.filter(|l| !l.is_empty()) {
                let primary = l.split(['-', '_']).next().unwrap_or(l).replace(['\r', '\n'], "");
                let _ = self.command(&format!("SET SELF LANGUAGE {primary}"));
            }
            let Some(ack) = self.command("SPEAK") else {
                return false;
            };
            if ack.code != 230 {
                return false;
            }
            let escaped = ssip_escape_text(text);
            let payload = format!("{escaped}\r\n.\r\n");
            *self.pending_utterance.lock().unwrap_or_else(|e| e.into_inner()) = Some(utterance_id);
            if self.writer.write_all_flush(payload.as_bytes()).is_err() {
                *self.pending_utterance.lock().unwrap_or_else(|e| e.into_inner()) = None;
                return false;
            }
            let Some(queued) = self.reply_rx.recv_timeout(Duration::from_secs(2)).ok() else {
                *self.pending_utterance.lock().unwrap_or_else(|e| e.into_inner()) = None;
                return false;
            };
            if queued.code != 225 {
                *self.pending_utterance.lock().unwrap_or_else(|e| e.into_inner()) = None;
                return false;
            }
            true
        }

        fn pause(&mut self) -> bool {
            self.command("PAUSE SELF").is_some()
        }

        fn resume(&mut self) -> bool {
            self.command("RESUME SELF").is_some()
        }

        fn stop(&mut self) -> bool {
            self.msg_to_utterance.lock().unwrap_or_else(|e| e.into_inner()).clear();
            self.command("CANCEL SELF").is_some()
        }
    }

    fn handle_ssip_notification(
        code: u16,
        lines: &[String],
        map: &Arc<Mutex<HashMap<u64, u64>>>,
        callback: &TtsEventCallback,
    ) {
        let prefix = format!("{code}-");
        let msg_id = lines
            .first()
            .and_then(|l| l.strip_prefix(&prefix))
            .and_then(|rest| rest.trim().parse::<u64>().ok());
        let Some(msg_id) = msg_id else {
            return;
        };
        let utterance_id = {
            let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
            if code == 702 || code == 704 {
                guard.remove(&msg_id)
            } else {
                guard.get(&msg_id).copied()
            }
        };
        let Some(utterance_id) = utterance_id else {
            return;
        };
        match code {
            701 => callback(TtsEvent::Started { utterance_id }),
            702 => callback(TtsEvent::Finished { utterance_id }),
            _ => {}
        }
    }

    fn connect_ssip_stream(socket_override: Option<PathBuf>) -> Option<StreamKind> {
        if let Some(path) = socket_override {
            return UnixStream::connect(path).ok().map(StreamKind::Unix);
        }
        if let Ok(addr) = std::env::var("SPEECHD_ADDRESS") {
            let trimmed = addr.trim();
            if let Some(path) = trimmed.strip_prefix("unix_socket:") {
                if let Ok(stream) = UnixStream::connect(path) {
                    return Some(StreamKind::Unix(stream));
                }
            } else if let Some(host_port) = trimmed.strip_prefix("inet_socket:") {
                if let Ok(stream) = TcpStream::connect(host_port) {
                    return Some(StreamKind::Tcp(stream));
                }
            } else if trimmed.starts_with('/')
                && let Ok(stream) = UnixStream::connect(trimmed)
            {
                return Some(StreamKind::Unix(stream));
            }
        }
        let mut candidates = Vec::new();
        if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR")
            && !runtime.is_empty()
        {
            candidates.push(PathBuf::from(runtime).join("speech-dispatcher/speechd.sock"));
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.is_empty()
        {
            candidates.push(PathBuf::from(home).join(".config/speech-dispatcher/speechd.sock"));
        }
        for path in &candidates {
            if let Ok(stream) = UnixStream::connect(path) {
                return Some(StreamKind::Unix(stream));
            }
        }
        // Best-effort auto-spawn if `speech-dispatcher` is installed in PATH.
        if let Ok(status) = Command::new("speech-dispatcher")
            .arg("--spawn")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            && status.success()
        {
            std::thread::sleep(Duration::from_millis(120));
            for path in &candidates {
                if let Ok(stream) = UnixStream::connect(path) {
                    return Some(StreamKind::Unix(stream));
                }
            }
        }
        None
    }

    fn find_espeak_binary() -> Option<&'static str> {
        ["espeak-ng", "espeak"].into_iter().find(|&bin| {
            Command::new(bin)
                .arg("--version")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        })
    }

    /// Linux TTS backend speaking SSIP to `speech-dispatcher`, with `espeak-ng`/`espeak` fallback.
    pub struct LinuxSpeechDispatcherBackend {
        tx: Mutex<Option<mpsc::Sender<WorkerCmd>>>,
        voices: Arc<Mutex<Vec<TtsVoice>>>,
    }

    impl LinuxSpeechDispatcherBackend {
        pub fn new(callback: TtsEventCallback) -> Self {
            Self::with_socket(None, callback)
        }

        /// Connects explicitly to `socket_path` (used by tests with a local mock SSIP server).
        pub fn with_socket(socket_path: Option<PathBuf>, callback: TtsEventCallback) -> Self {
            let voices = Arc::new(Mutex::new(Vec::new()));
            let voices_worker = Arc::clone(&voices);
            let (tx, rx) = mpsc::channel::<WorkerCmd>();
            let _ = std::thread::Builder::new()
                .name("zendia-tts".into())
                .spawn(move || run_worker(rx, socket_path, voices_worker, callback));
            let _ = tx.send(WorkerCmd::RefreshVoices);
            Self {
                tx: Mutex::new(Some(tx)),
                voices,
            }
        }
    }

    impl Drop for LinuxSpeechDispatcherBackend {
        fn drop(&mut self) {
            if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = tx.send(WorkerCmd::Stop);
            }
        }
    }

    impl TtsBackend for LinuxSpeechDispatcherBackend {
        fn list_voices(&self) -> Vec<TtsVoice> {
            self.voices.lock().unwrap_or_else(|e| e.into_inner()).clone()
        }

        fn speak(&self, utterance_id: u64, text: &str, voice_id: Option<&str>, lang: Option<&str>, rate: i32) {
            if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let _ = tx.send(WorkerCmd::Speak {
                    utterance_id,
                    text: text.to_string(),
                    voice_id: voice_id.map(str::to_string),
                    lang: lang.map(str::to_string),
                    rate,
                });
            }
        }

        fn pause(&self) {
            if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let _ = tx.send(WorkerCmd::Pause);
            }
        }

        fn resume(&self) {
            if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let _ = tx.send(WorkerCmd::Resume);
            }
        }

        fn stop(&self) {
            if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let _ = tx.send(WorkerCmd::Stop);
            }
        }
    }

    fn run_worker(
        rx: mpsc::Receiver<WorkerCmd>,
        socket_override: Option<PathBuf>,
        voices_store: Arc<Mutex<Vec<TtsVoice>>>,
        callback: TtsEventCallback,
    ) {
        let mut client = SsipClient::connect(socket_override.clone(), Arc::clone(&callback));
        let espeak_bin = if client.is_none() && socket_override.is_none() {
            find_espeak_binary()
        } else {
            None
        };
        let active_child: Arc<Mutex<Option<(u64, Child)>>> = Arc::new(Mutex::new(None));

        let kill_child = |holder: &Arc<Mutex<Option<(u64, Child)>>>| {
            if let Some((_, mut child)) = holder.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        };

        let publish_voices = |list: Vec<TtsVoice>| {
            *voices_store.lock().unwrap_or_else(|e| e.into_inner()) = list.clone();
            callback(TtsEvent::VoicesChanged(list));
        };

        while let Ok(cmd) = rx.recv() {
            match cmd {
                WorkerCmd::RefreshVoices => {
                    if client.is_none() {
                        client = SsipClient::connect(socket_override.clone(), Arc::clone(&callback));
                    }
                    if let Some(c) = client.as_mut() {
                        let list = c.list_voices();
                        publish_voices(list);
                    } else if espeak_bin.is_some() {
                        publish_voices(vec![TtsVoice {
                            id: "en".to_string(),
                            name: "English (espeak)".to_string(),
                            lang: "en".to_string(),
                            is_default: true,
                        }]);
                    }
                }
                WorkerCmd::Speak {
                    utterance_id,
                    text,
                    voice_id,
                    lang,
                    rate,
                } => {
                    kill_child(&active_child);
                    if client.is_none() {
                        client = SsipClient::connect(socket_override.clone(), Arc::clone(&callback));
                    }
                    if let Some(c) = client.as_mut() {
                        if !c.speak(utterance_id, &text, voice_id.as_deref(), lang.as_deref(), rate) {
                            client = None;
                            callback(TtsEvent::Error {
                                utterance_id,
                                message: "speech-dispatcher connection lost".to_string(),
                            });
                        }
                    } else if let Some(bin) = espeak_bin {
                        let base = (rate.abs() as f32 / 100.0) + 1.0;
                        let mult = if rate < 0 { 1.0 / base } else { base };
                        let wpm = (175.0 * mult).round().clamp(80.0, 400.0) as u32;
                        let mut cmd = Command::new(bin);
                        cmd.arg("-s").arg(wpm.to_string());
                        if let Some(v) = voice_id.as_deref().filter(|v| !v.is_empty() && *v != "automatic") {
                            cmd.arg("-v").arg(v);
                        } else if let Some(l) = lang.as_deref().filter(|l| !l.is_empty()) {
                            cmd.arg("-v").arg(l.split(['-', '_']).next().unwrap_or(l));
                        }
                        cmd.arg(&text)
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null());
                        match cmd.spawn() {
                            Ok(child) => {
                                *active_child.lock().unwrap_or_else(|e| e.into_inner()) = Some((utterance_id, child));
                                callback(TtsEvent::Started { utterance_id });
                                let holder = Arc::clone(&active_child);
                                let cb = Arc::clone(&callback);
                                let _ =
                                    std::thread::Builder::new()
                                        .name("zendia-espeak-wait".into())
                                        .spawn(move || {
                                            loop {
                                                std::thread::sleep(Duration::from_millis(40));
                                                let mut guard = holder.lock().unwrap_or_else(|e| e.into_inner());
                                                match guard.as_mut() {
                                                    Some((id, child)) if *id == utterance_id => {
                                                        if let Ok(Some(_)) = child.try_wait() {
                                                            *guard = None;
                                                            drop(guard);
                                                            cb(TtsEvent::Finished { utterance_id });
                                                            break;
                                                        }
                                                    }
                                                    _ => break,
                                                }
                                            }
                                        });
                            }
                            Err(err) => {
                                callback(TtsEvent::Error {
                                    utterance_id,
                                    message: format!("failed to launch {bin}: {err}"),
                                });
                            }
                        }
                    } else {
                        callback(TtsEvent::Error {
                            utterance_id,
                            message: "No system speech synthesizer available".to_string(),
                        });
                    }
                }
                WorkerCmd::Pause => {
                    if let Some(c) = client.as_mut()
                        && !c.pause()
                    {
                        client = None;
                    }
                }
                WorkerCmd::Resume => {
                    if let Some(c) = client.as_mut()
                        && !c.resume()
                    {
                        client = None;
                    }
                }
                WorkerCmd::Stop => {
                    kill_child(&active_child);
                    if let Some(c) = client.as_mut()
                        && !c.stop()
                    {
                        client = None;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssip_helpers_escape_and_parse_voices() {
        assert_eq!(ssip_escape_text("Hello\nworld"), "Hello world");
        assert_eq!(ssip_escape_text(".leading dot"), "..leading dot");

        let v = parse_ssip_voice_line("249-English (America)\ten-US\tnone").unwrap();
        assert_eq!(v.id, "English (America)");
        assert_eq!(v.lang, "en-US");
        assert_eq!(v.primary_lang(), "en");
        assert_eq!(v.display_label(), "English (America) (en-US)");

        let v2 = parse_ssip_voice_line("249-Arabic\tar\tdefault").unwrap();
        assert_eq!(v2.primary_lang(), "ar");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_ssip_backend_talks_to_local_unix_socket_server() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;
        use std::sync::mpsc;
        use std::time::Duration;

        let sock_path = std::env::temp_dir().join(format!(
            "zendia-ssip-test-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).expect("bind mock ssip");

        let (cmd_tx, cmd_rx) = mpsc::channel::<String>();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept client");
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            let mut next_msg = 10u64;
            let mut reading_data = false;
            let mut spoken = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if reading_data {
                    if trimmed == "." {
                        reading_data = false;
                        next_msg += 1;
                        let id = next_msg;
                        let _ = cmd_tx.send(format!("DATA:{spoken}"));
                        spoken.clear();
                        let _ = write!(stream, "225-{id}\r\n225 OK MESSAGE QUEUED\r\n");
                        let _ = stream.flush();
                        let _ = write!(stream, "701-{id}\r\n701-1\r\n701 BEGIN\r\n");
                        let _ = stream.flush();
                        let _ = write!(stream, "702-{id}\r\n702-1\r\n702 END\r\n");
                        let _ = stream.flush();
                    } else {
                        spoken.push_str(trimmed);
                    }
                    continue;
                }
                let _ = cmd_tx.send(trimmed.to_string());
                if trimmed.starts_with("SET SELF CLIENT_NAME") {
                    let _ = write!(stream, "208 OK CLIENT NAME SET\r\n");
                } else if trimmed.starts_with("SET SELF NOTIFICATION") {
                    let _ = write!(stream, "224 OK NOTIFICATION SET\r\n");
                } else if trimmed == "LIST SYNTHESIS_VOICES" {
                    let _ = write!(
                        stream,
                        "249-English (America)\ten-US\tnone\r\n249-Arabic\tar\tnone\r\n249 OK VOICE LIST SENT\r\n"
                    );
                } else if trimmed.starts_with("SET SELF RATE") {
                    let _ = write!(stream, "203 OK RATE SET\r\n");
                } else if trimmed.starts_with("SET SELF SYNTHESIS_VOICE") {
                    let _ = write!(stream, "209 OK VOICE SET\r\n");
                } else if trimmed == "SPEAK" {
                    reading_data = true;
                    let _ = write!(stream, "230 DATA RECEIVING\r\n");
                } else if trimmed == "CANCEL SELF" {
                    let _ = write!(stream, "212 OK CANCELED\r\n");
                } else if trimmed == "PAUSE SELF" {
                    let _ = write!(stream, "213 OK PAUSED\r\n");
                } else if trimmed == "RESUME SELF" {
                    let _ = write!(stream, "214 OK RESUMED\r\n");
                } else {
                    let _ = write!(stream, "200 OK\r\n");
                }
                let _ = stream.flush();
            }
        });

        let (ev_tx, ev_rx) = mpsc::channel::<TtsEvent>();
        let backend = linux::LinuxSpeechDispatcherBackend::with_socket(
            Some(sock_path.clone()),
            Arc::new(move |ev| {
                let _ = ev_tx.send(ev);
            }),
        );

        // Wait for VoicesChanged from initial RefreshVoices.
        let voices = match ev_rx.recv_timeout(Duration::from_secs(3)).expect("voices event") {
            TtsEvent::VoicesChanged(v) => v,
            other => panic!("expected VoicesChanged, got {other:?}"),
        };
        assert_eq!(voices.len(), 2);
        assert_eq!(voices[0].id, "English (America)");
        assert_eq!(backend.list_voices().len(), 2);

        // Speak one paragraph with explicit voice and speed.
        backend.speak(77, "First spoken paragraph.", Some("English (America)"), Some("en"), 25);
        assert_eq!(
            ev_rx.recv_timeout(Duration::from_secs(3)).expect("started"),
            TtsEvent::Started { utterance_id: 77 }
        );
        assert_eq!(
            ev_rx.recv_timeout(Duration::from_secs(3)).expect("finished"),
            TtsEvent::Finished { utterance_id: 77 }
        );

        let mut seen = Vec::new();
        while let Ok(c) = cmd_rx.try_recv() {
            seen.push(c);
        }
        assert!(seen.iter().any(|c| c == "SET SELF RATE 25"));
        assert!(seen.iter().any(|c| c == "SET SELF SYNTHESIS_VOICE English (America)"));
        assert!(seen.iter().any(|c| c == "DATA:First spoken paragraph."));

        drop(backend);
        let _ = server.join();
        let _ = std::fs::remove_file(&sock_path);
    }
}
