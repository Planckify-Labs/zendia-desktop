/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Phase 9 gallery section: Library Downloads (empty, mixed states, filtered), Library Media (opt-in empty state,
//! thumbnail grid of local PNGs and video tile), and the full-size Media Preview overlay.

use crate::gallery::registry::GalleryCore;
use crate::ui::chrome::WindowShell;
use crate::ui::chrome::menus::try_use_menu_state;
use crate::ui::core_view::use_core;
use crate::ui::downloads::try_use_download_details_state;
use crate::ui::kit::{KitChip, Pill};
use crate::ui::library::media_preview::try_use_media_preview_state;
use crate::ui::library::sections::downloads::use_provide_downloads_view_state;
use crate::ui::library::try_use_library_state;
use crate::ui::page::{PageArea, PaneMode};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::{
    current_unix_seconds, sample_d1_active_segments_downloads, sample_d1_damaged_downloads,
    sample_d1_endless_downloads, sample_d1_paused_downloads, sample_d1_verified_downloads,
    sample_d1_waiting_retry_downloads, sample_mixed_downloads,
};
use zendia_browser_core::library::LibrarySection;
use zendia_browser_core::library_media::{materialize_sample_media, sample_download_thumbnail_path};
use zendia_browser_core::model::{BrowserModel, LibraryMediaId};
use zendia_module_api::ui::UiTone;

/// Gallery section showcasing Phase 9 Downloads, Media, and Media Preview states.
#[derive(Clone)]
pub struct LibraryMediaSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for LibraryMediaSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for LibraryMediaSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl LibraryMediaSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

fn build_fixture_model(state_id: &str) -> BrowserModel {
    let mut model = super::gallery_sample_model();
    let now = current_unix_seconds();

    match state_id {
        "downloads-empty" => {
            model.downloads.clear();
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "downloads-mixed" | "downloads-filtered" => {
            let thumb = Some(sample_download_thumbnail_path());
            model.downloads = sample_mixed_downloads(now, thumb);
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "details-active-segments" => {
            model.downloads = sample_d1_active_segments_downloads(now);
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "details-paused" => {
            model.downloads = sample_d1_paused_downloads(now);
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "details-waiting-retry" => {
            model.downloads = sample_d1_waiting_retry_downloads(now);
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "details-verified" => {
            model.downloads = sample_d1_verified_downloads(now);
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "details-damaged" => {
            model.downloads = sample_d1_damaged_downloads(now);
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "details-endless" => {
            model.downloads = sample_d1_endless_downloads(now);
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "downloads-torrents"
        | "details-torrent"
        | "details-torrent-files"
        | "details-torrent-peers"
        | "details-torrent-trackers"
        | "details-torrent-pieces" => {
            model.downloads = super::torrent_fixtures::sample_torrent_rows(now);
            model.torrent_details = Some(super::torrent_fixtures::sample_torrent_details());
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "manage-rows" | "manage-selected" | "manage-filters" | "manage-queues" | "manage-properties" => {
            model.downloads = super::manage_fixtures::sample_rows(now);
            model.download_queues = super::manage_fixtures::sample_queues(now);
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "manage-grabber" | "manage-grabber-zip" | "manage-grabber-cnl" => {
            model.downloads = super::manage_fixtures::sample_rows(now);
            model.grabber = super::manage_fixtures::sample_grabber(match state_id {
                "manage-grabber-zip" => "zip",
                "manage-grabber-cnl" => "offer",
                _ => "",
            });
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "manage-video-resolving"
        | "manage-video-ready"
        | "manage-video-playlist"
        | "manage-video-in-mix"
        | "manage-video-in-mix-list"
        | "manage-video-failed" => {
            model.downloads = super::manage_fixtures::sample_rows(now);
            model.video_panel = Some(super::video_fixtures::sample_panel(
                state_id.trim_start_matches("manage-video-"),
            ));
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "manage-video-button" | "manage-video-button-menu" | "manage-video-button-drm" => {
            model.downloads = super::manage_fixtures::sample_rows(now);
            if let Some(tab) = model.active_tab {
                model.media_hover = Some(super::video_fixtures::sample_media_hover(
                    tab,
                    state_id == "manage-video-button-drm",
                ));
                let page = model.tab(tab).map(|t| t.url.clone()).unwrap_or_default();
                model.media_lookup = Some(super::video_fixtures::sample_button_lookup(&page));
            }
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "downloads-videos" => {
            model.downloads = super::video_fixtures::sample_rows(now);
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "manage-archives" | "manage-archive-password" => {
            model.downloads = super::manage_fixtures::sample_archive_rows(now);
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "manage-add-info" | "manage-add-probing" | "manage-add-batch" | "manage-add-list" | "manage-add-duplicate" => {
            model.downloads = super::manage_fixtures::sample_rows(now);
            model.download_queues = super::manage_fixtures::sample_queues(now);
            model.download_add = Some(super::manage_fixtures::sample_add(
                state_id.trim_start_matches("manage-add-"),
            ));
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "torrent-add-loading" | "torrent-add-ready" | "torrent-add-failed" => {
            model.downloads = super::torrent_fixtures::sample_torrent_rows(now);
            model.torrent_add = Some(super::torrent_fixtures::sample_add_dialog(
                state_id.trim_start_matches("torrent-add-"),
                now,
            ));
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "media-empty" => {
            model.library_media_enabled = false;
            model.library_media.clear();
            model.library_media_folders.clear();
        }
        "media-grid" | "media-preview" | "media-preview-next" => {
            let (items, folders) = materialize_sample_media(now);
            model.library_media_enabled = true;
            model.library_media = items;
            model.library_media_folders = folders;
        }
        _ => {}
    }

    model
}

impl Component for LibraryMediaSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let library_state = try_use_library_state();
        let preview_state = try_use_media_preview_state();
        let details_state = try_use_download_details_state();
        let menu_state = try_use_menu_state();
        let initial_query = if self.state_id == "downloads-filtered" {
            "nightly"
        } else {
            ""
        };
        let torrent_tab: &'static str = match self.state_id.as_str() {
            "details-torrent-files" => "files",
            "details-torrent-peers" => "peers",
            "details-torrent-trackers" => "trackers",
            "details-torrent-pieces" => "pieces",
            _ => "overview",
        };
        if let Some(crate::ui::downloads::torrent_details::TorrentDetailsTabHint(mut hint)) =
            try_consume_context::<crate::ui::downloads::torrent_details::TorrentDetailsTabHint>()
            && *hint.peek() != torrent_tab
        {
            hint.set(torrent_tab);
        }
        let queues_open = use_state(|| false);
        use_provide_context(move || crate::ui::library::sections::downloads::DownloadsQueuesHint(queues_open));
        let selection_hint = use_state(Vec::<zendia_browser_core::model::DownloadId>::new);
        use_provide_context(move || crate::ui::library::sections::downloads::DownloadsSelectionHint(selection_hint));
        let media_menu_hint = use_state(|| false);
        use_provide_context(move || crate::ui::page::media_button::MediaButtonMenuHint(media_menu_hint));
        let properties_state = try_consume_context::<crate::ui::downloads::properties::DownloadPropertiesState>();
        let archive_password_state =
            try_consume_context::<crate::ui::downloads::archive_password::ArchivePasswordState>();
        let grabber_open = try_consume_context::<crate::ui::library::sections::downloads::GrabberOpen>();
        let mut downloads_view = use_provide_downloads_view_state(initial_query, false, Vec::new(), None);
        let location = use_state(|| "https://zendia.local/docs".to_string());
        let location_a11y_id = use_hook(AccessibilityId::new_unique);
        let mut applied_state = use_state(String::new);

        if *applied_state.peek() != self.state_id {
            applied_state.set(self.state_id.clone());
            let mut fixture = build_fixture_model(&self.state_id);
            fixture.theme = self.gallery_core.model().theme;
            let first_media = fixture.library_media.first().map(|m| m.id);
            let second_media = fixture.library_media.get(1).map(|m| m.id);
            let primary_download = fixture.downloads.first().map(|d| d.id);
            self.gallery_core.stub().replace_model(fixture);

            downloads_view.query.set(if self.state_id == "downloads-filtered" {
                "nightly".to_string()
            } else {
                String::new()
            });
            downloads_view.filters_open.set(self.state_id == "manage-filters");
            {
                let mut q = queues_open;
                q.set(self.state_id == "manage-queues");
                let mut mm = media_menu_hint;
                mm.set(self.state_id == "manage-video-button-menu");
                let mut sel = selection_hint;
                sel.set(if self.state_id == "manage-selected" {
                    vec![
                        zendia_browser_core::model::DownloadId(31),
                        zendia_browser_core::model::DownloadId(32),
                        zendia_browser_core::model::DownloadId(34),
                    ]
                } else {
                    Vec::new()
                });
                if let Some(g) = grabber_open {
                    let mut open = g.0;
                    open.set(self.state_id.starts_with("manage-grabber"));
                }
                if let Some(p) = archive_password_state {
                    let mut open = p.0;
                    open.set(
                        (self.state_id == "manage-archive-password")
                            .then_some(zendia_browser_core::model::DownloadId(44)),
                    );
                }
                if let Some(p) = properties_state {
                    let mut open = p.0;
                    open.set(
                        (self.state_id == "manage-properties").then_some(zendia_browser_core::model::DownloadId(32)),
                    );
                }
            }
            downloads_view.file_groups.set(Vec::new());
            downloads_view.when.set(None);

            if let Some(ms) = menu_state {
                ms.close_all();
            }

            if let Some(ls) = library_state {
                let target_section = if self.state_id.starts_with("downloads")
                    || self.state_id.starts_with("details-")
                    || self.state_id.starts_with("torrent-")
                    || self.state_id.starts_with("manage-")
                {
                    LibrarySection::Downloads
                } else {
                    LibrarySection::Media
                };
                ls.open(Some(target_section));
            }

            if let Some(ds) = details_state {
                if self.state_id.starts_with("details-")
                    && let Some(dl_id) = primary_download
                {
                    ds.open(dl_id);
                } else {
                    ds.close();
                }
            }

            if let Some(ps) = preview_state {
                match self.state_id.as_str() {
                    "media-preview" => {
                        if let Some(id) = first_media {
                            ps.open_item(id);
                        }
                    }
                    "media-preview-next" => {
                        if let Some(id) = second_media.or(first_media) {
                            ps.open_item(id);
                        }
                    }
                    _ => ps.close(),
                }
            }
        }

        let status_label = match self.state_id.as_str() {
            "downloads-empty" => "Downloads · empty state",
            "downloads-mixed" => "Downloads · active, paused, done, failed & cancelled",
            "downloads-filtered" => "Downloads · filtered by query \"nightly\"",
            "details-active-segments" => "Details · 8-connection segmented transfer & sparkline",
            "details-paused" => "Details · paused 4-segment download with resume validators",
            "details-waiting-retry" => "Details · Retry-After countdown & learned host cap",
            "details-verified" => "Details · completed & SHA-256 verified",
            "details-damaged" => "Details · Damaged checksum mismatch & Start over",
            "details-endless" => "Details · endless live stream & Stop and keep",
            "downloads-torrents" => "Downloads · torrents downloading, seeding, finished & paused",
            "details-torrent" => "Torrent details · overview of a seeding torrent",
            "details-torrent-files" => "Torrent details · files, one skipped",
            "details-torrent-peers" => "Torrent details · peers with clients and flags",
            "details-torrent-trackers" => "Torrent details · trackers and the tracker policy",
            "details-torrent-pieces" => "Torrent details · pieces map with the skipped file's gap",
            "torrent-add-loading" => "Add torrent · getting the file list from peers",
            "manage-rows" => "Downloads · queues, categories and server flags",
            "manage-selected" => "Downloads · three rows selected, bulk bar",
            "manage-filters" => "Downloads · status, category and queue filters",
            "manage-queues" => "Queues · schedule, quota reached, when done",
            "manage-properties" => "Properties · name, folder, category, finish actions",
            "manage-add-info" => "Add download · the server answered (with its country)",
            "manage-add-probing" => "Add download · asking the server",
            "manage-add-batch" => "Add download · a batch pattern of 120",
            "manage-add-list" => "Add download · links found in text",
            "manage-add-duplicate" => "Add download · already in the list",
            "manage-archives" => "Archives · extract, test, repair, password, split sets",
            "manage-archive-password" => "Archives · a locked archive asks for its password",
            "manage-grabber" => "Grabber · packages, look-ups, a folder being listed",
            "manage-grabber-zip" => "Grabber · files inside a ZIP on a server",
            "manage-grabber-cnl" => "Grabber · Click'n'Load asks first",
            "manage-video-resolving" => "Video · asking yt-dlp",
            "manage-video-ready" => "Video · picks, formats, subtitles, a part",
            "manage-video-playlist" => "Video · a playlist with ticks",
            "manage-video-in-mix" => "Video · a video inside a Mix",
            "manage-video-in-mix-list" => "Video · the whole Mix",
            "manage-video-failed" => "Video · a private video",
            "downloads-videos" => "Downloads · video rows and their route",
            "manage-video-button" => "Page · the download button over a video",
            "manage-video-button-menu" => "Page · download button with quality & audio menu open",
            "manage-video-button-drm" => "Page · a copy-protected video",
            "torrent-add-ready" => "Add torrent · file tree with sizes and ticks",
            "torrent-add-failed" => "Add torrent · a damaged torrent",
            "media-empty" => "Media · opt-in card over skeleton grid",
            "media-grid" => "Media · 3-column grid of local PNGs + video tile",
            "media-preview" => "Media preview · full-size image overlay",
            "media-preview-next" => "Media preview · stepped forward with arrow to video",
            _ => "Library · Downloads & Media",
        };

        let sample_dl_core = core.clone();
        let clear_dl_core = core.clone();
        let preview_open_core = core.clone();
        let preview_step_core = core.clone();
        let is_downloads = self.state_id.starts_with("downloads")
            || self.state_id.starts_with("details-")
            || self.state_id.starts_with("torrent-")
            || self.state_id.starts_with("manage-");
        let first_media_id = core
            .model()
            .read()
            .library_media
            .first()
            .map(|m| m.id)
            .unwrap_or(LibraryMediaId(1));

        let controls = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .child(Pill::new(status_label).tone(UiTone::Accent))
            .maybe_child(is_downloads.then(|| {
                KitChip::new("Start Sample Download")
                    .icon("downloads")
                    .on_press(move |_| {
                        sample_dl_core.invoke_or_log(Command::DebugSampleDownload);
                    })
            }))
            .maybe_child(is_downloads.then(|| {
                KitChip::new("Clear Finished").icon("delete").on_press(move |_| {
                    clear_dl_core.invoke_or_log(Command::DownloadClearFinished);
                })
            }))
            .maybe_child((!is_downloads).then(|| {
                KitChip::new("Open Preview").icon("image").on_press(move |_| {
                    preview_open_core.invoke_or_log(Command::LibraryMediaPreviewOpen {
                        media_id: first_media_id,
                    });
                })
            }))
            .maybe_child((!is_downloads).then(|| {
                KitChip::new("Next Media →").icon("forward").on_press(move |_| {
                    preview_step_core.invoke_or_log(Command::LibraryMediaPreviewStep { delta: 1 });
                })
            }));

        let shell = rect()
            .width(Size::fill())
            .height(Size::px(672.0))
            .corner_radius(CornerRadius::new_all(theme.radii.card))
            .overflow(Overflow::Clip)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::BorderSubtle)),
            )
            .child(
                WindowShell::new(location, location_a11y_id, PageArea::new(PaneMode::Placeholder))
                    .interactive_window_controls(false),
            );

        rect().width(Size::fill()).spacing(12.0).child(controls).child(shell)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
