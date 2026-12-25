// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The video panel and the helper programs: resolving an address, the picks and options of one download, starting
//! it (a playlist as one download per ticked entry), and installing, updating or replacing helpers.

use super::StubBackend;
use crate::commands::{Command, CommandError, CommandResult};
use crate::download_prefs;
use crate::downloads::add::StartWhen;
use crate::downloads::video::{VideoPanel, VideoPhase};
use crate::events::Event;
use crate::model::DownloadKind;
use zendia_download_protocol::video::info::VideoInfo;
use zendia_download_protocol::video::job::{HelperState, VideoJob};

/// Failures that usually mean yt-dlp is out of date for the site (MDM's list).
pub(super) fn looks_outdated(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    [
        "unable to extract",
        "sign in to confirm you",
        "http error 403",
        "requested format is not available",
        "n challenge",
        "signature",
    ]
    .iter()
    .any(|k| m.contains(k))
}

/// Whether yt-dlp's failure means the page simply has no video (rather than a video it could not get).
pub(super) fn no_video_here(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("unsupported url") || m.contains("no video formats found") || m.contains("no media found")
}

/// Attaches a `Referer` header if `referer` is an HTTP(S) URL and no `Referer` header is already set.
pub(super) fn with_referer(
    mut options: zendia_download_protocol::video::options::VideoOptions,
    referer: Option<&str>,
) -> zendia_download_protocol::video::options::VideoOptions {
    if let Some(r) = referer.filter(|r| r.starts_with("http://") || r.starts_with("https://"))
        && !options
            .workarounds
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("referer"))
    {
        options.workarounds.headers.push(("Referer".into(), r.to_string()));
    }
    options
}

/// Download address for one entry of a resolved playlist or multi-video post.
fn playlist_entry_url(
    e: &zendia_download_protocol::video::info::Entry,
    info: &VideoInfo,
    panel_url: &str,
    index: usize,
) -> Option<String> {
    if let Some(url) = e.url.clone().filter(|u| u.starts_with("http")) {
        return Some(url);
    }
    // Multi-video X/Twitter posts return entries with `url: null` and shared `webpage_url`; `/video/<1-based>` selects
    // each video cleanly in yt-dlp's Twitter extractor.
    if info
        .extractor_key
        .as_deref()
        .is_some_and(|k| k.eq_ignore_ascii_case("Twitter"))
    {
        let base_raw = e
            .webpage_url
            .as_deref()
            .or(info.webpage_url.as_deref())
            .unwrap_or(panel_url);
        let without_q = base_raw
            .split(['?', '#'])
            .next()
            .unwrap_or(base_raw)
            .trim_end_matches('/');
        let base = if let Some((head, tail)) = without_q.rsplit_once("/video/")
            && tail.chars().all(|c| c.is_ascii_digit())
            && !tail.is_empty()
        {
            head
        } else if let Some((head, tail)) = without_q.rsplit_once("/photo/")
            && tail.chars().all(|c| c.is_ascii_digit())
            && !tail.is_empty()
        {
            head
        } else {
            without_q
        };
        if base.starts_with("http") {
            return Some(format!("{base}/video/{}", index + 1));
        }
    }
    if info.extractor_key.as_deref().is_some_and(|k| k.starts_with("Youtube"))
        && let Some(id) = &e.id
    {
        return Some(format!("https://www.youtube.com/watch?v={id}"));
    }
    e.webpage_url.clone().filter(|u| u.starts_with("http"))
}

impl StubBackend {
    fn publish_video_panel(&self) {
        let panel = self.lock_state().model.video_panel.clone().map(Box::new);
        self.bus.publish(Event::VideoPanelChanged { panel });
    }

    fn change_video_panel(&self, change: impl FnOnce(&mut VideoPanel)) {
        {
            let mut state = self.lock_state();
            if let Some(p) = state.model.video_panel.as_mut() {
                change(p);
            }
        }
        self.publish_video_panel();
    }

    /// The panel's folder follows what is chosen until the person picks one: Galleries for a gallery, the Music
    /// folder for sound, the Video folder otherwise.
    fn follow_folder(&self) {
        let Some(p) = self.lock_state().model.video_panel.clone() else {
            return;
        };
        if p.folder_chosen {
            return;
        }
        let folder = if matches!(p.phase, VideoPhase::Gallery { .. }) {
            self.sorted_folder("galleries")
        } else if p.is_sound() {
            self.sorted_folder("music")
        } else {
            self.sorted_folder("video")
        };
        if folder != p.folder {
            self.change_video_panel(|p| p.folder = folder);
        }
    }

    fn change_helpers(&self, change: impl FnOnce(&mut crate::downloads::video::HelpersView)) {
        let helpers = {
            let mut state = self.lock_state();
            change(&mut state.model.helpers);
            state.model.helpers.clone()
        };
        self.bus.publish(Event::HelpersChanged { helpers });
    }

    /// The page reports the video under the pointer (or none).
    pub fn feed_media_hover(&self, hover: Option<crate::downloads::video::MediaHover>) {
        let hover = {
            let mut state = self.lock_state();
            let hidden = hover.as_ref().is_some_and(|h| {
                let page = state.model.tab(h.tab_id).map(|t| t.url.clone()).unwrap_or_default();
                let key = h.src.clone().unwrap_or_else(|| h.target_url(&page).to_string());
                state
                    .video_button_hidden
                    .iter()
                    .any(|(t, k)| *t == h.tab_id && *k == key)
            });
            let hover = hover.filter(|_| !hidden);
            if state.model.media_hover == hover {
                return;
            }
            state.model.media_hover = hover.clone();
            if hover.is_some() {
                state.last_media_hover = hover.clone();
            }
            hover
        };
        self.button_follows_hover(hover.as_ref());
        self.bus.publish(Event::MediaHoverChanged { hover });
    }

    /// The button over a video: a file it plays goes to the add dialog as it is (no look-up needed, as MDM does);
    /// a stream (or a player that shows no address) goes to yt-dlp by the post's permalink (on feeds) or the page's
    /// address.
    fn video_button_pressed(&self) -> CommandResult {
        let (hover, page) = {
            let state = self.lock_state();
            let Some(h) = state
                .model
                .media_hover
                .clone()
                .or_else(|| state.last_media_hover.clone())
            else {
                return Ok(());
            };
            let page = state.model.tab(h.tab_id).map(|t| t.url.clone()).unwrap_or_default();
            (h, page)
        };
        if hover.protected {
            return Err(CommandError::Failed(
                "This video is copy-protected (DRM); no tool may save it".into(),
            ));
        }
        let target = hover.target_url(&page).to_string();
        match hover.src {
            Some(src) => crate::BrowserCore::invoke(
                self,
                Command::DownloadAddDialogOpen {
                    input: Some(src),
                    mode: Some("single".into()),
                },
            ),
            None => self.button_press_stream(&target, &page, hover.stream_urls, None),
        }
    }

    /// Opens the panel for `url` and asks the server to resolve it.
    pub(super) fn open_video_panel(&self, url: &str) -> CommandResult {
        self.open_video_panel_with(url, false, None, None, Vec::new(), false)
    }

    /// Opens the panel with full context (whether invoked from a video element, enclosing page URL, stream referer,
    /// and detected HLS/DASH playlist fallbacks).
    pub(super) fn open_video_panel_with(
        &self,
        url: &str,
        from_video: bool,
        page_url: Option<String>,
        referer: Option<String>,
        stream_urls: Vec<String>,
        stream_fallback_tried: bool,
    ) -> CommandResult {
        let url = url.trim().to_string();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(CommandError::Failed(
                "A video address starts with http:// or https://".into(),
            ));
        }
        let (request_id, prefs) = {
            let mut state = self.lock_state();
            state.next_add_request_id += 1;
            (state.next_add_request_id, state.model.download_prefs.video.clone())
        };
        let folder = self.sorted_folder("video");
        let options = with_referer(prefs.defaults.clone(), referer.as_deref());
        self.lock_state().model.video_panel = Some(VideoPanel {
            request_id,
            url: url.clone(),
            phase: VideoPhase::Resolving,
            info: None,
            picks: Vec::new(),
            pick: prefs.pick.clone(),
            format: None,
            options: options.clone(),
            folder,
            ticked: Vec::new(),
            gallery_limit: None,
            single: None,
            playlist: None,
            whole_playlist: false,
            playlist_request: None,
            folder_chosen: false,
            from_video,
            page_url,
            referer,
            stream_urls,
            original_url: None,
            stream_fallback_tried,
        });
        self.publish_video_panel();
        // The video the address names comes first; a playlist it also names is offered once listed (below).
        match self.current_download_source() {
            Some(src) => {
                let one = crate::downloads::video::one_video(options);
                if let Err(e) = src.resolve_video(request_id, &url, one, prefs.browser_cookies) {
                    self.feed_video_resolve_failed(request_id, e.to_string());
                }
            }
            None => self.feed_video_resolve_failed(request_id, "The download server is not running".into()),
        }
        Ok(())
    }

    /// Opens the panel directly in its failed state when the background hover look-up already failed for `url`,
    /// avoiding a redundant second yt-dlp wait.
    pub(super) fn open_video_panel_failed(
        &self,
        url: &str,
        message: String,
        from_video: bool,
        page_url: Option<String>,
        stream_urls: Vec<String>,
    ) -> CommandResult {
        let url = url.trim().to_string();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(CommandError::Failed(
                "A video address starts with http:// or https://".into(),
            ));
        }
        let (request_id, prefs) = {
            let mut state = self.lock_state();
            state.next_add_request_id += 1;
            (state.next_add_request_id, state.model.download_prefs.video.clone())
        };
        let folder = self.sorted_folder("video");
        self.lock_state().model.video_panel = Some(VideoPanel {
            request_id,
            url,
            phase: VideoPhase::Failed { message },
            info: None,
            picks: Vec::new(),
            pick: prefs.pick,
            format: None,
            options: prefs.defaults,
            folder,
            ticked: Vec::new(),
            gallery_limit: None,
            single: None,
            playlist: None,
            whole_playlist: false,
            playlist_request: None,
            folder_chosen: false,
            from_video,
            page_url,
            referer: None,
            stream_urls,
            original_url: None,
            stream_fallback_tried: true,
        });
        self.publish_video_panel();
        Ok(())
    }

    pub fn feed_video_resolved(&self, request_id: u64, info: VideoInfo) {
        if self.button_resolved(request_id, &info) {
            return;
        }
        {
            let mut state = self.lock_state();
            if state.video_fallback.as_ref().is_some_and(|f| f.0 == request_id) {
                state.video_fallback = None;
            }
        }
        // The playlist the address also names: offered beside its video when it has more than one entry.
        let is_playlist_answer = self
            .lock_state()
            .model
            .video_panel
            .as_ref()
            .is_some_and(|p| p.playlist_request == Some(request_id));
        if is_playlist_answer {
            self.change_video_panel(|p| {
                p.playlist_request = None;
                if info.is_playlist() && info.entries.len() > 1 {
                    p.playlist = Some(Box::new(info));
                }
            });
            return;
        }
        let mut list_too = None;
        self.change_video_panel(|p| {
            if p.request_id == request_id {
                if !info.is_playlist() && !p.options.general.no_playlist {
                    p.single = Some(Box::new(info.clone()));
                    list_too = Some(p.url.clone());
                }
                p.resolved(info);
            }
        });
        self.follow_folder();
        if let Some(url) = list_too
            && let Some(src) = self.current_download_source()
        {
            let (playlist_request, prefs) = {
                let mut state = self.lock_state();
                state.next_add_request_id += 1;
                (state.next_add_request_id, state.model.download_prefs.video.clone())
            };
            self.change_video_panel(|p| p.playlist_request = Some(playlist_request));
            if src
                .resolve_video(playlist_request, &url, prefs.defaults, prefs.browser_cookies)
                .is_err()
            {
                self.change_video_panel(|p| p.playlist_request = None);
            }
        }
    }

    pub fn feed_video_resolve_failed(&self, request_id: u64, message: String) {
        if self.button_resolve_failed(request_id, message.clone()) {
            return;
        }
        // No playlist behind the video: nothing to offer, nothing to say.
        if self
            .lock_state()
            .model
            .video_panel
            .as_ref()
            .is_some_and(|p| p.playlist_request == Some(request_id))
        {
            self.change_video_panel(|p| p.playlist_request = None);
            return;
        }
        // yt-dlp found no video: gallery-dl may read the address as a gallery of pictures (its own extractors,
        // asked offline). Only when it does not either does the add dialog come back or the panel say why.
        let is_ours = self
            .lock_state()
            .model
            .video_panel
            .as_ref()
            .is_some_and(|p| p.request_id == request_id);
        if is_ours && message.contains("yt-dlp is not installed") && self.auto_install() && self.ensure_helper("yt-dlp")
        {
            self.change_video_panel(|p| {
                p.phase = VideoPhase::Preparing {
                    helper: "yt-dlp".into(),
                }
            });
            return;
        }
        // Like MDM: errors typical of a yt-dlp too old for the site trigger one check for a newer release; once it is
        // installed, the page is looked up again with it.
        if is_ours && self.auto_install() && looks_outdated(&message) {
            let first = self.lock_state().update_retried.insert(request_id);
            if first && let Some(src) = self.current_download_source() {
                self.lock_state().retry_after_update = Some(request_id);
                let _ = src.check_helper_updates();
            }
        }
        if is_ours && no_video_here(&message) {
            // When opened from a video element on a page yt-dlp does not recognize, try the top detected HLS/DASH
            // stream once with the enclosing page as Referer before failing.
            let stream_retry = {
                let state = self.lock_state();
                state.model.video_panel.as_ref().and_then(|p| {
                    if p.stream_fallback_tried {
                        return None;
                    }
                    let next = p
                        .stream_urls
                        .iter()
                        .find(|u| (u.starts_with("http://") || u.starts_with("https://")) && u.as_str() != p.url)?
                        .clone();
                    Some((next, p.page_url.clone().unwrap_or_else(|| p.url.clone())))
                })
            };
            if let Some((stream_url, referer)) = stream_retry
                && let Some(src) = self.current_download_source()
            {
                let (new_id, options, cookies) = {
                    let mut state = self.lock_state();
                    state.next_add_request_id += 1;
                    let new_id = state.next_add_request_id;
                    let cookies = state.model.download_prefs.video.browser_cookies;
                    let opts = if let Some(p) = state.model.video_panel.as_mut() {
                        p.original_url.get_or_insert_with(|| p.url.clone());
                        p.request_id = new_id;
                        p.url = stream_url.clone();
                        p.referer = Some(referer.clone());
                        p.stream_fallback_tried = true;
                        p.options = with_referer(p.options.clone(), Some(&referer));
                        p.options.clone()
                    } else {
                        with_referer(state.model.download_prefs.video.defaults.clone(), Some(&referer))
                    };
                    (new_id, opts, cookies)
                };
                self.publish_video_panel();
                let one = crate::downloads::video::one_video(options);
                if let Err(e) = src.resolve_video(new_id, &stream_url, one, cookies) {
                    self.feed_video_resolve_failed(new_id, e.to_string());
                }
                return;
            }
        }
        // If an automatic stream fallback failed too, restore the original address so the user sees what failed.
        if is_ours {
            let mut restored = false;
            {
                let mut state = self.lock_state();
                if let Some(p) = state.model.video_panel.as_mut()
                    && p.request_id == request_id
                    && let Some(orig) = p.original_url.take()
                {
                    p.url = orig;
                    p.referer = None;
                    restored = true;
                }
            }
            if restored {
                self.publish_video_panel();
            }
        }
        // yt-dlp found no video: gallery-dl may read the address as a gallery of pictures — but never when the user
        // explicitly clicked a <video>/<audio> element (e.g. a video on x.com/home).
        let from_video = self
            .lock_state()
            .model
            .video_panel
            .as_ref()
            .is_some_and(|p| p.request_id == request_id && p.from_video);
        if is_ours
            && !from_video
            && no_video_here(&message)
            && let Some(src) = self.current_download_source()
        {
            let url = self
                .lock_state()
                .model
                .video_panel
                .as_ref()
                .map(|p| p.url.clone())
                .unwrap_or_default();
            self.lock_state().gallery_checks.insert(request_id, message.clone());
            self.change_video_panel(|p| p.phase = VideoPhase::CheckingGallery);
            if src.check_gallery(request_id, &url).is_ok() {
                return;
            }
            self.lock_state().gallery_checks.remove(&request_id);
        }
        self.finish_video_failure(request_id, message);
    }

    /// gallery-dl's answer: a gallery, or the failure yt-dlp gave (the add dialog comes back for a page from it).
    pub fn feed_gallery_checked(&self, request_id: u64, extractor: Option<String>, message: Option<String>) {
        let Some(original) = self.lock_state().gallery_checks.remove(&request_id) else {
            return;
        };
        match extractor {
            Some(extractor) => {
                {
                    let mut state = self.lock_state();
                    if state.video_fallback.as_ref().is_some_and(|f| f.0 == request_id) {
                        state.video_fallback = None;
                    }
                }
                self.change_video_panel(|p| {
                    if p.request_id == request_id {
                        p.phase = VideoPhase::Gallery { extractor };
                    }
                });
                self.follow_folder();
            }
            None if message.as_deref().is_some_and(|m| m.contains("not installed"))
                && self.auto_install()
                && self.ensure_helper("gallery-dl") =>
            {
                // Asked again when gallery-dl is ready.
                self.lock_state().gallery_checks.insert(request_id, original);
                self.change_video_panel(|p| {
                    if p.request_id == request_id {
                        p.phase = VideoPhase::Preparing {
                            helper: "gallery-dl".into(),
                        };
                    }
                });
            }
            None => {
                let missing = message.as_deref().is_some_and(|m| m.contains("not installed"));
                let has_fallback = self
                    .lock_state()
                    .video_fallback
                    .as_ref()
                    .is_some_and(|f| f.0 == request_id);
                let text = if missing && !has_fallback {
                    format!("{original}\nFor galleries of pictures, install gallery-dl.")
                } else {
                    original
                };
                self.finish_video_failure(request_id, text);
            }
        }
    }

    fn finish_video_failure(&self, request_id: u64, message: String) {
        // yt-dlp found no video on a page from the add dialog: the dialog comes back, to save the page as a file.
        let fallback = {
            let mut state = self.lock_state();
            match state.video_fallback.take() {
                Some((id, dialog, probe)) if id == request_id && no_video_here(&message) => {
                    state.model.video_panel = None;
                    state.model.download_add = Some(*dialog);
                    Some(probe)
                }
                Some(other) if other.0 != request_id => {
                    state.video_fallback = Some(other);
                    None
                }
                _ => None,
            }
        };
        if let Some(probe) = fallback {
            self.publish_video_panel();
            let (categories, dialog_id) = {
                let s = self.lock_state();
                (
                    s.model.download_prefs.general.folder_categories(),
                    s.model.download_add.as_ref().map(|d| d.request_id).unwrap_or_default(),
                )
            };
            self.show_add_probe(dialog_id, *probe, &categories, &self.default_dir());
            return;
        }
        self.change_video_panel(|p| {
            if p.request_id == request_id {
                p.phase = VideoPhase::Failed { message };
            }
        });
    }

    /// Starts what the panel shows: the video, or one download per ticked playlist entry.
    fn start_video_panel(&self, later: bool) -> CommandResult {
        let (panel, use_engine, connections) = {
            let state = self.lock_state();
            (
                state
                    .model
                    .video_panel
                    .clone()
                    .ok_or_else(|| CommandError::Failed("No video is open".into()))?,
                state.model.download_prefs.video.use_engine,
                state.model.settings.downloads_default_connections,
            )
        };
        if let VideoPhase::Gallery { .. } = &panel.phase {
            let name = crate::downloads::video::gallery_name(&panel.url);
            let job = zendia_download_protocol::video::job::GalleryJob {
                url: panel.url.clone(),
                folder: panel.folder.clone(),
                name: name.clone(),
                limit: panel.gallery_limit,
                cookies: Vec::new(),
            };
            let json = serde_json::to_string(&job).map_err(|e| CommandError::Failed(e.to_string()))?;
            let start = if later { StartWhen::Later } else { StartWhen::Now };
            self.add_managed_with(
                &panel.url,
                Some(name),
                Some(panel.folder.clone()),
                Some("gallery".into()),
                None,
                &start,
                false,
                move |row| {
                    row.kind = DownloadKind::Gallery;
                    row.video_job = Some(json);
                },
            )?;
            self.lock_state().model.video_panel = None;
            self.publish_video_panel();
            return Ok(());
        }
        let info = panel
            .info
            .clone()
            .ok_or_else(|| CommandError::Failed("The video is not resolved yet".into()))?;
        let (selector, extract_audio) = panel.selection();
        let start = if later { StartWhen::Later } else { StartWhen::Now };
        let mut items: Vec<(String, String, Option<u64>, Option<usize>)> = Vec::new();
        if info.is_playlist() {
            for i in &panel.ticked {
                let Some(e) = info.entries.get(*i) else { continue };
                let Some(url) = playlist_entry_url(e, &info, &panel.url, *i) else {
                    continue;
                };
                let title = e.title.clone().unwrap_or_else(|| format!("Entry {}", i + 1));
                items.push((url, title, None, Some(i + 1)));
            }
            if items.is_empty() {
                return Err(CommandError::Failed("Tick at least one entry".into()));
            }
        } else {
            let estimate = panel.picks.iter().find(|p| p.id == panel.pick).and_then(|p| p.estimate);
            let title = info.title.clone().unwrap_or_else(|| panel.url.clone());
            items.push((panel.url.clone(), title, estimate, None));
        }
        // Rows are added as one batch: the queues are looked at once at the end, not once a row (a playlist of
        // hundreds of entries used to freeze the window for a minute).
        self.lock_state().adding_batch = true;
        let added = self.add_video_rows(
            items,
            &panel,
            &selector,
            &extract_audio,
            use_engine,
            connections,
            &start,
        );
        self.lock_state().adding_batch = false;
        self.run_queues(crate::downloads::current_unix_seconds());
        added?;
        self.lock_state().model.video_panel = None;
        self.publish_video_panel();
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn add_video_rows(
        &self,
        items: Vec<(String, String, Option<u64>, Option<usize>)>,
        panel: &VideoPanel,
        selector: &str,
        extract_audio: &Option<String>,
        use_engine: bool,
        connections: u32,
        start: &StartWhen,
    ) -> CommandResult {
        // Sorted into folders, a playlist gets a folder named after it, its entries numbered in the playlist's order
        // ("001 - Title") unless a file name template was set.
        let sorted = self.lock_state().model.download_prefs.general.sort_into_folders;
        let list = panel.info.as_ref().filter(|i| i.is_playlist());
        let folder = match list {
            Some(info) if sorted => {
                let name = crate::downloads::video::folder_name(info.title.as_deref().unwrap_or("Playlist"));
                std::path::Path::new(&panel.folder)
                    .join(name)
                    .to_string_lossy()
                    .into_owned()
            }
            _ => panel.folder.clone(),
        };
        let width = list.map_or(2, |i| i.entries.len().to_string().len().max(2));
        let category = if panel.is_sound() { "music" } else { "video" };
        for (url, title, estimate, number) in items {
            let mut options = crate::downloads::video::one_video(panel.options.clone());
            if sorted
                && options.filesystem.output.is_none()
                && let Some(n) = number
            {
                options.filesystem.output = Some(format!("{n:0width$} - %(title)s.%(ext)s"));
            }
            let job = VideoJob {
                url: url.clone(),
                selector: selector.to_string(),
                extract_audio: extract_audio.clone(),
                options,
                folder: folder.clone(),
                cookies: Vec::new(),
                use_engine,
                connections,
            };
            let json = serde_json::to_string(&job).map_err(|e| CommandError::Failed(e.to_string()))?;
            self.add_managed_with(
                &url,
                Some(title),
                Some(folder.clone()),
                Some(category.into()),
                None,
                start,
                false,
                move |row| {
                    row.kind = DownloadKind::Video;
                    row.video_job = Some(json);
                    row.total_bytes = estimate.or(row.total_bytes);
                },
            )?;
        }
        Ok(())
    }

    fn own_helpers(&self) -> Vec<(String, String)> {
        self.lock_state()
            .model
            .download_prefs
            .video
            .own
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// What follows each start of the download server: Click'n'Load per Settings, the helpers' state, and an
    /// update check for yt-dlp when Settings ask for one.
    pub fn on_download_server_started(&self) {
        self.apply_click_n_load();
        self.refresh_helpers();
        self.refresh_debrid_accounts();
        if self.lock_state().model.download_prefs.video.check_updates
            && let Some(src) = self.current_download_source()
        {
            let _ = src.check_helper_updates();
        }
    }

    /// Asks the server where the helpers are (at startup and after a change).
    pub fn refresh_helpers(&self) {
        if let Some(src) = self.current_download_source() {
            let _ = src.helpers_status(self.own_helpers());
        }
    }

    pub fn feed_helpers(&self, helpers: Vec<HelperState>) {
        self.change_helpers(|h| {
            let latest: std::collections::BTreeMap<String, String> = h
                .helpers
                .iter()
                .filter_map(|x| x.latest.clone().map(|l| (x.name.clone(), l)))
                .collect();
            h.helpers = helpers;
            for x in &mut h.helpers {
                if x.latest.is_none() {
                    x.latest = latest.get(&x.name).cloned();
                }
            }
        });
        // Video works right away: what it needs is installed by itself, once per session, when it is missing.
        if !self.auto_install() {
            return;
        }
        let missing: Vec<String> = self
            .lock_state()
            .model
            .helpers
            .helpers
            .iter()
            .filter(|x| x.path.is_none() && matches!(x.name.as_str(), "yt-dlp" | "ffmpeg" | "deno"))
            .map(|x| x.name.clone())
            .collect();
        for name in missing {
            let first = self.lock_state().auto_install_tried.insert(name.clone());
            if first {
                self.ensure_helper(&name);
            }
        }
    }

    /// Installs `name` unless it is being installed already; whether an install is under way.
    fn ensure_helper(&self, name: &str) -> bool {
        if self.lock_state().model.helpers.installing.contains_key(name) {
            return true;
        }
        let Some(src) = self.current_download_source() else {
            return false;
        };
        self.change_helpers(|h| {
            h.installing.insert(name.to_string(), (0, None));
            h.notes.remove(name);
        });
        if src.install_helper(name, None).is_err() {
            self.change_helpers(|h| {
                h.installing.remove(name);
            });
            return false;
        }
        true
    }

    fn auto_install(&self) -> bool {
        self.lock_state().model.download_prefs.video.auto_install
    }

    pub fn feed_helper_progress(&self, name: String, done: u64, total: Option<u64>) {
        self.change_helpers(|h| {
            h.installing.insert(name, (done, total));
        });
    }

    pub fn feed_helper_installed(&self, name: String, version: String) {
        self.change_helpers(|h| {
            h.installing.remove(&name);
            h.notes.insert(name.clone(), format!("{version} installed and tested"));
            if let Some(x) = h.helpers.iter_mut().find(|x| x.name == name) {
                x.latest = None;
            }
        });
        self.refresh_helpers();
        // A panel that stopped for want of yt-dlp asks again, keeping its media context.
        let waiting = self
            .lock_state()
            .model
            .video_panel
            .as_ref()
            .and_then(|p| match &p.phase {
                VideoPhase::Failed { message } if name == "yt-dlp" && message.contains("not installed") => Some((
                    p.url.clone(),
                    p.from_video,
                    p.page_url.clone(),
                    p.referer.clone(),
                    p.stream_urls.clone(),
                )),
                VideoPhase::Failed { message } if name == "gallery-dl" && message.contains("install gallery-dl") => {
                    Some((
                        p.url.clone(),
                        p.from_video,
                        p.page_url.clone(),
                        p.referer.clone(),
                        p.stream_urls.clone(),
                    ))
                }
                _ => None,
            });
        if let Some((url, from_video, page_url, referer, stream_urls)) = waiting {
            let _ = self.open_video_panel_with(&url, from_video, page_url, referer, stream_urls, false);
        }
        // A panel waiting for this helper goes on: yt-dlp resolves, gallery-dl is asked about the gallery; a page
        // that failed as if yt-dlp were out of date is looked up again with the new one.
        let retry = if name == "yt-dlp" {
            self.lock_state().retry_after_update.take()
        } else {
            None
        };
        let preparing = self
            .lock_state()
            .model
            .video_panel
            .as_ref()
            .and_then(|p| match &p.phase {
                VideoPhase::Preparing { helper } if *helper == name => Some((
                    p.request_id,
                    p.url.clone(),
                    p.from_video,
                    p.page_url.clone(),
                    p.referer.clone(),
                    p.stream_urls.clone(),
                )),
                VideoPhase::Failed { .. } if retry == Some(p.request_id) => Some((
                    p.request_id,
                    p.url.clone(),
                    p.from_video,
                    p.page_url.clone(),
                    p.referer.clone(),
                    p.stream_urls.clone(),
                )),
                _ => None,
            });
        if let Some((request_id, url, from_video, page_url, referer, stream_urls)) = preparing {
            if name == "gallery-dl" {
                self.change_video_panel(|p| p.phase = VideoPhase::CheckingGallery);
                if let Some(src) = self.current_download_source() {
                    let _ = src.check_gallery(request_id, &url);
                }
            } else {
                let _ = self.open_video_panel_with(&url, from_video, page_url, referer, stream_urls, false);
            }
        }
    }

    pub fn feed_helper_failed(&self, name: String, message: String) {
        self.change_helpers(|h| {
            h.installing.remove(&name);
            h.notes.insert(name.clone(), message.clone());
        });
        self.change_video_panel(|p| {
            if matches!(&p.phase, VideoPhase::Preparing { helper } if *helper == name) {
                p.phase = VideoPhase::Failed {
                    message: format!("{name} could not be installed: {message}"),
                };
            }
        });
    }

    pub fn feed_helper_update(&self, name: String, latest: String) {
        self.change_helpers(|h| {
            if let Some(x) = h.helpers.iter_mut().find(|x| x.name == name) {
                x.latest = Some(latest.clone());
            }
            h.notes.insert(name.clone(), format!("{latest} is available"));
        });
        // Sites change and yt-dlp follows them: its signed updates go in by themselves (the previous version stays,
        // to go back to).
        if self.auto_install()
            && !self.lock_state().model.helpers.installing.contains_key(&name)
            && let Some(src) = self.current_download_source()
        {
            self.change_helpers(|h| {
                h.installing.insert(name.clone(), (0, None));
            });
            let _ = src.install_helper(&name, Some(latest));
        }
    }

    fn save_video_prefs(&self, change: impl FnOnce(&mut crate::downloads::video::VideoPrefs)) -> CommandResult {
        let (all, path) = {
            let mut state = self.lock_state();
            change(&mut state.model.download_prefs.video);
            (state.model.download_prefs.clone(), state.download_prefs_path.clone())
        };
        if let Some(path) = path {
            download_prefs::save_download_prefs(&path, &all)
                .map_err(|e| CommandError::Failed(format!("Could not save the download settings: {e}")))?;
        }
        self.bus.publish(Event::DownloadPrefsChanged { prefs: all });
        Ok(())
    }

    pub(super) fn handle_video_command(&self, command: Command) -> CommandResult {
        let src = || {
            self.current_download_source()
                .ok_or_else(|| CommandError::Failed("The download server is not running".into()))
        };
        match command {
            Command::DownloadVideoOpen { url } => self.open_video_panel(&url),
            Command::DownloadVideoOpenMedia { url, page_url, referer } => {
                let (streams, tried) = {
                    let s = self.lock_state();
                    if referer.is_some() {
                        // Explicit stream pick from the failure UI: keep the existing stream list, don't auto-jump.
                        let existing = s
                            .model
                            .video_panel
                            .as_ref()
                            .map(|p| p.stream_urls.clone())
                            .unwrap_or_default();
                        (existing, true)
                    } else {
                        let streams = s
                            .model
                            .media_hover
                            .as_ref()
                            .or(s.last_media_hover.as_ref())
                            .map(|h| h.stream_urls.clone())
                            .unwrap_or_default();
                        (streams, false)
                    }
                };
                self.open_video_panel_with(&url, true, page_url, referer, streams, tried)
            }
            Command::DownloadVideoPick { pick } => {
                self.change_video_panel(|p| {
                    p.pick = pick;
                    p.format = None;
                });
                self.follow_folder();
                Ok(())
            }
            Command::DownloadVideoFormat { format } => {
                self.change_video_panel(|p| p.format = format);
                self.follow_folder();
                Ok(())
            }
            Command::DownloadVideoSetOptions { options } => {
                let options = *options;
                self.change_video_panel(|p| {
                    p.options = options.options;
                    if let Some(f) = options.folder.filter(|f| !f.trim().is_empty())
                        && f != p.folder
                    {
                        p.folder = f;
                        p.folder_chosen = true;
                    }
                });
                Ok(())
            }
            Command::DownloadVideoToggleEntry { index } => {
                let index = index as usize;
                self.change_video_panel(|p| {
                    if let Some(at) = p.ticked.iter().position(|i| *i == index) {
                        p.ticked.remove(at);
                    } else {
                        p.ticked.push(index);
                        p.ticked.sort_unstable();
                    }
                });
                Ok(())
            }
            Command::DownloadVideoTickAll { on } => {
                self.change_video_panel(|p| {
                    let n = p.info.as_ref().map_or(0, |i| i.entries.len());
                    p.ticked = if on { (0..n).collect() } else { Vec::new() };
                });
                Ok(())
            }
            Command::DownloadVideoWholePlaylist { on } => {
                self.change_video_panel(|p| {
                    let shown = if on { p.playlist.clone() } else { p.single.clone() };
                    if let Some(info) = shown {
                        let (pick, format) = (p.pick.clone(), p.format.clone());
                        p.resolved(*info);
                        p.whole_playlist = on;
                        // The quality chosen stays; a format id is the video's own.
                        if p.picks.iter().any(|x| x.id == pick && x.available) {
                            p.pick = pick;
                        }
                        p.format = if on { None } else { format };
                    }
                });
                self.follow_folder();
                Ok(())
            }
            Command::DownloadVideoStart { later } => self.start_video_panel(later),
            Command::DownloadVideoButton => self.video_button_pressed(),
            Command::DownloadVideoButtonPick { pick } => {
                let hover = {
                    let s = self.lock_state();
                    s.model.media_hover.clone().or_else(|| s.last_media_hover.clone())
                };
                let Some(h) = hover else {
                    return Ok(());
                };
                let page = self
                    .lock_state()
                    .model
                    .tab(h.tab_id)
                    .map(|t| t.url.clone())
                    .unwrap_or_default();
                let target = h.target_url(&page).to_string();
                self.button_press_stream(&target, &page, h.stream_urls, Some(pick))
            }
            Command::DownloadVideoGalleryLimit { limit } => {
                let limit = limit.map(|n| n.min(u32::MAX as u64) as u32).filter(|n| *n > 0);
                self.change_video_panel(|p| p.gallery_limit = limit);
                Ok(())
            }
            Command::DownloadVideoButtonHide => {
                let hover = {
                    let state = self.lock_state();
                    state
                        .model
                        .media_hover
                        .clone()
                        .or_else(|| state.last_media_hover.clone())
                };
                if let Some(h) = hover {
                    let page = self
                        .lock_state()
                        .model
                        .tab(h.tab_id)
                        .map(|t| t.url.clone())
                        .unwrap_or_default();
                    let key = h.src.clone().unwrap_or_else(|| h.target_url(&page).to_string());
                    self.lock_state().video_button_hidden.push((h.tab_id, key));
                    self.feed_media_hover(None);
                }
                Ok(())
            }
            Command::DownloadVideoClose => {
                self.lock_state().model.video_panel = None;
                self.publish_video_panel();
                Ok(())
            }
            Command::DownloadHelpersRefresh => {
                self.refresh_helpers();
                Ok(())
            }
            Command::DownloadHelpersInstall { name, version } => {
                self.change_helpers(|h| {
                    h.installing.insert(name.clone(), (0, None));
                    h.notes.remove(&name);
                });
                src()?.install_helper(&name, version)
            }
            Command::DownloadHelpersRollBack { name } => src()?.roll_back_helper(&name),
            Command::DownloadHelpersCheckUpdates => src()?.check_helper_updates(),
            Command::DownloadHelpersSetOwn { name, path } => {
                self.save_video_prefs(|v| match path {
                    Some(p) => {
                        v.own.insert(name, p);
                    }
                    None => {
                        v.own.remove(&name);
                    }
                })?;
                self.refresh_helpers();
                Ok(())
            }
            Command::DownloadPrefsSetVideo { prefs } => self.save_video_prefs(|v| *v = *prefs),
            other => self.handle_debrid_command(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::with_slashes;
    use super::*;
    use crate::BrowserCore;
    use crate::download_source::DownloadSource;
    use crate::model::Download;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use zendia_download_protocol::DownloadSpec;
    use zendia_download_protocol::video::info::{Entry, Format};
    use zendia_download_protocol::video::options::VideoOptions;

    #[derive(Default)]
    struct Fake {
        resolves: Mutex<Vec<(u64, String, bool)>>,
        /// Full options sent with each look-up (for checking Referer headers on stream fallbacks).
        resolve_options: Mutex<Vec<VideoOptions>>,
        /// Whether each look-up asked for the one video only.
        one_video: Mutex<Vec<bool>>,
        started: Mutex<Vec<Download>>,
        installs: Mutex<Vec<String>>,
        gallery_checks: Mutex<Vec<(u64, String)>>,
    }

    impl DownloadSource for Fake {
        fn default_download_dir(&self) -> PathBuf {
            PathBuf::from("/dl")
        }
        fn start(&self, d: &Download, _: DownloadSpec) -> CommandResult {
            self.started.lock().unwrap().push(d.clone());
            Ok(())
        }
        fn pause(&self, _: &Download) -> CommandResult {
            Ok(())
        }
        fn resume(&self, _: &Download, _: DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn retry(&self, _: &Download, _: DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn cancel(&self, _: &Download) -> CommandResult {
            Ok(())
        }
        fn remove(&self, _: &Download, _: bool) -> CommandResult {
            Ok(())
        }
        fn resolve_video(&self, request_id: u64, url: &str, options: VideoOptions, cookies: bool) -> CommandResult {
            self.one_video.lock().unwrap().push(options.general.no_playlist);
            self.resolve_options.lock().unwrap().push(options);
            self.resolves.lock().unwrap().push((request_id, url.into(), cookies));
            Ok(())
        }
        fn install_helper(&self, name: &str, _: Option<String>) -> CommandResult {
            self.installs.lock().unwrap().push(name.into());
            Ok(())
        }
        fn check_gallery(&self, request_id: u64, url: &str) -> CommandResult {
            self.gallery_checks.lock().unwrap().push((request_id, url.into()));
            Ok(())
        }
    }

    fn core() -> (StubBackend, Arc<Fake>) {
        let core = StubBackend::new();
        let fake = Arc::new(Fake::default());
        core.attach_download_source(fake.clone() as Arc<dyn DownloadSource>);
        (core, fake)
    }

    fn video() -> VideoInfo {
        VideoInfo {
            id: Some("abc".into()),
            title: Some("A talk".into()),
            duration: Some(100.0),
            formats: vec![
                Format {
                    format_id: "137".into(),
                    height: Some(1080),
                    vcodec: Some("avc1".into()),
                    acodec: Some("none".into()),
                    tbr: Some(4000.0),
                    ..Format::default()
                },
                Format {
                    format_id: "140".into(),
                    vcodec: Some("none".into()),
                    acodec: Some("mp4a".into()),
                    abr: Some(128.0),
                    tbr: Some(128.0),
                    ..Format::default()
                },
            ],
            ..VideoInfo::default()
        }
    }

    /// A video address that also names a playlist (a YouTube Mix) shows its video; the playlist is offered beside it
    /// and taken only when asked for. The video's own download never fetches the list.
    #[test]
    fn a_video_inside_a_playlist_shows_the_video_and_offers_the_playlist() {
        let (core, fake) = core();
        let url = "https://www.youtube.com/watch?v=abc&list=RDabc&start_radio=1";
        core.invoke(Command::DownloadVideoOpen { url: url.into() }).unwrap();
        let first = fake.resolves.lock().unwrap()[0].0;
        assert!(fake.one_video.lock().unwrap()[0], "the video comes first");
        core.feed_video_resolved(first, video());
        let panel = core.model().video_panel.unwrap();
        assert!(!panel.info.as_ref().unwrap().is_playlist());
        assert!(panel.playlist.is_none() && panel.playlist_request.is_some());
        let (second, second_url, _) = fake.resolves.lock().unwrap()[1].clone();
        assert_eq!(second_url, url);
        assert!(!fake.one_video.lock().unwrap()[1], "then the list");
        let entries: Vec<Entry> = (0..577)
            .map(|i| Entry {
                id: Some(format!("v{i}")),
                url: Some(format!("https://www.youtube.com/watch?v=v{i}")),
                title: Some(format!("Song {i}")),
                duration: Some(200.0),
                ..Entry::default()
            })
            .collect();
        core.feed_video_resolved(
            second,
            VideoInfo {
                kind: Some("playlist".into()),
                title: Some("Mix".into()),
                entries,
                ..VideoInfo::default()
            },
        );
        let panel = core.model().video_panel.unwrap();
        assert_eq!(panel.playlist.as_ref().unwrap().entries.len(), 577);
        assert!(
            !panel.whole_playlist && !panel.info.as_ref().unwrap().is_playlist(),
            "still the video"
        );

        core.invoke(Command::DownloadVideoWholePlaylist { on: true }).unwrap();
        let panel = core.model().video_panel.unwrap();
        assert!(panel.whole_playlist && panel.info.as_ref().unwrap().is_playlist());
        core.invoke(Command::DownloadVideoTickAll { on: false }).unwrap();
        assert!(core.model().video_panel.unwrap().ticked.is_empty());
        core.invoke(Command::DownloadVideoToggleEntry { index: 3 }).unwrap();
        core.invoke(Command::DownloadVideoWholePlaylist { on: false }).unwrap();
        core.invoke(Command::DownloadVideoStart { later: true }).unwrap();
        let rows: Vec<Download> = core
            .model()
            .downloads
            .into_iter()
            .filter(|d| d.kind == DownloadKind::Video)
            .collect();
        assert_eq!(rows.len(), 1, "only the video");
        let job: VideoJob = serde_json::from_str(rows[0].video_job.as_deref().unwrap()).unwrap();
        assert_eq!(job.url, url);
        assert!(job.options.general.no_playlist, "its download never fetches the list");
    }

    /// No playlist behind a video: the second look-up's failure says nothing.
    #[test]
    fn a_video_with_no_playlist_behind_it_stays_quiet() {
        let (core, fake) = core();
        core.invoke(Command::DownloadVideoOpen {
            url: "https://vimeo.com/1".into(),
        })
        .unwrap();
        let first = fake.resolves.lock().unwrap()[0].0;
        core.feed_video_resolved(first, video());
        let second = fake.resolves.lock().unwrap()[1].0;
        core.feed_video_resolve_failed(second, "ERROR: Unsupported URL".into());
        let panel = core.model().video_panel.unwrap();
        assert!(matches!(panel.phase, VideoPhase::Ready));
        assert!(panel.playlist.is_none() && panel.playlist_request.is_none());
    }

    #[test]
    fn a_video_page_opens_the_panel_and_its_pick_becomes_a_video_row() {
        let (core, fake) = core();
        core.invoke(Command::DownloadVideoOpen {
            url: "https://www.youtube.com/watch?v=abc".into(),
        })
        .unwrap();
        let (req, url, cookies) = fake.resolves.lock().unwrap()[0].clone();
        assert_eq!(url, "https://www.youtube.com/watch?v=abc");
        assert!(cookies);
        assert!(matches!(core.model().video_panel.unwrap().phase, VideoPhase::Resolving));
        core.feed_video_resolved(req, video());
        core.invoke(Command::DownloadVideoPick { pick: "720p".into() }).unwrap();
        core.invoke(Command::DownloadVideoStart { later: false }).unwrap();
        assert!(core.model().video_panel.is_none());
        let row = core
            .model()
            .downloads
            .into_iter()
            .find(|d| d.kind == DownloadKind::Video)
            .unwrap();
        assert_eq!(row.filename, "A talk");
        let job: VideoJob = serde_json::from_str(row.video_job.as_deref().unwrap()).unwrap();
        assert_eq!(job.selector, "bv*[height<=720]+ba/b[height<=720]");
        assert_eq!(fake.started.lock().unwrap().len(), 1, "the main queue starts it");
    }

    #[test]
    fn a_playlist_becomes_one_row_per_ticked_entry() {
        let (core, fake) = core();
        core.invoke(Command::DownloadVideoOpen {
            url: "https://vimeo.com/showcase/1".into(),
        })
        .unwrap();
        let req = fake.resolves.lock().unwrap()[0].0;
        let entry = |n: u32| Entry {
            id: Some(n.to_string()),
            url: Some(format!("https://vimeo.com/{n}")),
            title: Some(format!("Part {n}")),
            duration: None,
            ..Entry::default()
        };
        core.feed_video_resolved(
            req,
            VideoInfo {
                kind: Some("playlist".into()),
                entries: vec![entry(1), entry(2), entry(3)],
                ..VideoInfo::default()
            },
        );
        core.invoke(Command::DownloadVideoToggleEntry { index: 1 }).unwrap();
        core.invoke(Command::DownloadVideoStart { later: true }).unwrap();
        let names: Vec<String> = core
            .model()
            .downloads
            .into_iter()
            .filter(|d| d.kind == DownloadKind::Video)
            .map(|d| d.filename)
            .collect();
        assert_eq!(names, ["Part 1", "Part 3"]);
    }

    /// Sorted into folders (the default): a video goes to Video, a song to Music as M4A, a playlist to a folder of its
    /// own with its entries numbered; a folder the person picks stays.
    #[test]
    fn downloads_are_sorted_into_folders() {
        let (core, fake) = core();
        core.invoke(Command::DownloadVideoOpen {
            url: "https://example.org/talk".into(),
        })
        .unwrap();
        assert_eq!(with_slashes(&core.model().video_panel.unwrap().folder), "/dl/Video");
        let req = fake.resolves.lock().unwrap()[0].0;
        core.feed_video_resolved(req, video());
        assert_eq!(with_slashes(&core.model().video_panel.unwrap().folder), "/dl/Video");
        core.invoke(Command::DownloadVideoPick { pick: "mp3".into() }).unwrap();
        assert_eq!(
            with_slashes(&core.model().video_panel.unwrap().folder),
            "/dl/Music",
            "sound goes to Music"
        );
        core.invoke(Command::DownloadVideoPick { pick: "720p".into() }).unwrap();
        assert_eq!(with_slashes(&core.model().video_panel.unwrap().folder), "/dl/Video");
        core.invoke(Command::DownloadVideoClose).unwrap();

        // A song starts on its sound, in Music.
        core.invoke(Command::DownloadVideoOpen {
            url: "https://example.org/song".into(),
        })
        .unwrap();
        let song = VideoInfo {
            track: Some("Teh Hijau".into()),
            artist: Some("Fourtwnty".into()),
            album: Some("Lelaku".into()),
            ..video()
        };
        let req = fake.resolves.lock().unwrap().last().unwrap().0;
        core.feed_video_resolved(req, song);
        let panel = core.model().video_panel.unwrap();
        assert_eq!(panel.pick, "m4a");
        assert_eq!(with_slashes(&panel.folder), "/dl/Music");
        core.invoke(Command::DownloadVideoStart { later: true }).unwrap();
        let row = core
            .model()
            .downloads
            .into_iter()
            .find(|d| d.url == "https://example.org/song")
            .unwrap();
        assert_eq!(row.category.as_deref(), Some("music"));
        let job: VideoJob = serde_json::from_str(row.video_job.as_deref().unwrap()).unwrap();
        assert_eq!(with_slashes(&job.folder), "/dl/Music");
        assert_eq!(job.extract_audio.as_deref(), Some("m4a"));

        // A playlist: its own folder, numbered.
        core.invoke(Command::DownloadVideoOpen {
            url: "https://example.org/list".into(),
        })
        .unwrap();
        let req = fake.resolves.lock().unwrap().last().unwrap().0;
        let entries: Vec<Entry> = (1..=12)
            .map(|n| Entry {
                id: Some(n.to_string()),
                url: Some(format!("https://example.org/v/{n}")),
                title: Some(format!("Part {n}")),
                duration: None,
                ..Entry::default()
            })
            .collect();
        core.feed_video_resolved(
            req,
            VideoInfo {
                kind: Some("playlist".into()),
                title: Some("Talks: 2026/27".into()),
                entries,
                ..VideoInfo::default()
            },
        );
        core.invoke(Command::DownloadVideoStart { later: true }).unwrap();
        let jobs: Vec<VideoJob> = core
            .model()
            .downloads
            .into_iter()
            .filter(|d| d.url.starts_with("https://example.org/v/"))
            .map(|d| serde_json::from_str(d.video_job.as_deref().unwrap()).unwrap())
            .collect();
        assert_eq!(jobs.len(), 12);
        assert_eq!(with_slashes(&jobs[0].folder), "/dl/Video/Talks- 2026-27");
        assert_eq!(
            jobs[0].options.filesystem.output.as_deref(),
            Some("01 - %(title)s.%(ext)s")
        );
        assert_eq!(
            jobs[11].options.filesystem.output.as_deref(),
            Some("12 - %(title)s.%(ext)s")
        );

        // A folder the person picks stays, whatever is picked after.
        core.invoke(Command::DownloadVideoOpen {
            url: "https://example.org/mine".into(),
        })
        .unwrap();
        let req = fake.resolves.lock().unwrap().last().unwrap().0;
        core.feed_video_resolved(req, video());
        core.invoke(Command::DownloadVideoSetOptions {
            options: Box::new(crate::downloads::video::VideoPanelOptions {
                options: VideoOptions::default(),
                folder: Some("/media/talks".into()),
            }),
        })
        .unwrap();
        core.invoke(Command::DownloadVideoPick { pick: "mp3".into() }).unwrap();
        assert_eq!(core.model().video_panel.unwrap().folder, "/media/talks");
    }

    /// Off: everything to the main folder, a playlist's entries unnumbered.
    #[test]
    fn with_sorting_off_everything_goes_to_the_main_folder() {
        let (core, fake) = core();
        let mut general = core.model().download_prefs.general.clone();
        general.sort_into_folders = false;
        core.invoke(Command::DownloadPrefsSetGeneral {
            general: Box::new(general),
        })
        .unwrap();
        core.invoke(Command::DownloadVideoOpen {
            url: "https://example.org/list".into(),
        })
        .unwrap();
        assert_eq!(core.model().video_panel.unwrap().folder, "/dl");
        let req = fake.resolves.lock().unwrap()[0].0;
        core.feed_video_resolved(
            req,
            VideoInfo {
                kind: Some("playlist".into()),
                title: Some("Talks".into()),
                entries: vec![Entry {
                    id: Some("1".into()),
                    url: Some("https://example.org/v/1".into()),
                    title: Some("One".into()),
                    duration: None,
                    ..Entry::default()
                }],
                ..VideoInfo::default()
            },
        );
        core.invoke(Command::DownloadVideoStart { later: true }).unwrap();
        let row = core
            .model()
            .downloads
            .into_iter()
            .find(|d| d.url == "https://example.org/v/1")
            .unwrap();
        let job: VideoJob = serde_json::from_str(row.video_job.as_deref().unwrap()).unwrap();
        assert_eq!(job.folder, "/dl");
        assert!(job.options.filesystem.output.is_none());
        assert_eq!(core.default_folder(), "/dl", "torrents too");
    }

    #[test]
    fn helper_installs_and_notes() {
        let (core, fake) = core();
        core.invoke(Command::DownloadHelpersInstall {
            name: "yt-dlp".into(),
            version: None,
        })
        .unwrap();
        assert_eq!(fake.installs.lock().unwrap()[0], "yt-dlp");
        assert!(core.model().helpers.installing.contains_key("yt-dlp"));
        core.feed_helper_progress("yt-dlp".into(), 10, Some(100));
        core.feed_helper_installed("yt-dlp".into(), "2026.11.23".into());
        let h = core.model().helpers;
        assert!(h.installing.is_empty());
        assert!(h.notes["yt-dlp"].contains("2026.11.23"));
        core.feed_helper_failed("ffmpeg".into(), "the download does not match its digest".into());
        assert!(core.model().helpers.notes["ffmpeg"].contains("digest"));
    }

    #[test]
    fn a_page_yt_dlp_cannot_read_becomes_a_gallery_when_gallery_dl_can() {
        let (core, fake) = core();
        let url = "https://commons.wikimedia.org/wiki/Category:Featured_pictures_of_birds";
        core.invoke(Command::DownloadVideoOpen { url: url.into() }).unwrap();
        let req = fake.resolves.lock().unwrap()[0].0;
        core.feed_video_resolve_failed(req, format!("ERROR: Unsupported URL: {url}"));
        assert!(matches!(
            core.model().video_panel.unwrap().phase,
            VideoPhase::CheckingGallery
        ));
        assert_eq!(fake.gallery_checks.lock().unwrap()[0], (req, url.to_string()));
        core.feed_gallery_checked(req, Some("wikimediacommons category".into()), None);
        assert!(matches!(
            core.model().video_panel.unwrap().phase,
            VideoPhase::Gallery { .. }
        ));
        core.invoke(Command::DownloadVideoGalleryLimit { limit: Some(25) })
            .unwrap();
        core.invoke(Command::DownloadVideoStart { later: false }).unwrap();
        let row = core
            .model()
            .downloads
            .into_iter()
            .find(|d| d.kind == DownloadKind::Gallery)
            .unwrap();
        assert_eq!(row.filename, "Category - Featured pictures of birds");
        let job: zendia_download_protocol::video::job::GalleryJob =
            serde_json::from_str(row.video_job.as_deref().unwrap()).unwrap();
        assert_eq!(
            (job.limit, with_slashes(&job.folder).as_str()),
            (Some(25), "/dl/Galleries")
        );
    }

    fn stream_hover(core: &StubBackend) -> crate::downloads::video::MediaHover {
        crate::downloads::video::MediaHover {
            tab_id: core.model().active_tab.unwrap(),
            x: 0.1,
            y: 0.1,
            width: 0.5,
            height: 0.4,
            src: None,
            item_url: None,
            stream_urls: Vec::new(),
            is_video: true,
            video_height: None,
            protected: false,
            page_dark: None,
            corner: None,
        }
    }

    #[test]
    fn the_button_names_the_best_quality_and_one_press_downloads_it() {
        let (core, fake) = core();
        core.feed_media_hover(Some(stream_hover(&core)));
        let (req, page, _) = fake.resolves.lock().unwrap()[0].clone();
        assert!(matches!(
            core.model().media_lookup,
            Some(crate::downloads::video::ButtonLookup::Looking { .. })
        ));
        core.feed_video_resolved(req, video());
        let lookup = core.model().media_lookup.unwrap();
        assert_eq!(lookup.best_label().as_deref(), Some("1080p"));
        assert!(core.model().video_panel.is_none(), "the panel stays closed");
        core.invoke(Command::DownloadVideoButton).unwrap();
        let row = core
            .model()
            .downloads
            .into_iter()
            .find(|d| d.kind == DownloadKind::Video)
            .unwrap();
        assert_eq!(row.url, page);
        let job: VideoJob = serde_json::from_str(row.video_job.as_deref().unwrap()).unwrap();
        assert_eq!(job.selector, "bv*+ba/b");
        assert_eq!(core.model().media_feedback.as_deref(), Some("Added · 1080p"));
        // The same page again: no second look-up; leaving clears the feedback.
        core.feed_media_hover(None);
        assert!(core.model().media_feedback.is_none());
        core.feed_media_hover(Some(stream_hover(&core)));
        assert_eq!(fake.resolves.lock().unwrap().len(), 1);
        core.invoke(Command::DownloadVideoButtonPick { pick: "mp3".into() })
            .unwrap();
        assert_eq!(core.model().media_feedback.as_deref(), Some("Added · MP3"));
        core.invoke(Command::DownloadVideoButtonPick { pick: "all".into() })
            .unwrap();
        assert!(
            core.model().video_panel.is_some(),
            "every quality and subtitles: the panel"
        );
    }

    #[test]
    fn a_music_player_showing_album_art_downloads_the_sound() {
        let (core, fake) = core();
        let mut h = stream_hover(&core);
        h.is_video = false;
        core.feed_media_hover(Some(h));
        let req = fake.resolves.lock().unwrap()[0].0;
        core.feed_video_resolved(req, video());
        core.invoke(Command::DownloadVideoButton).unwrap();
        let row = core
            .model()
            .downloads
            .into_iter()
            .find(|d| d.kind == DownloadKind::Video)
            .unwrap();
        let job: VideoJob = serde_json::from_str(row.video_job.as_deref().unwrap()).unwrap();
        assert_eq!(job.selector, "ba/b");
        assert_eq!(core.model().media_feedback.as_deref(), Some("Added · Audio"));
    }

    #[test]
    fn a_press_while_looking_takes_the_best_when_it_is_known() {
        let (core, fake) = core();
        core.feed_media_hover(Some(stream_hover(&core)));
        let req = fake.resolves.lock().unwrap()[0].0;
        core.invoke(Command::DownloadVideoButton).unwrap();
        assert!(core.model().downloads.iter().all(|d| d.kind != DownloadKind::Video));
        core.feed_video_resolved(req, video());
        assert!(core.model().downloads.iter().any(|d| d.kind == DownloadKind::Video));
    }

    #[test]
    fn a_playlist_under_the_button_opens_the_panel() {
        let (core, fake) = core();
        core.feed_media_hover(Some(stream_hover(&core)));
        let req = fake.resolves.lock().unwrap()[0].0;
        core.feed_video_resolved(
            req,
            VideoInfo {
                kind: Some("playlist".into()),
                ..VideoInfo::default()
            },
        );
        core.invoke(Command::DownloadVideoButton).unwrap();
        assert!(core.model().video_panel.is_some());
    }

    #[test]
    fn feed_video_uses_enclosing_post_permalink_independently_per_post() {
        let (core, fake) = core();
        let tab = core.model().active_tab.unwrap();
        core.invoke(Command::NavigationLoadUrl {
            tab_id: Some(tab),
            input: "https://x.com/home".into(),
        })
        .unwrap();

        let mut h1 = stream_hover(&core);
        h1.item_url = Some("https://x.com/alice/status/111".into());
        core.feed_media_hover(Some(h1.clone()));
        let (req1, url1, _) = fake.resolves.lock().unwrap()[0].clone();
        assert_eq!(
            url1, "https://x.com/alice/status/111",
            "resolves post permalink, not x.com/home"
        );
        core.feed_video_resolved(req1, video());
        core.invoke(Command::DownloadVideoButton).unwrap();
        let dl1 = core
            .model()
            .downloads
            .into_iter()
            .find(|d| d.kind == DownloadKind::Video)
            .unwrap();
        assert_eq!(dl1.url, "https://x.com/alice/status/111");

        // Hiding post 1's button does not hide post 2 on the same feed.
        core.invoke(Command::DownloadVideoButtonHide).unwrap();
        assert!(core.model().media_hover.is_none());
        core.feed_media_hover(Some(h1));
        assert!(core.model().media_hover.is_none());

        let mut h2 = stream_hover(&core);
        h2.item_url = Some("https://x.com/bob/status/222".into());
        core.feed_media_hover(Some(h2));
        assert!(core.model().media_hover.is_some());
        let (_, url2, _) = fake.resolves.lock().unwrap()[1].clone();
        assert_eq!(url2, "https://x.com/bob/status/222");
    }

    #[test]
    fn video_button_failure_skips_gallery_dl_and_opens_failed_panel_immediately() {
        let (core, fake) = core();
        let tab = core.model().active_tab.unwrap();
        core.invoke(Command::NavigationLoadUrl {
            tab_id: Some(tab),
            input: "https://x.com/home".into(),
        })
        .unwrap();
        core.feed_media_hover(Some(stream_hover(&core)));
        let (req, url, _) = fake.resolves.lock().unwrap()[0].clone();
        assert_eq!(url, "https://x.com/home");
        core.feed_video_resolve_failed(req, "Unsupported URL: https://x.com/home".into());

        // Clicking the button after a known failure should show Failed immediately (no second wait, no gallery-dl).
        core.invoke(Command::DownloadVideoButton).unwrap();
        assert_eq!(
            fake.resolves.lock().unwrap().len(),
            1,
            "must not re-run yt-dlp on the same failing URL"
        );
        assert!(
            fake.gallery_checks.lock().unwrap().is_empty(),
            "must never hijack a video click into gallery-dl"
        );
        let panel = core.model().video_panel.unwrap();
        assert!(panel.from_video);
        assert_eq!(panel.url, "https://x.com/home");
        assert!(matches!(panel.phase, VideoPhase::Failed { .. }));
    }

    #[test]
    fn button_and_panel_fall_back_to_detected_hls_stream_with_referer() {
        let (core, fake) = core();
        let tab = core.model().active_tab.unwrap();
        core.invoke(Command::NavigationLoadUrl {
            tab_id: Some(tab),
            input: "https://custom.example.org/feed".into(),
        })
        .unwrap();
        let mut h = stream_hover(&core);
        h.stream_urls = vec![
            "https://cdn.example.org/video/master.m3u8".into(),
            "https://cdn.example.org/video/alt.m3u8".into(),
        ];
        core.feed_media_hover(Some(h));
        let (req1, url1, _) = fake.resolves.lock().unwrap()[0].clone();
        assert_eq!(url1, "https://custom.example.org/feed");

        // Primary page URL unsupported -> hover lookup automatically tries top detected .m3u8 with Referer.
        core.feed_video_resolve_failed(req1, "Unsupported URL: https://custom.example.org/feed".into());
        assert_eq!(fake.resolves.lock().unwrap().len(), 2);
        let (req2, url2, _) = fake.resolves.lock().unwrap()[1].clone();
        assert_eq!(url2, "https://cdn.example.org/video/master.m3u8");
        assert!(
            fake.resolve_options.lock().unwrap()[1]
                .workarounds
                .headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("referer") && v == "https://custom.example.org/feed")
        );

        core.feed_video_resolved(req2, video());
        assert_eq!(
            core.model().media_lookup.as_ref().unwrap().best_label().as_deref(),
            Some("1080p")
        );
        core.invoke(Command::DownloadVideoButton).unwrap();
        let row = core
            .model()
            .downloads
            .into_iter()
            .find(|d| d.kind == DownloadKind::Video)
            .unwrap();
        assert_eq!(row.url, "https://cdn.example.org/video/master.m3u8");
        let job: VideoJob = serde_json::from_str(row.video_job.as_deref().unwrap()).unwrap();
        assert!(
            job.options
                .workarounds
                .headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("referer") && v == "https://custom.example.org/feed")
        );

        // Panel media open: if auto stream fallback also fails, restores original URL and never invokes gallery-dl.
        core.invoke(Command::DownloadVideoOpenMedia {
            url: "https://custom.example.org/feed".into(),
            page_url: Some("https://custom.example.org/feed".into()),
            referer: None,
        })
        .unwrap();
        let p_req1 = core.model().video_panel.as_ref().unwrap().request_id;
        core.feed_video_resolve_failed(p_req1, "Unsupported URL: https://custom.example.org/feed".into());
        let p_mid = core.model().video_panel.as_ref().unwrap().clone();
        assert_eq!(p_mid.url, "https://cdn.example.org/video/master.m3u8");
        assert_ne!(p_mid.request_id, p_req1);
        core.feed_video_resolve_failed(p_mid.request_id, "HTTP Error 403".into());
        let p_end = core.model().video_panel.unwrap();
        assert_eq!(
            p_end.url, "https://custom.example.org/feed",
            "restores original URL after fallback fails"
        );
        assert!(matches!(p_end.phase, VideoPhase::Failed { .. }));
        assert!(fake.gallery_checks.lock().unwrap().is_empty());
    }

    #[test]
    fn multi_video_twitter_post_starts_each_video_with_index_path() {
        let (core, fake) = core();
        core.invoke(Command::DownloadVideoOpen {
            url: "https://x.com/alice/status/123456".into(),
        })
        .unwrap();
        let req = fake.resolves.lock().unwrap()[0].0;
        core.feed_video_resolved(
            req,
            VideoInfo {
                kind: Some("playlist".into()),
                extractor_key: Some("Twitter".into()),
                webpage_url: Some("https://x.com/alice/status/123456".into()),
                title: Some("Two clips".into()),
                entries: vec![
                    Entry {
                        id: Some("9001".into()),
                        url: None,
                        webpage_url: Some("https://x.com/alice/status/123456".into()),
                        title: Some("Two clips #1".into()),
                        duration: Some(12.0),
                    },
                    Entry {
                        id: Some("9002".into()),
                        url: None,
                        webpage_url: Some("https://x.com/alice/status/123456".into()),
                        title: Some("Two clips #2".into()),
                        duration: Some(18.0),
                    },
                ],
                ..VideoInfo::default()
            },
        );
        core.invoke(Command::DownloadVideoStart { later: true }).unwrap();
        let urls: Vec<String> = core
            .model()
            .downloads
            .into_iter()
            .filter(|d| d.kind == DownloadKind::Video)
            .map(|d| d.url)
            .collect();
        assert!(urls.contains(&"https://x.com/alice/status/123456/video/1".to_string()));
        assert!(urls.contains(&"https://x.com/alice/status/123456/video/2".to_string()));
    }

    #[test]
    fn gallery_dl_installs_by_itself_and_the_gallery_is_asked_again() {
        let (core, fake) = core();
        core.invoke(Command::DownloadVideoOpen {
            url: "https://example.org/album/1".into(),
        })
        .unwrap();
        let req = fake.resolves.lock().unwrap()[0].0;
        core.feed_video_resolve_failed(req, "ERROR: Unsupported URL: https://example.org/album/1".into());
        core.feed_gallery_checked(req, None, Some("gallery-dl is not installed".into()));
        assert!(
            matches!(core.model().video_panel.unwrap().phase, VideoPhase::Preparing { ref helper } if helper == "gallery-dl")
        );
        assert_eq!(fake.installs.lock().unwrap().as_slice(), ["gallery-dl"]);
        core.feed_helper_installed("gallery-dl".into(), "2026.12.03".into());
        assert!(matches!(
            core.model().video_panel.unwrap().phase,
            VideoPhase::CheckingGallery
        ));
        assert_eq!(fake.gallery_checks.lock().unwrap().len(), 2, "asked again");
        core.feed_gallery_checked(req, Some("imgur album".into()), None);
        assert!(matches!(
            core.model().video_panel.unwrap().phase,
            VideoPhase::Gallery { .. }
        ));
    }

    #[test]
    fn missing_helpers_install_by_themselves_and_the_panel_waits_for_yt_dlp() {
        let (core, fake) = core();
        let h = |name: &str, path: Option<&str>| HelperState {
            name: name.into(),
            path: path.map(str::to_string),
            source: path.map(|_| "system".to_string()),
            version: None,
            pinned: None,
            latest: None,
            previous: None,
        };
        core.feed_helpers(vec![
            h("yt-dlp", None),
            h("ffmpeg", Some("/usr/bin/ffmpeg")),
            h("gallery-dl", None),
            h("7-zip", None),
            h("deno", None),
        ]);
        assert_eq!(
            fake.installs.lock().unwrap().as_slice(),
            ["yt-dlp", "deno"],
            "gallery-dl waits for a gallery"
        );
        // Reported again (a restart of the server): not installed twice in a session.
        core.feed_helpers(vec![h("yt-dlp", None)]);
        assert_eq!(fake.installs.lock().unwrap().len(), 2);
        // The panel opened before yt-dlp is in: it waits, then looks the page up.
        core.invoke(Command::DownloadVideoOpen {
            url: "https://vimeo.com/1".into(),
        })
        .unwrap();
        let req = fake.resolves.lock().unwrap()[0].0;
        core.feed_video_resolve_failed(req, "yt-dlp is not installed".into());
        assert!(
            matches!(core.model().video_panel.unwrap().phase, VideoPhase::Preparing { ref helper } if helper == "yt-dlp")
        );
        assert_eq!(fake.installs.lock().unwrap().len(), 2, "already being installed");
        core.feed_helper_installed("yt-dlp".into(), "2026.11.23".into());
        assert_eq!(fake.resolves.lock().unwrap().len(), 2, "looked up again");
    }

    #[test]
    fn with_the_switch_off_the_panel_offers_the_install() {
        let (core, fake) = core();
        core.invoke(Command::DownloadPrefsSetVideo {
            prefs: Box::new(crate::downloads::video::VideoPrefs {
                auto_install: false,
                ..Default::default()
            }),
        })
        .unwrap();
        core.invoke(Command::DownloadVideoOpen {
            url: "https://vimeo.com/1".into(),
        })
        .unwrap();
        let req = fake.resolves.lock().unwrap()[0].0;
        core.feed_video_resolve_failed(req, "yt-dlp is not installed".into());
        assert!(matches!(
            core.model().video_panel.unwrap().phase,
            VideoPhase::Failed { .. }
        ));
        assert!(fake.installs.lock().unwrap().is_empty());
    }
}

#[cfg(test)]
mod install_tests {
    use crate::BrowserCore;
    use crate::commands::Command;
    use crate::downloads::video::VideoPhase;

    #[test]
    fn installing_yt_dlp_resolves_the_waiting_panel_again() {
        let core = super::StubBackend::new();
        core.invoke(Command::DownloadVideoOpen {
            url: "https://vimeo.com/1".into(),
        })
        .unwrap();
        // No server: the panel fails; say it failed for want of yt-dlp.
        let req = core.model().video_panel.unwrap().request_id;
        core.feed_video_resolve_failed(req, "yt-dlp is not installed".into());
        core.feed_helper_installed("yt-dlp".into(), "2026.11.23".into());
        let panel = core.model().video_panel.unwrap();
        assert!(panel.request_id > req, "asked again");
        assert!(!matches!(panel.phase, VideoPhase::Failed { ref message } if message.contains("not installed")));
    }
}

#[cfg(test)]
mod page_tests {
    use crate::BrowserCore;
    use crate::commands::Command;
    use crate::downloads::add::{AddPhase, ProbeInfo};

    fn page_probe(url: &str) -> ProbeInfo {
        ProbeInfo {
            final_url: url.into(),
            filename: "a-story.html".into(),
            mime_type: Some("text/html; charset=utf-8".into()),
            ..ProbeInfo::default()
        }
    }

    #[test]
    fn a_web_page_goes_to_yt_dlp_and_comes_back_when_it_has_no_video() {
        let core = super::StubBackend::new();
        core.invoke(Command::DownloadAddDialogOpen {
            input: None,
            mode: Some("single".into()),
        })
        .unwrap();
        let url = "https://news.example.org/2026/12/a-story";
        core.invoke(Command::DownloadAddDialogProbe { input: url.into() })
            .unwrap();
        let req = {
            let mut st = core.lock_state();
            let d = st.model.download_add.as_mut().unwrap();
            d.phase = AddPhase::Probing;
            d.request_id
        };
        core.feed_add_probe(req, page_probe(url));
        let m = core.model();
        assert!(m.download_add.is_none(), "handed to yt-dlp");
        let panel_req = m.video_panel.unwrap().request_id;
        core.feed_video_resolve_failed(
            panel_req,
            "ERROR: Unsupported URL: https://news.example.org/2026/12/a-story".into(),
        );
        let m = core.model();
        assert!(m.video_panel.is_none());
        let dialog = m.download_add.unwrap();
        assert!(matches!(dialog.phase, AddPhase::Info { ref probe } if probe.filename == "a-story.html"));
    }

    #[test]
    fn a_file_stays_in_the_add_dialog() {
        let core = super::StubBackend::new();
        core.invoke(Command::DownloadAddDialogOpen {
            input: None,
            mode: Some("single".into()),
        })
        .unwrap();
        core.invoke(Command::DownloadAddDialogProbe {
            input: "https://example.org/a.zip".into(),
        })
        .unwrap();
        let req = {
            let mut st = core.lock_state();
            let d = st.model.download_add.as_mut().unwrap();
            d.phase = AddPhase::Probing;
            d.request_id
        };
        core.feed_add_probe(
            req,
            ProbeInfo {
                final_url: "https://example.org/a.zip".into(),
                filename: "a.zip".into(),
                mime_type: Some("application/zip".into()),
                ..ProbeInfo::default()
            },
        );
        assert!(core.model().video_panel.is_none());
        assert!(matches!(
            core.model().download_add.unwrap().phase,
            AddPhase::Info { .. }
        ));
    }
}

#[cfg(test)]
mod button_tests {
    use crate::BrowserCore;
    use crate::commands::Command;
    use crate::downloads::video::MediaHover;
    use crate::model::TabId;

    fn hover(tab: TabId, src: Option<&str>) -> MediaHover {
        MediaHover {
            tab_id: tab,
            x: 0.1,
            y: 0.2,
            width: 0.5,
            height: 0.4,
            src: src.map(str::to_string),
            item_url: None,
            stream_urls: Vec::new(),
            is_video: true,
            video_height: Some(720),
            protected: false,
            page_dark: None,
            corner: None,
        }
    }

    #[test]
    fn the_button_takes_the_file_or_hands_the_page_to_yt_dlp() {
        let core = super::StubBackend::new();
        let tab = core.model().active_tab.unwrap();
        // A plain file: no look-up, the add dialog takes it.
        core.feed_media_hover(Some(hover(tab, Some("https://cdn.example.org/clip.mp4"))));
        assert_eq!(
            core.model().media_hover.as_ref().unwrap().label(),
            "Download video · 720p"
        );
        core.invoke(Command::DownloadVideoButton).unwrap();
        assert_eq!(
            core.model().download_add.unwrap().input,
            "https://cdn.example.org/clip.mp4"
        );
        core.invoke(Command::DownloadAddDialogClose).unwrap();
        // A stream (blob: player): the page goes to yt-dlp, also when pressed after the page reported the pointer
        // gone (it is on the button, outside the video).
        core.feed_media_hover(Some(hover(tab, None)));
        core.feed_media_hover(None);
        core.invoke(Command::DownloadVideoButton).unwrap();
        let page = core.model().tab(tab).unwrap().url.clone();
        assert_eq!(core.model().video_panel.unwrap().url, page);
        // Copy-protected: says so.
        let mut drm = hover(tab, None);
        drm.protected = true;
        core.feed_media_hover(Some(drm));
        assert!(core.model().media_hover.unwrap().label().contains("can't be saved"));
        assert!(core.invoke(Command::DownloadVideoButton).is_err());
    }

    #[test]
    fn a_hidden_button_stays_hidden_on_that_video() {
        let core = super::StubBackend::new();
        let tab = core.model().active_tab.unwrap();
        core.feed_media_hover(Some(hover(tab, Some("https://cdn.example.org/a.mp4"))));
        core.invoke(Command::DownloadVideoButtonHide).unwrap();
        assert!(core.model().media_hover.is_none());
        core.feed_media_hover(Some(hover(tab, Some("https://cdn.example.org/a.mp4"))));
        assert!(core.model().media_hover.is_none());
        core.feed_media_hover(Some(hover(tab, Some("https://cdn.example.org/b.mp4"))));
        assert!(core.model().media_hover.is_some(), "another video keeps its button");
    }
}

#[cfg(test)]
mod qa_tests {
    use crate::BrowserCore;
    use crate::commands::Command;
    use zendia_download_protocol::video::info::{Entry, VideoInfo};

    /// QA: a playlist of 10,000 entries resolves, ticks and starts in reasonable time, without stalling the core.
    #[test]
    fn a_playlist_of_ten_thousand_entries() {
        let core = super::StubBackend::new();
        core.invoke(Command::DownloadVideoOpen {
            url: "https://example.org/list".into(),
        })
        .unwrap();
        let req = core.model().video_panel.map(|p| p.request_id).unwrap();
        let entries: Vec<Entry> = (0..10_000)
            .map(|i| Entry {
                id: Some(i.to_string()),
                url: Some(format!("https://example.org/v/{i}")),
                title: Some(format!("Entry {i}")),
                duration: Some(60.0),
                ..Entry::default()
            })
            .collect();
        let started = std::time::Instant::now();
        core.feed_video_resolved(
            req,
            VideoInfo {
                kind: Some("playlist".into()),
                entries,
                ..VideoInfo::default()
            },
        );
        assert_eq!(core.model().video_panel.unwrap().ticked.len(), 10_000);
        core.invoke(Command::DownloadVideoToggleEntry { index: 5 }).unwrap();
        core.invoke(Command::DownloadVideoStart { later: true }).unwrap();
        let rows = core
            .model()
            .downloads
            .iter()
            .filter(|d| d.url.starts_with("https://example.org/v/"))
            .count();
        assert_eq!(rows, 9_999);
        let took = started.elapsed();
        eprintln!("10,000-entry playlist: {took:?}");
        // Was 58 s in release before rows were added as a batch; now ~3 s in a debug build.
        assert!(took < std::time::Duration::from_secs(15), "took {took:?}");
    }
}
