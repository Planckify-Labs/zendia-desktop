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

    fn page_of(&self, tab: crate::model::TabId) -> String {
        self.lock_state()
            .model
            .tab(tab)
            .map(|t| t.url.clone())
            .unwrap_or_default()
    }

    /// The pointer reached a video (or left it): look its page up once, so the button can name the best quality.
    pub(super) fn button_follows_hover(&self, hover: Option<&crate::downloads::video::MediaHover>) {
        let Some(h) = hover else {
            // Gone from the video: what the last press said goes too; the look-up stays for the page.
            let lookup = self.lock_state().model.media_lookup.clone();
            self.set_button(lookup, None);
            return;
        };
        if h.src.is_some() || h.protected {
            return;
        }
        let page = self.page_of(h.tab_id);
        if !(page.starts_with("https://") || page.starts_with("http://")) {
            return;
        }
        let (current, cached) = {
            let s = self.lock_state();
            (s.model.media_lookup.clone(), s.button_cache.get(&page).cloned())
        };
        // Looking or found already; a failed look-up is tried again (a helper may have come in since).
        if current
            .as_ref()
            .is_some_and(|l| l.page() == page && !matches!(l, ButtonLookup::Failed { .. }))
        {
            return;
        }
        if let Some(c) = cached {
            self.set_button(Some(c), None);
            return;
        }
        let Some(src) = self.current_download_source() else {
            return;
        };
        let (request_id, prefs) = {
            let mut s = self.lock_state();
            s.next_add_request_id += 1;
            let id = s.next_add_request_id;
            s.button_requests.insert(id, page.clone());
            (id, s.model.download_prefs.video.clone())
        };
        self.set_button(Some(ButtonLookup::Looking { page: page.clone() }), None);
        if let Err(e) = src.resolve_video(
            request_id,
            &page,
            crate::downloads::video::one_video(prefs.defaults.clone()),
            prefs.browser_cookies,
        ) {
            self.button_resolve_failed(request_id, e.to_string());
        }
    }

    /// yt-dlp answered a button's look-up; whether the answer was the button's.
    pub(super) fn button_resolved(&self, request_id: u64, info: &VideoInfo) -> bool {
        let Some(page) = self.lock_state().button_requests.remove(&request_id) else {
            return false;
        };
        let found: Vec<Pick> = picks(info).into_iter().filter(|p| p.available).collect();
        let lookup = if info.is_playlist() || found.is_empty() {
            // A playlist (or nothing to pick): the panel shows it.
            ButtonLookup::Failed {
                page: page.clone(),
                message: "a playlist".into(),
            }
        } else {
            ButtonLookup::Ready {
                page: page.clone(),
                title: info.title.clone(),
                picks: found,
                best: info.max_height().map(ButtonLookup::quality_name),
            }
        };
        self.lock_state().button_cache.insert(page.clone(), lookup.clone());
        self.after_button_lookup(&page, lookup);
        true
    }

    /// The look-up failed; whether it was the button's.
    pub(super) fn button_resolve_failed(&self, request_id: u64, message: String) -> bool {
        let Some(page) = self.lock_state().button_requests.remove(&request_id) else {
            return false;
        };
        // Not kept as a result: a helper may be installed, or the site may answer, the next time.
        self.lock_state().button_failed.insert(page.clone(), message.clone());
        self.after_button_lookup(
            &page,
            ButtonLookup::Failed {
                page: page.clone(),
                message,
            },
        );
        true
    }

    fn after_button_lookup(&self, page: &str, lookup: ButtonLookup) {
        let shown = self
            .lock_state()
            .model
            .media_lookup
            .as_ref()
            .is_some_and(|l| l.page() == page);
        if shown {
            let feedback = self.lock_state().model.media_feedback.clone();
            self.set_button(Some(lookup.clone()), feedback);
        }
        let pending = {
            let mut s = self.lock_state();
            match &s.button_pending {
                Some((p, _)) if p == page => s.button_pending.take(),
                _ => None,
            }
        };
        if let Some((_, pick)) = pending {
            let _ = self.button_start(&lookup, pick);
        }
    }

    /// A press on the button (`pick`: none for the best, `"all"` for the panel).
    pub(super) fn button_press_stream(&self, page: &str, pick: Option<String>) -> CommandResult {
        let lookup = self
            .lock_state()
            .model
            .media_lookup
            .clone()
            .filter(|l| l.page() == page);
        match lookup {
            Some(ButtonLookup::Looking { .. }) if pick.as_deref() != Some("all") => {
                self.lock_state().button_pending = Some((page.to_string(), pick));
                let l = self.lock_state().model.media_lookup.clone();
                self.set_button(l, Some("Getting the best quality…".into()));
                Ok(())
            }
            Some(l @ ButtonLookup::Ready { .. }) if pick.as_deref() != Some("all") => self.button_start(&l, pick),
            _ => self.open_video_panel(page),
        }
    }

    /// Downloads a quality the look-up found, as one video row, and says so on the button.
    fn button_start(&self, lookup: &ButtonLookup, pick: Option<String>) -> CommandResult {
        let ButtonLookup::Ready { page, title, picks, .. } = lookup else {
            return self.open_video_panel(lookup.page());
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
        let job = VideoJob {
            url: page.clone(),
            selector: chosen.selector.clone(),
            extract_audio: chosen.extract_audio.clone(),
            options: prefs.defaults.clone(),
            folder: folder.clone(),
            cookies: Vec::new(),
            use_engine: prefs.use_engine,
            connections,
        };
        let json = serde_json::to_string(&job).map_err(|e| CommandError::Failed(e.to_string()))?;
        let estimate = chosen.estimate;
        self.add_managed_with(
            page,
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
            if s.button_cache.contains_key(&page) || s.button_requests.values().any(|p| *p == page) {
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
            s.button_requests.insert(id, page.clone());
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
