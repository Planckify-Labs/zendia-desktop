// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Downloads reached from outside the window: the command line's hand-over, the agents' tools and the aria2 RPC all
//! add, list and control downloads through these few calls, which go through the same commands as the UI.

use super::StubBackend;
use crate::BrowserCore;
use crate::commands::{Command, CommandError, CommandResult};
use crate::downloads::add::StartWhen;
use crate::model::{Download, DownloadId, DownloadStatus};
use serde_json::{Value, json};

/// A download's state as words outside the window use them.
pub fn status_word(status: &DownloadStatus) -> &'static str {
    match status {
        DownloadStatus::Queued => "queued",
        DownloadStatus::Probing | DownloadStatus::InProgress | DownloadStatus::Verifying => "active",
        DownloadStatus::Completed => "complete",
        DownloadStatus::Paused => "paused",
        DownloadStatus::WaitingToRetry { .. } => "waiting",
        DownloadStatus::Failed { .. } | DownloadStatus::Damaged { .. } => "error",
        DownloadStatus::Cancelled => "removed",
    }
}

/// A download as JSON for the outside (no secrets, no cookies).
pub fn download_json(d: &Download) -> Value {
    let error = match &d.status {
        DownloadStatus::Failed { reason } | DownloadStatus::Damaged { reason } => Some(reason.clone()),
        _ => None,
    };
    json!({
        "id": d.id.0,
        "name": d.filename,
        "url": d.url,
        "status": status_word(&d.status),
        "total_bytes": d.total_bytes,
        "done_bytes": d.bytes_received,
        "speed": d.speed_bytes_per_sec.unwrap_or(0),
        "folder": d.target_folder,
        "path": d.target_path,
        "error": error,
    })
}

/// Validates a single download file name supplied by an external caller (RPC, CLI, or automation), rejecting
/// path separators, `..` traversal, drive/stream colons, control characters, and Windows trailing dots/spaces.
pub fn validate_external_filename(raw: &str) -> Result<String, CommandError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || trimmed.chars().any(char::is_control)
        || trimmed.ends_with('.')
        || trimmed.ends_with(' ')
    {
        return Err(CommandError::Failed(format!("Unsafe download file name: {raw}")));
    }
    Ok(trimmed.to_string())
}

/// Validates an explicit download folder supplied by an external caller, rejecting control characters and `..`
/// parent-directory traversal segments.
pub fn validate_external_folder(raw: &str) -> Result<String, CommandError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(CommandError::Failed("Invalid download folder".into()));
    }
    if std::path::Path::new(trimmed)
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(CommandError::Failed(
            "Download folder must not contain '..' traversal segments".into(),
        ));
    }
    Ok(trimmed.to_string())
}

impl StubBackend {
    /// Adds a download from outside: a link (or a magnet, which opens the torrent dialog, or goes to a debrid account
    /// when Settings say so); its id, or none when it became a dialog.
    pub fn add_from_outside(
        &self,
        url: &str,
        folder: Option<String>,
        filename: Option<String>,
        start: StartWhen,
    ) -> Result<Option<DownloadId>, CommandError> {
        let url = url.trim();
        if url.is_empty() {
            return Err(CommandError::Failed("No address".into()));
        }
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("ftp://")
            || lower.starts_with("ftps://")
            || lower.starts_with("magnet:"))
        {
            return Err(CommandError::Failed(format!("Not an address Zendia downloads: {url}")));
        }
        let clean_filename = match filename.filter(|f| !f.trim().is_empty()) {
            Some(f) => Some(validate_external_filename(&f)?),
            None => None,
        };
        let clean_folder = match folder.filter(|f| !f.trim().is_empty()) {
            Some(f) => Some(validate_external_folder(&f)?),
            None => None,
        };
        let id = self.add_managed_with(url, clean_filename, clean_folder, None, None, &start, false, |_| {})?;
        Ok((id.0 != 0).then_some(id))
    }

    /// The downloads, newest first.
    pub fn downloads_for_outside(&self) -> Vec<Value> {
        let mut rows = self.lock_state().model.downloads.clone();
        rows.retain(|d| !d.is_private && !d.simulated);
        rows.sort_by_key(|d| std::cmp::Reverse(d.id.0));
        rows.iter().map(download_json).collect()
    }

    /// Pauses, resumes, cancels, retries or removes a download.
    pub fn control_from_outside(&self, id: u64, action: &str) -> CommandResult {
        let download_id = DownloadId(id);
        if !self
            .lock_state()
            .model
            .downloads
            .iter()
            .any(|d| d.id == download_id && !d.is_private)
        {
            return Err(CommandError::Failed(format!("There is no download {id}")));
        }
        let command = match action {
            "pause" => Command::DownloadPause { download_id },
            "resume" | "unpause" => Command::DownloadResume { download_id },
            "cancel" => Command::DownloadCancel { download_id },
            "retry" => Command::DownloadRetry { download_id },
            "remove" => Command::DownloadRemove { download_id },
            other => {
                return Err(CommandError::Failed(format!(
                    "Unknown action `{other}` (pause, resume, cancel, retry, remove)"
                )));
            }
        };
        self.invoke(command)
    }
}

/// The command line's hand-over to a running Zendia: `zendia --download <url>` becomes this address, which the
/// running browser receives as one of its URLs (through Ladybird's own single-instance hand-over, which passes on
/// only addresses it can open) and turns into a download instead of a tab. `.invalid` never resolves (RFC 2606), so
/// nothing else could reach a server with it.
pub const HANDOVER_SCHEME: &str = "https://zendia.invalid/download?";

/// `https://zendia.invalid/download?url=…&folder=…&queue=…&later=1`.
pub fn handover_address(url: &str, folder: Option<&str>, queue: Option<&str>, later: bool) -> String {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    q.append_pair("url", url);
    if let Some(f) = folder {
        q.append_pair("folder", f);
    }
    if let Some(qu) = queue {
        q.append_pair("queue", qu);
    }
    if later {
        q.append_pair("later", "1");
    }
    format!("{HANDOVER_SCHEME}{}", q.finish())
}

/// The download a hand-over address asks for: its link, folder and when to start.
pub fn parse_handover(address: &str) -> Option<(String, Option<String>, StartWhen)> {
    let query = address.strip_prefix(HANDOVER_SCHEME)?;
    let mut url = None;
    let mut folder = None;
    let mut start = StartWhen::Now;
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        match k.as_ref() {
            "url" => url = Some(v.into_owned()),
            "folder" => folder = Some(v.into_owned()),
            "queue" => start = StartWhen::Queue { id: v.into_owned() },
            "later" if v == "1" => start = StartWhen::Later,
            _ => {}
        }
    }
    Some((url?, folder, start))
}

/// Asks the browser it's handed to for its window, which comes forward instead of opening a tab. Like the hand-over of
/// a download, it goes through Ladybird's own, which passes on only addresses.
const SHOW_ADDRESS: &str = "https://zendia.invalid/show";

/// The address that has a running Zendia bring its window forward, with the token that Wayland wants for that.
pub fn show_address(token: Option<&str>) -> String {
    match token {
        Some(token) => {
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.append_pair("token", token);
            format!("{SHOW_ADDRESS}?{}", query.finish())
        }
        None => SHOW_ADDRESS.to_string(),
    }
}

/// Whether `address` asks for the window, and the token that came with it.
pub fn parse_show(address: &str) -> Option<Option<String>> {
    let rest = address.strip_prefix(SHOW_ADDRESS)?;
    match rest.strip_prefix('?') {
        Some(query) => Some(
            url::form_urlencoded::parse(query.as_bytes())
                .find(|(key, _)| key == "token")
                .map(|(_, token)| token.into_owned()),
        ),
        None => rest.is_empty().then_some(None),
    }
}

impl StubBackend {
    /// The aria2 RPC's secret token, from the keychain; made (random) when there is none or `fresh` asks for a new
    /// one.
    pub fn aria2_secret(&self, fresh: bool) -> Option<String> {
        let store = self.secrets()?;
        if !fresh
            && let Some(s) = store
                .get(crate::download_prefs::ARIA2_SECRET_KEY)
                .filter(|s| !s.is_empty())
        {
            return Some(s);
        }
        let mut bytes = [0u8; 18];
        use ring::rand::{SecureRandom, SystemRandom};
        SystemRandom::new().fill(&mut bytes).ok()?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        store
            .set(
                crate::download_prefs::ARIA2_SECRET_KEY,
                "Zendia: aria2 RPC secret",
                &token,
            )
            .ok()?;
        Some(token)
    }

    /// The aria2 RPC's state, for Settings.
    pub fn set_aria2_state(&self, state: Option<(u16, String)>) {
        if self.lock_state().model.aria2 == state {
            return;
        }
        self.lock_state().model.aria2 = state.clone();
        self.bus.publish(crate::events::Event::Aria2Changed { state });
    }

    pub(super) fn save_outside(&self, change: impl FnOnce(&mut crate::download_prefs::OutsidePrefs)) -> CommandResult {
        let (all, path) = {
            let mut state = self.lock_state();
            change(&mut state.model.download_prefs.outside);
            (state.model.download_prefs.clone(), state.download_prefs_path.clone())
        };
        if let Some(path) = path {
            crate::download_prefs::save_download_prefs(&path, &all)
                .map_err(|e| CommandError::Failed(format!("Could not save the download settings: {e}")))?;
        }
        self.bus
            .publish(crate::events::Event::DownloadPrefsChanged { prefs: all });
        Ok(())
    }

    /// A URL handed to the browser: a download hand-over becomes a download; whether it was one.
    pub fn take_handover(&self, address: &str) -> bool {
        let Some((url, folder, start)) = parse_handover(address) else {
            return false;
        };
        if let Err(e) = self.add_from_outside(&url, folder, None, start) {
            self.show_toast(format!("Could not add the download: {e}"), None, None);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_lines_hand_over_round_trips() {
        let a = handover_address(
            "https://example.org/a b.zip?x=1&y=2",
            Some("/home/me/Down loads"),
            None,
            true,
        );
        assert!(a.starts_with("https://zendia.invalid/download?url=https%3A%2F%2F"));
        let (url, folder, start) = parse_handover(&a).unwrap();
        assert_eq!(url, "https://example.org/a b.zip?x=1&y=2");
        assert_eq!(folder.as_deref(), Some("/home/me/Down loads"));
        assert_eq!(start, StartWhen::Later);
        assert!(parse_handover("https://example.org/").is_none());
    }

    #[test]
    fn asking_for_the_window_round_trips_and_is_no_download() {
        let with_token = show_address(Some("kwin-1 & 2"));
        assert_eq!(parse_show(&with_token), Some(Some("kwin-1 & 2".to_string())));
        assert_eq!(parse_show(&show_address(None)), Some(None));
        assert_eq!(parse_show("https://zendia.invalid/shower"), None);
        assert_eq!(parse_show("https://example.org/show"), None);
        assert_eq!(parse_handover(&with_token), None);
    }

    struct Server;
    impl crate::download_source::DownloadSource for Server {
        fn default_download_dir(&self) -> std::path::PathBuf {
            "/dl".into()
        }
        fn start(&self, _: &Download, _: zendia_download_protocol::DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn pause(&self, _: &Download) -> CommandResult {
            Ok(())
        }
        fn resume(&self, _: &Download, _: zendia_download_protocol::DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn retry(&self, _: &Download, _: zendia_download_protocol::DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn cancel(&self, _: &Download) -> CommandResult {
            Ok(())
        }
        fn remove(&self, _: &Download, _: bool) -> CommandResult {
            Ok(())
        }
    }

    #[test]
    fn outside_calls_add_list_and_control() {
        let core = StubBackend::new();
        core.attach_download_source(std::sync::Arc::new(Server));
        assert!(
            core.add_from_outside("javascript:alert(1)", None, None, StartWhen::Now)
                .is_err()
        );
        assert!(
            core.add_from_outside("file:///etc/passwd", None, None, StartWhen::Now)
                .is_err()
        );
        assert!(core.take_handover(&handover_address("https://example.org/a.zip", None, None, false)));
        let list = core.downloads_for_outside();
        let mine = list
            .iter()
            .find(|d| d["url"] == "https://example.org/a.zip")
            .expect("added");
        let id = mine["id"].as_u64().unwrap();
        assert!(core.control_from_outside(id, "explode").is_err());
        assert!(core.control_from_outside(id + 99, "pause").is_err());
        core.control_from_outside(id, "remove").unwrap();
        assert!(!core.downloads_for_outside().iter().any(|d| d["id"] == id));
    }

    #[test]
    fn outside_downloads_reject_path_traversal_and_generate_cross_platform_aria2_secret() {
        let core = StubBackend::new();
        core.attach_download_source(std::sync::Arc::new(Server));

        for bad_name in [
            "../authorized_keys",
            "../../evil.sh",
            "/etc/passwd",
            "sub/file.bin",
            "C:\\Windows\\evil.exe",
            "payload.exe:Zone.Identifier",
            "bad\0name.bin",
            "trailing.",
        ] {
            assert!(
                core.add_from_outside(
                    "https://example.org/file.bin",
                    None,
                    Some(bad_name.to_string()),
                    StartWhen::Now
                )
                .is_err(),
                "traversal filename {bad_name:?} must be rejected"
            );
        }

        for bad_folder in ["../outside", "/dl/../../etc", "bad\0dir"] {
            assert!(
                core.add_from_outside(
                    "https://example.org/file.bin",
                    Some(bad_folder.to_string()),
                    None,
                    StartWhen::Now
                )
                .is_err(),
                "traversal folder {bad_folder:?} must be rejected"
            );
        }

        let secret_path = std::env::temp_dir().join(format!("zendia-aria2-secret-test-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&secret_path);
        core.set_secret_store(std::sync::Arc::new(crate::secrets::FileSecretStore::new(
            secret_path.clone(),
        )));
        let s1 = core.aria2_secret(false).expect("secret generated");
        let s2 = core.aria2_secret(true).expect("fresh secret generated");
        let _ = std::fs::remove_file(&secret_path);
        assert_eq!(s1.len(), 36);
        assert_eq!(s2.len(), 36);
        assert_ne!(s1, s2);
    }
}
