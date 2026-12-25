// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The video panel, as control tiles (`kit::tile`): the video with its picture, the quality, what to add or leave out,
//! and where it is saved (`video_choices`); for a playlist its videos with ticks (`video_list`); and what it shows
//! while yt-dlp is asked, or when that fails. The tiles stay where they are from one to the next.

use crate::ui::core_view::{CoreView, use_core};
use crate::ui::downloads::fields::{FieldRow, FolderField, WellField};
use crate::ui::downloads::sheet::{Ghosts, use_takes_keys};
use crate::ui::downloads::thumbnail::{thumbnail_url, use_thumbnail};
use crate::ui::downloads::video_choices::VideoChoices;
use crate::ui::downloads::video_list::PlaylistChoices;
use crate::ui::kit::tile::well_color;
use crate::ui::kit::{
    CapsuleButton, DiscTone, GlassPanel, Icon, IconButton, IconDisc, IconSize, PopupPresence, Segment, Segmented,
    Spinner, SteadyCenter, TILE_GAP, Tile, use_last_some,
};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, Rgba, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::video::{VideoPanel, VideoPanelOptions, VideoPhase};
use zendia_browser_core::downloads::{display_host, format_bytes};
use zendia_download_protocol::video::options::VideoOptions;

const WIDTH: f32 = 640.0;
const PADDING: f32 = 12.0;
/// What the tiles share across.
pub(super) const INNER_WIDTH: f32 = WIDTH - 2.0 * PADDING;

pub(super) fn set_options(core: &CoreView, options: VideoOptions, folder: Option<String>) {
    core.invoke_or_log(Command::DownloadVideoSetOptions {
        options: Box::new(VideoPanelOptions { options, folder }),
    });
}

/// A length as a player writes it: `4:05`, `1:02:01`.
pub(super) fn duration_text(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// What can be typed in the panel, kept while it is open.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Drafts {
    pub folder: State<String>,
    pub limit: State<String>,
    pub url: State<String>,
}

#[derive(Clone, PartialEq)]
pub struct VideoPanelLayer;

impl Component for VideoPanelLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let panel = core
            .read_slices(crate::ui::core_view::SliceMask::DOWNLOADS)
            .video_panel
            .clone();
        let is_open = panel.is_some();
        use_takes_keys(is_open);
        let shown = use_last_some(&panel);
        let mut drafts = Drafts {
            folder: use_state(String::new),
            limit: use_state(String::new),
            url: use_state(String::new),
        };
        let mut for_request = use_state(|| 0u64);
        let mut seen_folder = use_state(String::new);
        let mut seen_url = use_state(String::new);
        let Some(panel) = shown else {
            return rect().into_element();
        };
        if *for_request.peek() != panel.request_id {
            for_request.set(panel.request_id);
            drafts.folder.set(panel.folder.clone());
            seen_folder.set(panel.folder.clone());
            drafts.limit.set(String::new());
            drafts.url.set(panel.url.clone());
            seen_url.set(panel.url.clone());
        }
        // The folder field follows the panel's folder (it moves to Music when sound is picked) until it is edited.
        if *seen_folder.peek() != panel.folder {
            if *drafts.folder.peek() == *seen_folder.peek() {
                drafts.folder.set(panel.folder.clone());
            }
            seen_folder.set(panel.folder.clone());
        }
        if *seen_url.peek() != panel.url {
            if *drafts.url.peek() == *seen_url.peek() {
                drafts.url.set(panel.url.clone());
            }
            seen_url.set(panel.url.clone());
        }
        let window = *Platform::get().current_window().root_size.read();
        let request = panel.request_id;
        // What the panel shows: it is centred anew when that changes, not when a drawer in it opens.
        let subject = request * 8
            + match panel.phase {
                VideoPhase::Resolving | VideoPhase::CheckingGallery | VideoPhase::Preparing { .. } => 0,
                VideoPhase::Gallery { .. } => 1,
                VideoPhase::Failed { .. } => 2,
                VideoPhase::Ready if panel.whole_playlist => 3,
                VideoPhase::Ready => 4,
            };
        PopupPresence::centered(is_open)
            .animate_on_mount(true)
            .open_seq(request)
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .backdrop_color(Color::from_argb(90, 0, 0, 0))
            .on_backdrop_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_escape(move |_| {
                core.invoke_or_log(Command::DownloadVideoClose);
            })
            .child(
                rect()
                    .a11y_role(AccessibilityRole::Dialog)
                    .a11y_alt("Download video")
                    .max_width(Size::percent(94.0))
                    .child(
                        SteadyCenter::new(subject).child(
                            GlassPanel::new()
                                .width(Size::px(WIDTH))
                                .padding(Gaps::new_all(0.0))
                                .spacing(0.0)
                                .corner_radius(30.0)
                                .child(VideoTiles {
                                    panel,
                                    drafts,
                                    room: (window.height - 40.0).max(320.0),
                                    key: DiffKey::from(&("video", request)),
                                }),
                        ),
                    ),
            )
            .into_element()
    }
}

/// The panel inside its glass (so its colours are the glass's ink).
#[derive(Clone, PartialEq)]
struct VideoTiles {
    panel: VideoPanel,
    drafts: Drafts,
    /// The most height there is.
    room: f32,
    key: DiffKey,
}

impl Component for VideoTiles {
    fn render(&self) -> impl IntoElement {
        let p = &self.panel;
        let (phase, body): (u8, Element) = match &p.phase {
            VideoPhase::Resolving => (
                0,
                Waiting::new(format!("Finding what {} offers", display_host(&p.url))).into_element(),
            ),
            VideoPhase::CheckingGallery => (
                0,
                Waiting::new("No video here. Looking for a gallery of pictures").into_element(),
            ),
            VideoPhase::Preparing { helper } => (
                0,
                Waiting::new(format!("Getting {helper} ready. This happens only once"))
                    .helper(helper.clone())
                    .into_element(),
            ),
            VideoPhase::Gallery { extractor } => (
                1,
                GalleryChoices {
                    panel: p.clone(),
                    extractor: extractor.clone(),
                    drafts: self.drafts,
                }
                .into_element(),
            ),
            VideoPhase::Failed { message } => (
                2,
                Failure {
                    panel: p.clone(),
                    message: message.clone(),
                    drafts: self.drafts,
                }
                .into_element(),
            ),
            VideoPhase::Ready => (
                3,
                ReadyTiles {
                    panel: p.clone(),
                    drafts: self.drafts,
                }
                .into_element(),
            ),
        };
        rect()
            .width(Size::fill())
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::auto())
                    .max_height(Size::px(self.room - 60.0))
                    .child(
                        rect()
                            .key(phase)
                            .width(Size::fill())
                            .padding(Gaps::new(PADDING, PADDING, 8.0, PADDING))
                            .child(body),
                    ),
            )
            .child(Footer {
                panel: p.clone(),
                drafts: self.drafts,
            })
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone()
    }
}

/// Later, Download, and the way out.
#[derive(Clone, PartialEq)]
struct Footer {
    panel: VideoPanel,
    drafts: Drafts,
}

/// What starting now would bring: the button's words, and how much that is.
fn download_words(p: &VideoPanel) -> (String, Option<String>) {
    let Some(info) = p.info.as_deref() else {
        return ("Download".to_string(), None);
    };
    if info.is_playlist() {
        let count = p.ticked.len();
        let what = match (p.is_sound(), count) {
            (true, 1) => "song",
            (true, _) => "songs",
            (false, 1) => "video",
            (false, _) => "videos",
        };
        return (
            if count == 0 {
                "Download".to_string()
            } else {
                format!("Download {count} {what}")
            },
            None,
        );
    }
    let size = match &p.format {
        Some(id) => info
            .formats
            .iter()
            .find(|format| &format.format_id == id)
            .and_then(|format| format.estimated_size(info.duration)),
        None => p
            .picks
            .iter()
            .find(|pick| pick.id == p.pick)
            .and_then(|pick| pick.estimate),
    };
    // A part of the video is that part of its size.
    let size = match (size, super::video_choices::chosen_part(p), info.duration) {
        (Some(size), Some((from, to)), Some(length)) if length > 0.0 => {
            Some((size as f64 * ((to - from) / length).clamp(0.0, 1.0)) as u64)
        }
        (size, ..) => size,
    };
    ("Download".to_string(), size.map(format_bytes))
}

impl Component for Footer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let p = &self.panel;
        let failed = matches!(p.phase, VideoPhase::Failed { .. });
        let is_playlist = p.info.as_deref().is_some_and(|info| info.is_playlist());
        let ready = match p.phase {
            VideoPhase::Gallery { .. } => true,
            VideoPhase::Ready => !is_playlist || !p.ticked.is_empty(),
            _ => false,
        };
        let start = |later: bool| {
            let core = core.clone();
            let drafts = self.drafts;
            let (options, folder) = (p.options.clone(), p.folder.clone());
            move |()| {
                // A folder typed and not yet taken counts.
                let typed = drafts.folder.peek().trim().to_string();
                if !typed.is_empty() && typed != folder {
                    set_options(&core, options.clone(), Some(typed));
                }
                core.invoke_or_log(Command::DownloadVideoStart { later });
            }
        };
        let close_core = core.clone();
        let (words, size) = download_words(p);
        let mut row = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .padding(Gaps::new(4.0, PADDING, PADDING, PADDING + 4.0))
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text(if is_playlist && p.ticked.is_empty() {
                        "Choose at least one."
                    } else {
                        ""
                    })
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::TextMuted)),
            )
            .child(CapsuleButton::new(if failed { "Close" } else { "Cancel" }, move |()| {
                close_core.invoke_or_log(Command::DownloadVideoClose);
            }));
        if !failed {
            row = row
                .child(
                    CapsuleButton::new("Later", start(true))
                        .icon("schedule")
                        .disabled(!ready),
                )
                .child(
                    CapsuleButton::new(words, start(false))
                        .icon("downloads")
                        .detail(size)
                        .primary(true)
                        .disabled(!ready),
                );
        }
        row
    }
}

/// A tile across the panel's top: a picture, what it is of, and the panel's close button.
fn banner(picture: impl IntoElement, heading: Heading) -> Element {
    Tile::new()
        .padding(Gaps::new_all(10.0))
        .child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .spacing(14.0)
                .child(picture.into_element())
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .height(Size::px(PICTURE_HEIGHT))
                        .main_align(Alignment::center())
                        .child(heading),
                )
                .child(CloseButton),
        )
        .into_element()
}

#[derive(Clone, PartialEq)]
struct CloseButton;

impl Component for CloseButton {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        IconButton::new("close", "Close")
            .size(28.0)
            .icon_size(IconSize::Regular)
            .on_press(move |_| {
                core.invoke_or_log(Command::DownloadVideoClose);
            })
    }
}

pub(super) const PICTURE_WIDTH: f32 = 160.0;
pub(super) const PICTURE_HEIGHT: f32 = 90.0;

/// The video's picture with its length in the corner, or an icon while there is none.
#[derive(Clone, PartialEq)]
pub(super) struct Picture {
    pub url: Option<String>,
    pub icon: &'static str,
    pub badge: Option<String>,
}

impl Component for Picture {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let picture = use_thumbnail(self.url.clone());
        let bare = picture.is_none();
        let shown = use_animation_with_dependencies(&bare, |conf, bare| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(if *bare { OnChange::Finish } else { OnChange::Rerun });
            AnimNum::new(0.0, 1.0)
                .duration(motion::MODEL_PAGE_FADE)
                .function(Function::Cubic)
                .ease(Ease::Out)
        });
        rect()
            .width(Size::px(PICTURE_WIDTH))
            .height(Size::px(PICTURE_HEIGHT))
            .corner_radius(CornerRadius::new_all(13.0))
            .overflow(Overflow::Clip)
            .background(well_color(&theme))
            .center()
            .maybe_child(bare.then(|| {
                Icon::new(self.icon)
                    .size(IconSize::Display(32))
                    .role(ThemeRole::TextMuted)
            }))
            .maybe_child(picture.map(|picture| {
                image(picture)
                    .aspect_ratio(AspectRatio::Max)
                    .position(Position::new_absolute().left(0.0).top(0.0))
                    .width(Size::px(PICTURE_WIDTH))
                    .height(Size::px(PICTURE_HEIGHT))
                    .opacity(shown.get().value())
            }))
            .maybe_child(self.badge.as_ref().map(|badge| {
                rect()
                    .position(Position::new_absolute().right(6.0).bottom(6.0))
                    // Over the picture: siblings on one layer have no fixed order.
                    .layer(Layer::Relative(2))
                    .padding(Gaps::new(2.0, 6.0, 2.0, 6.0))
                    .corner_radius(CornerRadius::new_all(7.0))
                    .background(Rgba::from_rgb_alpha(0, 0, 0, 0.72).to_color())
                    .child(
                        label()
                            .text(badge.clone())
                            .font_size(11.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(Color::WHITE),
                    )
            }))
    }
}

/// The banner's title and the line under it.
#[derive(Clone, PartialEq)]
pub(super) struct Heading {
    pub title: String,
    pub facts: String,
}

impl Component for Heading {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        rect()
            .width(Size::fill())
            .spacing(5.0)
            .child(
                label()
                    .width(Size::fill())
                    .text(self.title.clone())
                    .font_size(16.0)
                    .font_weight(FontWeight::BOLD)
                    .max_lines(2)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(theme.color(ThemeRole::Text)),
            )
            .child(
                label()
                    .width(Size::fill())
                    .text(self.facts.clone())
                    .font_size(12.0)
                    .font_weight(FontWeight::MEDIUM)
                    .max_lines(2)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(theme.color(ThemeRole::TextMuted)),
            )
    }
}

/// While something is being asked: the panel as it will be, its tiles still empty.
#[derive(Clone, PartialEq)]
struct Waiting {
    words: String,
    helper: Option<String>,
}

impl Waiting {
    fn new(words: impl Into<String>) -> Self {
        Self {
            words: words.into(),
            helper: None,
        }
    }

    /// The helper program being fetched, whose progress is shown.
    fn helper(mut self, helper: String) -> Self {
        self.helper = Some(helper);
        self
    }
}

impl Component for Waiting {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let progress = self.helper.as_ref().and_then(|helper| {
            match core
                .read_slices(crate::ui::core_view::SliceMask::DOWNLOADS)
                .helpers
                .installing
                .get(helper)
                .copied()
            {
                Some((done, Some(total))) if total > 0 => Some(done * 100 / total),
                _ => None,
            }
        });
        let picture = rect()
            .width(Size::px(PICTURE_WIDTH))
            .height(Size::px(PICTURE_HEIGHT))
            .corner_radius(CornerRadius::new_all(13.0))
            .background(well_color(&theme))
            .center()
            .child(
                crate::ui::kit::AnimatedIcon::new("look-up-video")
                    .size(IconSize::Display(32))
                    .color(theme.color(ThemeRole::Text))
                    .active(true),
            );
        let heading = Heading {
            title: self.words.clone(),
            facts: match progress {
                Some(percent) => format!("{percent}%"),
                None => "This can take a few seconds".to_string(),
            },
        };
        rect()
            .width(Size::fill())
            .spacing(TILE_GAP)
            .child(banner(picture, heading))
            .child(Ghosts(&[(6, 84.0), (3, 54.0), (3, 54.0), (1, 92.0)]))
    }
}

/// Why nothing can be downloaded, and what may help.
#[derive(Clone, PartialEq)]
struct Failure {
    panel: VideoPanel,
    message: String,
    drafts: Drafts,
}

fn stream_button_label(index: usize, url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    let kind = if path.ends_with(".mpd") { "DASH" } else { "HLS" };
    format!("Stream {} ({kind})", index + 1)
}

impl Component for Failure {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let p = &self.panel;
        let message = &self.message;
        let lower = message.to_ascii_lowercase();
        let is_unsupported_from_video = p.from_video
            && (lower.contains("unsupported url")
                || lower.contains("no video formats found")
                || lower.contains("no media found"));
        let helper = if message.contains("install gallery-dl") {
            "gallery-dl"
        } else {
            "yt-dlp"
        };
        let missing = message.contains("not installed")
            || message.contains("install gallery-dl")
            || message.contains("could not be installed");
        let installing = core
            .read_slices(crate::ui::core_view::SliceMask::DOWNLOADS)
            .helpers
            .installing
            .get(helper)
            .copied();

        let typed_now = self.drafts.url.read().trim().to_string();
        let url_changed = !typed_now.is_empty() && typed_now != p.url;
        let can_submit_url = typed_now.starts_with("http://") || typed_now.starts_with("https://");

        let submit_url = {
            let core = core.clone();
            let panel_url = p.url.clone();
            let from_video = p.from_video;
            let page_url = p.page_url.clone();
            move |raw: String| {
                let target = raw.trim().to_string();
                if !(target.starts_with("http://") || target.starts_with("https://")) {
                    return;
                }
                if target != panel_url || !from_video {
                    core.invoke_or_log(Command::DownloadVideoOpen { url: target });
                } else {
                    core.invoke_or_log(Command::DownloadVideoOpenMedia {
                        url: target,
                        page_url: page_url.clone(),
                        referer: None,
                    });
                }
            }
        };

        let action: Element = if let Some((done, total)) = installing {
            rect()
                .direction(Direction::Horizontal)
                .spacing(8.0)
                .cross_align(Alignment::center())
                .child(Spinner::new(14.0, theme.color(ThemeRole::Text)))
                .child(
                    label()
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::TextMuted))
                        .text(match total {
                            Some(total) if total > 0 => format!("Installing {helper}, {}%", done * 100 / total),
                            _ => format!("Installing {helper}"),
                        }),
                )
                .into_element()
        } else if missing {
            let core = core.clone();
            CapsuleButton::new(format!("Install {helper}"), move |()| {
                core.invoke_or_log(Command::DownloadHelpersInstall {
                    name: helper.into(),
                    version: None,
                });
            })
            .icon("downloads")
            .primary(true)
            .into_element()
        } else {
            let drafts_url = self.drafts.url;
            let on_click = submit_url.clone();
            let btn_label = if url_changed { "Look up" } else { "Try again" };
            CapsuleButton::new(btn_label, move |()| {
                on_click(drafts_url.peek().clone());
            })
            .icon(if url_changed { "downloads" } else { "retry" })
            .primary(true)
            .disabled(!can_submit_url)
            .into_element()
        };

        let url_editor: Option<Element> = (!missing && installing.is_none()).then(|| {
            let on_submit = submit_url.clone();
            rect()
                .width(Size::fill())
                .padding(Gaps::new(4.0, 0.0, 2.0, 0.0))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .child(
                    WellField::new(self.drafts.url, "Paste a video or post link")
                        .width(Size::flex(1.0))
                        .on_submit(move |typed: String| on_submit(typed)),
                )
                .child(action.clone())
                .into_element()
        });

        let stream_buttons: Vec<Element> = (!missing && installing.is_none())
            .then(|| {
                let referer = p.page_url.clone().or_else(|| Some(p.url.clone()));
                p.stream_urls
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| (s.starts_with("http://") || s.starts_with("https://")) && s.as_str() != p.url)
                    .take(3)
                    .map(|(i, stream_url)| {
                        let core = core.clone();
                        let url = stream_url.clone();
                        let page_url = p.page_url.clone();
                        let referer = referer.clone();
                        CapsuleButton::new(stream_button_label(i, stream_url), move |()| {
                            core.invoke_or_log(Command::DownloadVideoOpenMedia {
                                url: url.clone(),
                                page_url: page_url.clone(),
                                referer: referer.clone(),
                            });
                        })
                        .icon("video")
                        .into_element()
                    })
                    .collect()
            })
            .unwrap_or_default();

        let heading_text = if missing {
            format!("{helper} is needed for this")
        } else if is_unsupported_from_video {
            "No video found at this address".to_string()
        } else {
            format!("Nothing to download from {}", display_host(&p.url))
        };

        let hint_text =
            is_unsupported_from_video.then(|| "Open the individual post first, or paste its link below.".to_string());

        Tile::new().padding(Gaps::new(16.0, 14.0, 16.0, 16.0)).child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .spacing(14.0)
                .child(IconDisc::new("warning").size(46.0).tone(DiscTone::Danger))
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .spacing(6.0)
                        .child(
                            label()
                                .text(heading_text)
                                .font_size(16.0)
                                .font_weight(FontWeight::BOLD)
                                .color(theme.color(ThemeRole::Text)),
                        )
                        .maybe_child(hint_text.map(|hint| {
                            label()
                                .width(Size::fill())
                                .text(hint)
                                .font_size(13.0)
                                .color(theme.color(ThemeRole::Text))
                                .into_element()
                        }))
                        .child(
                            label()
                                .width(Size::fill())
                                .text(message.clone())
                                .font_size(12.5)
                                .max_lines(6)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(theme.color(ThemeRole::TextMuted)),
                        )
                        .maybe_child(url_editor)
                        .maybe_child((missing || installing.is_some()).then(|| {
                            rect()
                                .padding(Gaps::new(6.0, 0.0, 0.0, 0.0))
                                .child(action)
                                .into_element()
                        }))
                        .maybe_child((!stream_buttons.is_empty()).then(|| {
                            rect()
                                .width(Size::fill())
                                .padding(Gaps::new(6.0, 0.0, 0.0, 0.0))
                                .spacing(6.0)
                                .child(
                                    label()
                                        .text("Or try a stream loaded on this page:")
                                        .font_size(12.0)
                                        .color(theme.color(ThemeRole::TextMuted)),
                                )
                                .child(
                                    rect()
                                        .width(Size::fill())
                                        .direction(Direction::Horizontal)
                                        .spacing(6.0)
                                        .children(stream_buttons),
                                )
                                .into_element()
                        })),
                )
                .child(CloseButton),
        )
    }
}

/// A gallery gallery-dl reads: where its folder goes, and how many files at most.
#[derive(Clone, PartialEq)]
struct GalleryChoices {
    panel: VideoPanel,
    extractor: String,
    drafts: Drafts,
}

impl Component for GalleryChoices {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let p = &self.panel;
        let name = zendia_browser_core::downloads::video::gallery_name(&p.url);
        let limit_core = core.clone();
        let picture = Picture {
            url: None,
            icon: "image",
            badge: None,
        };
        let heading = Heading {
            title: name.clone(),
            facts: format!("Pictures from {} · {}", display_host(&p.url), self.extractor),
        };
        let note = |words: String| {
            label()
                .width(Size::fill())
                .text(words)
                .font_size(12.0)
                .color(theme.color(ThemeRole::TextMuted))
        };
        rect()
            .width(Size::fill())
            .spacing(TILE_GAP)
            .child(banner(picture, heading))
            .child(
                Tile::new()
                    .child(folder_row(&core, p, self.drafts))
                    .child(note(format!(
                        "They go into a folder of their own, \u{201c}{name}\u{201d}. Starting it again later brings only the new ones."
                    ))),
            )
            .child(
                Tile::new().child(FieldRow::new(
                    "At most",
                    rect()
                        .width(Size::flex(1.0))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .child(
                            WellField::new(self.drafts.limit, "All")
                                .width(Size::px(90.0))
                                .on_done(move |typed: String| {
                                    limit_core.invoke_or_log(Command::DownloadVideoGalleryLimit {
                                        limit: typed.trim().parse().ok(),
                                    });
                                }),
                        )
                        .child(
                            label()
                                .width(Size::flex(1.0))
                                .text(match p.gallery_limit {
                                    Some(most) => {
                                        format!("The first {most} the site lists, which are usually the newest")
                                    }
                                    None => "Every picture in the gallery".to_string(),
                                })
                                .font_size(12.0)
                                .color(theme.color(ThemeRole::TextMuted)),
                        ),
                )),
            )
    }
}

/// The row that says where it is saved, and changes it.
pub(super) fn folder_row(core: &CoreView, p: &VideoPanel, drafts: Drafts) -> FieldRow {
    let (core, options, now) = (core.clone(), p.options.clone(), p.folder.clone());
    FieldRow::new(
        "Folder",
        FolderField::new(drafts.folder, "Choose where the video goes").on_done(move |folder: String| {
            let folder = folder.trim();
            if !folder.is_empty() && folder != now {
                set_options(&core, options.clone(), Some(folder.to_string()));
            }
        }),
    )
}

/// What yt-dlp found: a video, or a playlist's videos.
#[derive(Clone, PartialEq)]
struct ReadyTiles {
    panel: VideoPanel,
    drafts: Drafts,
}

impl Component for ReadyTiles {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let p = &self.panel;
        let Some(info) = p.info.as_deref() else {
            return rect().into_element();
        };
        let list = info.is_playlist();
        let count = info.entries.len();
        let (picture, heading) = if list {
            let length: f64 = info.entries.iter().filter_map(|entry| entry.duration).sum();
            let mut facts = vec![format!("{count} {}", if count == 1 { "video" } else { "videos" })];
            if length > 0.0 {
                facts.push(long_length(length));
            }
            facts.extend(info.uploader.clone().or(info.channel.clone()));
            (
                Picture {
                    url: thumbnail_url(info).or_else(|| p.single.as_deref().and_then(thumbnail_url)),
                    icon: "playlist",
                    badge: None,
                },
                Heading {
                    title: info.title.clone().unwrap_or_else(|| "Playlist".into()),
                    facts: facts.join(" · "),
                },
            )
        } else {
            let mut facts: Vec<String> = Vec::new();
            facts.extend(info.uploader.clone().or(info.channel.clone()));
            facts.push(display_host(&p.url));
            (
                Picture {
                    url: thumbnail_url(info),
                    icon: if info.max_height().is_some() { "video" } else { "audio" },
                    badge: if info.is_live() {
                        Some("Live".to_string())
                    } else {
                        info.duration.map(duration_text)
                    },
                },
                Heading {
                    title: info.title.clone().unwrap_or_else(|| p.url.clone()),
                    facts: facts.join(" · "),
                },
            )
        };

        // The address may name a video and the playlist around it.
        let scope: Option<Element> = match p.playlist.as_deref() {
            Some(around) => {
                let core = core.clone();
                Some(
                    Segmented::new(
                        vec![
                            Segment::new("This video", 116.0).icon("video"),
                            Segment::new(format!("Playlist · {}", around.entries.len()), 146.0).icon("playlist"),
                        ],
                        usize::from(p.whole_playlist),
                        move |index: usize| {
                            core.invoke_or_log(Command::DownloadVideoWholePlaylist { on: index == 1 });
                        },
                    )
                    .into_element(),
                )
            }
            None if p.playlist_request.is_some() => Some(
                rect()
                    .height(Size::px(34.0))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .padding(Gaps::new(0.0, 0.0, 0.0, 6.0))
                    .child(Spinner::new(14.0, theme.color(ThemeRole::Text)))
                    .child(
                        label()
                            .text("Looking at its playlist")
                            .font_size(12.0)
                            .color(theme.color(ThemeRole::TextMuted)),
                    )
                    .into_element(),
            ),
            None => None,
        };
        let choices: Element = if list {
            PlaylistChoices {
                panel: p.clone(),
                drafts: self.drafts,
                scope,
            }
            .into_element()
        } else {
            VideoChoices {
                panel: p.clone(),
                drafts: self.drafts,
                scope,
            }
            .into_element()
        };
        rect()
            .width(Size::fill())
            .spacing(TILE_GAP)
            .child(banner(picture, heading))
            .child(rect().key(list).width(Size::fill()).child(choices))
            .into_element()
    }
}

/// A length in words, for what nobody reads to the second: `48 min`, `31 h 5 min`.
fn long_length(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round().max(1.0) as u64;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_read_as_a_player_writes_them() {
        assert_eq!(duration_text(245.0), "4:05");
        assert_eq!(duration_text(3_721.0), "1:02:01");
        assert_eq!(long_length(20.0), "1 min");
        assert_eq!(long_length(2_880.0), "48 min");
        assert_eq!(long_length(7_200.0), "2 h");
        assert_eq!(long_length(111_900.0), "31 h 5 min");
    }
}
