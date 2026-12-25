// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The download button over videos, as MDM's docs describe its behaviour: the page is looked up as the button
//! appears, the button names the best quality, a press downloads it at once (a press while looking takes it as soon as
//! it is known), its menu offers each quality and the full panel, and it says what it did. A video that plays a file
//! needs no look-up; a playlist, or a page yt-dlp cannot read, opens the panel, which says why.

use super::StubBackend;
use crate::commands::{CommandError, CommandResult};
use crate::downloads::add::StartWhen;
use crate::downloads::video::ButtonLookup;
use crate::events::Event;
use crate::model::DownloadKind;
use zendia_download_protocol::video::choices::{Pick, picks};
use zendia_download_protocol::video::info::VideoInfo;
use zendia_download_protocol::video::job::VideoJob;

/// Upper bound for per-post hover lookup caches so scrolling long video feeds never leaks unbounded memory.
const MAX_BUTTON_CACHE_ENTRIES: usize = 128;

/// In-flight background look-up triggered by hovering a video (or by an agent tool).
#[derive(Clone, Debug)]
pub(super) struct ButtonRequest {
    /// Lookup key: enclosing post permalink on feed pages, else the tab URL.
    pub target: String,
    /// Enclosing tab URL (used as `Referer` when falling back to a raw HLS/DASH stream).
    pub page: String,
    /// Enclosing tab title, used as a readable fallback when a raw stream playlist has a generic title.
    pub page_title: Option<String>,
    /// URL actually sent to yt-dlp for this request (`target`, or a detected stream playlist URL).
    pub resolving_url: String,
    /// Remaining HLS/DASH stream URLs to try if `resolving_url` fails with `no_video_here`.
    pub remaining_streams: Vec<String>,
    /// Whether `resolving_url` is a raw stream fallback (requires `Referer: page`).
    pub is_stream_fallback: bool,
}

fn stream_fallback_title(info_title: Option<&str>, page_title: Option<&str>) -> Option<String> {
    let generic = info_title.is_none_or(|t| {
        let low = t.trim().to_ascii_lowercase();
        low.is_empty()
            || matches!(
                low.as_str(),
                "master" | "playlist" | "index" | "manifest" | "stream" | "video"
            )
    });
    if generic {
        page_title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .or_else(|| info_title.map(str::to_string))
    } else {
        info_title.map(str::to_string)
    }
}

impl StubBackend {
    fn publish_button(&self) {
        let (lookup, feedback) = {
            let s = self.lock_state();
            (s.model.media_lookup.clone(), s.model.media_feedback.clone())
        };
        self.bus.publish(Event::MediaLookupChanged { lookup, feedback });
    }

    fn set_button(&self, lookup: Option<ButtonLookup>, feedback: Option<String>) {
        {
            let mut s = self.lock_state();
            if s.model.media_lookup == lookup && s.model.media_feedback == feedback {
                return;
            }
            s.model.media_lookup = lookup;
            s.model.media_feedback = feedback;
        }
        self.publish_button();
    }

    fn page_of(&self, tab: crate::model::TabId) -> (String, Option<String>) {
        self.lock_state()
            .model
            .tab(tab)
            .map(|t| (t.url.clone(), (!t.title.trim().is_empty()).then(|| t.title.clone())))
            .unwrap_or_default()
    }

    /// The pointer reached a video (or left it): look its post/page up once, so the button can name the best quality.
    pub(super) fn button_follows_hover(&self, hover: Option<&crate::downloads::video::MediaHover>) {
        let Some(h) = hover else {
            // Gone from the video: what the last press said goes too; the look-up stays for the target.
            let lookup = self.lock_state().model.media_lookup.clone();
            self.set_button(lookup, None);
            return;
        };
        if h.src.is_some() || h.protected {
            return;
        }
        let (page, page_title) = self.page_of(h.tab_id);
        let target = h.target_url(&page).to_string();
        if !(target.starts_with("https://") || target.starts_with("http://")) {
            return;
        }
        let cached = {
            let s = self.lock_state();
            // Looking or found already; a failed look-up is tried again (a helper may have come in since).
            if s.model
                .media_lookup
                .as_ref()
                .is_some_and(|l| l.page() == target && !matches!(l, ButtonLookup::Failed { .. }))
            {
                return;
            }
            s.button_cache.get(&target).cloned()
        };
        if let Some(c) = cached {
            self.set_button(Some(c), None);
            return;
        }
        let Some(src) = self.current_download_source() else {
            return;
        };
        // Keep background stream fallback to the single top-scored playlist so hovering stays snappy.
        let remaining_streams: Vec<String> = h
            .stream_urls
            .iter()
            .filter(|u| (u.starts_with("https://") || u.starts_with("http://")) && u.as_str() != target)
            .take(1)
            .cloned()
            .collect();
        let (request_id, prefs) = {
            let mut s = self.lock_state();
            s.next_add_request_id += 1;
            let id = s.next_add_request_id;
            s.button_requests.insert(
                id,
                ButtonRequest {
                    target: target.clone(),
                    page: page.clone(),
                    page_title,
                    resolving_url: target.clone(),
                    remaining_streams,
                    is_stream_fallback: false,
                },
            );
            (id, s.model.download_prefs.video.clone())
        };
        self.set_button(Some(ButtonLookup::Looking { page: target.clone() }), None);
        if let Err(e) = src.resolve_video(
            request_id,
            &target,
            crate::downloads::video::one_video(prefs.defaults.clone()),
            prefs.browser_cookies,
        ) {
            self.button_resolve_failed(request_id, e.to_string());
        }
    }

    /// yt-dlp answered a button's look-up; whether the answer was the button's.
    pub(super) fn button_resolved(&self, request_id: u64, info: &VideoInfo) -> bool {
        let Some(req) = self.lock_state().button_requests.remove(&request_id) else {
            return false;
        };
        let found: Vec<Pick> = picks(info).into_iter().filter(|p| p.available).collect();
        let title = if req.is_stream_fallback {
            stream_fallback_title(info.title.as_deref(), req.page_title.as_deref())
        } else {
            info.title.clone()
        };
        let lookup = if info.is_playlist() || found.is_empty() {
            // A playlist (or nothing to pick): the panel shows it.
            ButtonLookup::Failed {
                page: req.target.clone(),
                message: "a playlist".into(),
            }
        } else {
            ButtonLookup::Ready {
                page: req.target.clone(),
                resolved_url: req.is_stream_fallback.then(|| req.resolving_url.clone()),
                referer: req.is_stream_fallback.then(|| req.page.clone()),
                title,
                picks: found,
                best: info.max_height().map(ButtonLookup::quality_name),
            }
        };
        {
            let mut s = self.lock_state();
            if s.button_cache.len() >= MAX_BUTTON_CACHE_ENTRIES && !s.button_cache.contains_key(&req.target) {
                s.button_cache.clear();
            }
            s.button_cache.insert(req.target.clone(), lookup.clone());
        }
        self.after_button_lookup(&req.target, lookup);
        true
    }

    /// The look-up failed; whether it was the button's.
    pub(super) fn button_resolve_failed(&self, request_id: u64, message: String) -> bool {
        let Some(mut req) = self.lock_state().button_requests.remove(&request_id) else {
            return false;
        };
        // If yt-dlp has no extractor for this page URL, automatically try the top detected HLS/DASH stream with
        // the enclosing page as Referer before giving up.
        if super::video::no_video_here(&message)
            && !req.remaining_streams.is_empty()
            && let Some(src) = self.current_download_source()
        {
            let stream_url = req.remaining_streams.remove(0);
            let referer = req.page.clone();
            let (new_id, prefs) = {
                let mut s = self.lock_state();
                s.next_add_request_id += 1;
                let id = s.next_add_request_id;
                s.button_requests.insert(
                    id,
                    ButtonRequest {
                        resolving_url: stream_url.clone(),
                        is_stream_fallback: true,
                        ..req
                    },
                );
                (id, s.model.download_prefs.video.clone())
            };
            let options = super::video::with_referer(
                crate::downloads::video::one_video(prefs.defaults.clone()),
                Some(&referer),
            );
            if let Err(e) = src.resolve_video(new_id, &stream_url, options, prefs.browser_cookies) {
                self.button_resolve_failed(new_id, e.to_string());
            }
            return true;
        }
        // Not kept in `button_cache`: a helper may be installed, or the site may answer, the next time.
        let target = req.target;
        {
            let mut s = self.lock_state();
            if s.button_failed.len() >= MAX_BUTTON_CACHE_ENTRIES && !s.button_failed.contains_key(&target) {
                s.button_failed.clear();
            }
            s.button_failed.insert(target.clone(), message.clone());
        }
        self.after_button_lookup(
            &target,
            ButtonLookup::Failed {
                page: target.clone(),
                message,
            },
        );
        true
    }

    fn after_button_lookup(&self, target: &str, lookup: ButtonLookup) {
        let shown = self
            .lock_state()
            .model
            .media_lookup
            .as_ref()
            .is_some_and(|l| l.page() == target);
        if shown {
            let feedback = self.lock_state().model.media_feedback.clone();
            self.set_button(Some(lookup.clone()), feedback);
        }
        let pending = {
            let mut s = self.lock_state();
            match &s.button_pending {
                Some((p, _)) if p == target => s.button_pending.take(),
                _ => None,
            }
        };
        if let Some((_, pick)) = pending {
            let _ = self.button_start(&lookup, pick);
        }
    }

    fn can_show_failed_immediately(message: &str) -> bool {
        message != "a playlist" && !message.contains("not installed") && !super::video::looks_outdated(message)
    }

    /// A press on the button (`pick`: none for the best, `"all"` for the panel).
    pub(super) fn button_press_stream(
        &self,
        target: &str,
        page: &str,
        stream_urls: Vec<String>,
        pick: Option<String>,
    ) -> CommandResult {
        let lookup = self
            .lock_state()
            .model
            .media_lookup
            .clone()
            .filter(|l| l.page() == target);
        match lookup {
            Some(ButtonLookup::Looking { .. }) if pick.as_deref() != Some("all") => {
                self.lock_state().button_pending = Some((target.to_string(), pick));
                let l = self.lock_state().model.media_lookup.clone();
                self.set_button(l, Some("Getting the best quality…".into()));
                Ok(())
            }
            Some(l @ ButtonLookup::Ready { .. }) if pick.as_deref() != Some("all") => self.button_start(&l, pick),
            Some(ButtonLookup::Ready {
                resolved_url, referer, ..
            }) => {
                let open_url = resolved_url.as_deref().unwrap_or(target);
                self.open_video_panel_with(open_url, true, Some(page.to_string()), referer, stream_urls, true)
            }
            Some(ButtonLookup::Failed { message, .. }) if Self::can_show_failed_immediately(&message) => {
                self.open_video_panel_failed(target, message, true, Some(page.to_string()), stream_urls)
            }
            _ => self.open_video_panel_with(target, true, Some(page.to_string()), None, stream_urls, false),
        }
    }

    /// Downloads a quality the look-up found, as one video row, and says so on the button.
    fn button_start(&self, lookup: &ButtonLookup, pick: Option<String>) -> CommandResult {
        let ButtonLookup::Ready {
            page,
            resolved_url,
            referer,
            title,
            picks,
            ..
        } = lookup
        else {
            let (tab_url, stream_urls) = {
                let s = self.lock_state();
                let hover = s.model.media_hover.clone().or_else(|| s.last_media_hover.clone());
                let url = hover
                    .as_ref()
                    .and_then(|h| s.model.tab(h.tab_id).map(|t| t.url.clone()))
                    .unwrap_or_else(|| lookup.page().to_string());
                let streams = hover.map(|h| h.stream_urls).unwrap_or_default();
                (url, streams)
            };
            if let ButtonLookup::Failed { message, .. } = lookup
                && Self::can_show_failed_immediately(message)
            {
                return self.open_video_panel_failed(lookup.page(), message.clone(), true, Some(tab_url), stream_urls);
            }
            return self.open_video_panel_with(lookup.page(), true, Some(tab_url), None, stream_urls, false);
        };
        // A player that shows no picture (a music player with album art) plays sound: its press takes the best audio.
        let sound = {
            let s = self.lock_state();
            s.model
                .media_hover
                .clone()
                .or_else(|| s.last_media_hover.clone())
                .is_some_and(|h| !h.is_video)
        };
        let pick = pick.or_else(|| sound.then(|| "audio".to_string()));
        let chosen = match &pick {
            Some(id) => picks.iter().find(|p| p.id == *id),
            None => picks.first(),
        }
        .ok_or_else(|| CommandError::Failed("That quality is not offered for this video".into()))?
        .clone();
        // Sound goes to the Music folder, a video to the Video folder (when downloads are sorted into folders).
        let sound = chosen.extract_audio.is_some() || chosen.selector.starts_with("ba");
        let folder = self.sorted_folder(if sound { "music" } else { "video" });
        let (prefs, connections) = {
            let s = self.lock_state();
            (
                s.model.download_prefs.video.clone(),
                s.model.settings.downloads_default_connections,
            )
        };
        let download_url = resolved_url.as_deref().unwrap_or(page);
        let options = super::video::with_referer(prefs.defaults.clone(), referer.as_deref());
        let job = VideoJob {
            url: download_url.to_string(),
            selector: chosen.selector.clone(),
            extract_audio: chosen.extract_audio.clone(),
            options,
            folder: folder.clone(),
            cookies: Vec::new(),
            use_engine: prefs.use_engine,
            connections,
        };
        let json = serde_json::to_string(&job).map_err(|e| CommandError::Failed(e.to_string()))?;
        let estimate = chosen.estimate;
        self.add_managed_with(
            download_url,
            Some(title.clone().unwrap_or_else(|| page.clone())),
            Some(folder),
            Some(if sound { "music" } else { "video" }.into()),
            None,
            &StartWhen::Now,
            false,
            move |row| {
                row.kind = DownloadKind::Video;
                row.video_job = Some(json);
                row.total_bytes = estimate.or(row.total_bytes);
            },
        )?;
        let l = self.lock_state().model.media_lookup.clone();
        let named = if pick.is_none() { lookup.best_label() } else { None };
        self.set_button(l, Some(format!("Added · {}", named.unwrap_or(chosen.label))));
        Ok(())
    }

    /// Starts looking a video page up for an agent (or answers at once from what is known).
    pub fn look_up_video_for_outside(&self, page: &str) -> CommandResult {
        let page = page.trim().to_string();
        if !(page.starts_with("https://") || page.starts_with("http://")) {
            return Err(CommandError::Failed(
                "A video address starts with http:// or https://".into(),
            ));
        }
        {
            let mut s = self.lock_state();
            if s.button_cache.contains_key(&page) || s.button_requests.values().any(|r| r.target == page) {
                return Ok(());
            }
            s.button_failed.remove(&page);
        }
        let src = self
            .current_download_source()
            .ok_or_else(|| CommandError::Failed("The download server is not running".into()))?;
        let (request_id, prefs) = {
            let mut s = self.lock_state();
            s.next_add_request_id += 1;
            let id = s.next_add_request_id;
            s.button_requests.insert(
                id,
                ButtonRequest {
                    target: page.clone(),
                    page: page.clone(),
                    page_title: None,
                    resolving_url: page.clone(),
                    remaining_streams: Vec::new(),
                    is_stream_fallback: false,
                },
            );
            (id, s.model.download_prefs.video.clone())
        };
        src.resolve_video(
            request_id,
            &page,
            crate::downloads::video::one_video(prefs.defaults.clone()),
            prefs.browser_cookies,
        )
    }

    /// The look-up's answer: the qualities found, why not, or none yet.
    pub fn video_lookup_for_outside(&self, page: &str) -> Option<Result<ButtonLookup, String>> {
        let s = self.lock_state();
        match s.button_cache.get(page.trim()) {
            Some(l @ ButtonLookup::Ready { .. }) => return Some(Ok(l.clone())),
            Some(ButtonLookup::Failed { .. }) => {
                return Some(Err("it is a playlist; open it in the video panel".into()));
            }
            _ => {}
        }
        s.button_failed.get(page.trim()).map(|m| Err(m.clone()))
    }

    /// Downloads a looked-up video page in `quality` (a pick's id: best, 1080p, audio, mp3, …).
    pub fn download_video_for_outside(&self, page: &str, quality: &str) -> CommandResult {
        match self.video_lookup_for_outside(page) {
            Some(Ok(lookup)) => self.button_start(&lookup, Some(quality.to_string())),
            Some(Err(e)) => Err(CommandError::Failed(e)),
            None => Err(CommandError::Failed("The page has not been looked up yet".into())),
        }
    }
}
