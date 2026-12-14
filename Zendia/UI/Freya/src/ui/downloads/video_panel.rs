// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The video panel: resolving (a shimmer), then the quality picks with their sizes, every format, subtitles, a part,
//! post-processing, the file name it gets, and for a playlist its entries with ticks.

use crate::ui::core_view::{CoreView, use_core};
use crate::ui::downloads::icons::video_pick_icon;
use crate::ui::kit::{
    GlassPanel, IconButton, IconSize, KitCheckbox, KitChip, PopupPresence, Spinner, TextField, use_last_some,
};
use crate::ui::liquid_glass::Corners;
use crate::ui::settings::controls::{SettingsButton, SettingsToggleRow};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::format_bytes;
use zendia_browser_core::downloads::video::{VideoPanel, VideoPanelOptions, VideoPhase};
use zendia_download_protocol::video::options::{VideoOptions, template};

fn set_options(core: &CoreView, options: VideoOptions, folder: Option<String>) {
    core.invoke_or_log(Command::DownloadVideoSetOptions {
        options: Box::new(VideoPanelOptions { options, folder }),
    });
}

fn duration_text(secs: f64) -> String {
    let s = secs as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Grey bars that breathe while yt-dlp answers.
#[derive(Clone, PartialEq)]
struct Skeleton;

impl Component for Skeleton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let pulse = use_animation(|conf| {
            conf.on_creation(OnCreation::Run);
            conf.on_finish(OnFinish::reverse());
            AnimNum::new(0.3, 0.75)
                .duration(motion::LOADING_BAR_PASS)
                .function(Function::Sine)
                .ease(Ease::InOut)
        });
        let o = pulse.get().value();
        let bar = |w: f32, h: f32| {
            rect()
                .width(Size::px(w))
                .height(Size::px(h))
                .corner_radius(CornerRadius::new_all(h / 2.0))
                .background(theme.color(ThemeRole::TextMuted))
                .opacity(o)
                .into_element()
        };
        rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .spacing(14.0)
            .child(
                rect()
                    .width(Size::px(160.0))
                    .height(Size::px(90.0))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(theme.color(ThemeRole::TextMuted))
                    .opacity(o * 0.6),
            )
            .child(
                rect()
                    .spacing(9.0)
                    .child(bar(260.0, 12.0))
                    .child(bar(180.0, 10.0))
                    .child(bar(220.0, 10.0))
                    .child(bar(120.0, 10.0)),
            )
    }
}

#[derive(Clone, PartialEq)]
pub struct VideoPanelLayer;

impl Component for VideoPanelLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let panel = core.model().read().video_panel.clone();
        let is_open = panel.is_some();
        let shown = use_last_some(&panel);
        let mut formats_open = use_state(|| false);
        let mut from = use_state(String::new);
        let mut to = use_state(String::new);
        let mut folder = use_state(String::new);
        let mut limit = use_state(String::new);
        let mut for_request = use_state(|| 0u64);
        let mut seen_folder = use_state(String::new);
        let Some(p) = shown else {
            return rect().into_element();
        };
        // The folder field follows the panel's folder (it moves to Music when sound is picked) until it is edited.
        if *seen_folder.peek() != p.folder {
            if *folder.peek() == *seen_folder.peek() {
                folder.set(p.folder.clone());
            }
            seen_folder.set(p.folder.clone());
        }
        if *for_request.peek() != p.request_id {
            for_request.set(p.request_id);
            folder.set(p.folder.clone());
            seen_folder.set(p.folder.clone());
            limit.set(String::new());
            from.set(String::new());
            to.set(String::new());
            formats_open.set(false);
        }
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let close_core = core.clone();
        let close = move || {
            close_core.invoke_or_log(Command::DownloadVideoClose);
        };
        let close2 = close.clone();
        let header = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text(if matches!(p.phase, VideoPhase::Gallery { .. }) {
                        "Download Gallery"
                    } else {
                        "Download Video"
                    })
                    .font_size(15.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(text),
            )
            .child(
                IconButton::new("close", "Close")
                    .size(26.0)
                    .icon_size(IconSize::Regular)
                    .on_press(move |_| close()),
            );
        let body: Element = match &p.phase {
            VideoPhase::Resolving => rect()
                .width(Size::fill())
                .spacing(12.0)
                .child(Skeleton)
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .spacing(8.0)
                        .cross_align(Alignment::center())
                        .child(Spinner::new(14.0, theme.color(ThemeRole::Accent)))
                        .child(
                            label()
                                .font_size(12.0)
                                .color(muted)
                                .text(format!("Asking yt-dlp about {}", p.url)),
                        ),
                )
                .into_element(),
            VideoPhase::CheckingGallery => rect()
                .direction(Direction::Horizontal)
                .spacing(8.0)
                .cross_align(Alignment::center())
                .child(Spinner::new(14.0, theme.color(ThemeRole::Accent)))
                .child(
                    label()
                        .font_size(12.0)
                        .color(muted)
                        .text("No video here for yt-dlp; asking gallery-dl whether it is a gallery of pictures…"),
                )
                .into_element(),
            VideoPhase::Gallery { extractor } => gallery_body(&core, &theme, &p, extractor, folder, limit),
            VideoPhase::Preparing { helper } => {
                let progress = core.model().read().helpers.installing.get(helper).copied();
                let line = match progress {
                    Some((done, Some(total))) if total > 0 => {
                        format!("Getting {helper} ready (first time only)… {}%", done * 100 / total)
                    }
                    _ => format!("Getting {helper} ready (first time only)…"),
                };
                rect()
                    .width(Size::fill())
                    .spacing(12.0)
                    .child(Skeleton)
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .spacing(8.0)
                            .cross_align(Alignment::center())
                            .child(Spinner::new(14.0, theme.color(ThemeRole::Accent)))
                            .child(label().font_size(12.0).color(muted).text(line)),
                    )
                    .into_element()
            }
            VideoPhase::Failed { message } => {
                let helper = if message.contains("install gallery-dl") {
                    "gallery-dl"
                } else {
                    "yt-dlp"
                };
                let installing = core.model().read().helpers.installing.get(helper).copied();
                let install = (message.contains("not installed")
                    || message.contains("install gallery-dl")
                    || message.contains("could not be installed"))
                .then(|| {
                    if let Some((done, total)) = installing {
                        return rect()
                            .direction(Direction::Horizontal)
                            .spacing(8.0)
                            .cross_align(Alignment::center())
                            .child(Spinner::new(14.0, theme.color(ThemeRole::Accent)))
                            .child(label().font_size(12.0).color(muted).text(match total {
                                Some(t) if t > 0 => {
                                    format!("Installing {helper}, checking it… {}%", done * 100 / t)
                                }
                                _ => format!("Installing {helper}, checking it…"),
                            }))
                            .into_element();
                    }
                    let c = core.clone();
                    SettingsButton::new(format!("Install {helper}"), move |_| {
                        c.invoke_or_log(Command::DownloadHelpersInstall {
                            name: helper.into(),
                            version: None,
                        });
                    })
                    .primary(true)
                    .into_element()
                });
                rect()
                    .width(Size::fill())
                    .spacing(10.0)
                    .child(
                        label()
                            .width(Size::fill())
                            .font_size(12.5)
                            .color(theme.color(ThemeRole::Danger))
                            .text(message.clone()),
                    )
                    .maybe_child(install)
                    .into_element()
            }
            VideoPhase::Ready => ready_body(&core, &theme, &p, formats_open, from, to, folder),
        };
        let start_core = core.clone();
        let later_core = core.clone();
        let ready = matches!(p.phase, VideoPhase::Ready | VideoPhase::Gallery { .. });
        let footer = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .main_align(Alignment::End)
            .spacing(8.0)
            .child(SettingsButton::new("Cancel", move |_| close2()))
            .child(
                SettingsButton::new("Later", move |_| {
                    later_core.invoke_or_log(Command::DownloadVideoStart { later: true });
                })
                .disabled(!ready),
            )
            .child(
                SettingsButton::new("Download", move |_| {
                    start_core.invoke_or_log(Command::DownloadVideoStart { later: false });
                })
                .primary(true)
                .disabled(!ready),
            );
        let card = GlassPanel::new()
            .width(Size::px(620.0))
            .padding(Gaps::new_all(20.0))
            .spacing(14.0)
            .child(header)
            .child(
                rect()
                    .width(Size::fill())
                    .key(match p.phase {
                        VideoPhase::Resolving => 0,
                        VideoPhase::Ready => 1,
                        VideoPhase::Failed { .. } => 2,
                        VideoPhase::CheckingGallery => 3,
                        VideoPhase::Gallery { .. } => 4,
                        VideoPhase::Preparing { .. } => 5,
                    })
                    .child(body),
            )
            .child(footer);
        let esc = core.clone();
        PopupPresence::centered(is_open)
            .open_seq(p.request_id)
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .backdrop_color(Color::from_argb(90, 0, 0, 0))
            .on_backdrop_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_escape(move |_| {
                esc.invoke_or_log(Command::DownloadVideoClose);
            })
            .child(
                rect()
                    .a11y_role(AccessibilityRole::Dialog)
                    .a11y_alt("Download video")
                    .max_width(Size::percent(94.0))
                    .max_height(Size::percent(92.0))
                    .child(card),
            )
            .into_element()
    }
}

/// The panel once yt-dlp answered: when the address names a video inside a playlist (a YouTube Mix), a choice between
/// the video (first) and the whole playlist sits above it.
/// Where a playlist's entries go: "Saved in Music/Mix - Rumah Ke Rumah, numbered 001, 002, …".
fn playlist_destination(
    core: &CoreView,
    p: &VideoPanel,
    info: &zendia_download_protocol::video::info::VideoInfo,
) -> String {
    let sorted = core.model().read().download_prefs.general.sort_into_folders;
    let base = std::path::Path::new(&p.folder)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.folder.clone());
    if !sorted {
        return format!("Saved in {base}");
    }
    let name = zendia_browser_core::downloads::video::folder_name(info.title.as_deref().unwrap_or("Playlist"));
    if p.options.filesystem.output.is_some() {
        return format!("Saved in {base}/{name}");
    }
    let width = info.entries.len().to_string().len().max(2);
    format!("Saved in {base}/{name}, numbered {:0width$}, {:0width$}, …", 1, 2)
}

fn ready_body(
    core: &CoreView,
    theme: &crate::ui::theme::ResolvedTheme,
    p: &VideoPanel,
    formats_open: State<bool>,
    from: State<String>,
    to: State<String>,
    folder: State<String>,
) -> Element {
    let body = shown_body(core, theme, p, formats_open, from, to, folder);
    let Some(list) = p.playlist.as_deref() else {
        return body;
    };
    let (video_core, list_core) = (core.clone(), core.clone());
    let scope = rect()
        .direction(Direction::Horizontal)
        .spacing(6.0)
        .child(
            KitChip::new("This video")
                .selected(!p.whole_playlist)
                .on_press(move |_| {
                    video_core.invoke_or_log(Command::DownloadVideoWholePlaylist { on: false });
                }),
        )
        .child(
            KitChip::new(format!(
                "Whole playlist · {} {}",
                list.entries.len(),
                if list.entries.len() == 1 { "entry" } else { "entries" }
            ))
            .selected(p.whole_playlist)
            .on_press(move |_| {
                list_core.invoke_or_log(Command::DownloadVideoWholePlaylist { on: true });
            }),
        );
    rect()
        .width(Size::fill())
        .spacing(12.0)
        .child(scope)
        .child(body)
        .into_element()
}

fn shown_body(
    core: &CoreView,
    theme: &crate::ui::theme::ResolvedTheme,
    p: &VideoPanel,
    mut formats_open: State<bool>,
    from: State<String>,
    to: State<String>,
    folder: State<String>,
) -> Element {
    let text = theme.color(ThemeRole::Text);
    let muted = theme.color(ThemeRole::TextMuted);
    let Some(info) = p.info.as_deref() else {
        return rect().into_element();
    };
    let field = |draft: State<String>, placeholder: &str, width: Size| {
        rect()
            .width(width)
            .height(Size::px(30.0))
            .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
            .corner_radius(CornerRadius::new_all(7.0))
            .background(theme.color(ThemeRole::Hover))
            .main_align(Alignment::center())
            .font_size(12.0)
            .child(
                TextField::new(draft)
                    .placeholder(placeholder.to_string())
                    .width(Size::fill())
                    .background(Color::TRANSPARENT)
                    .focus_background(Color::TRANSPARENT)
                    .color(text)
                    .placeholder_color(muted),
            )
            .into_element()
    };
    if info.is_playlist() {
        let rows: Vec<Element> = info
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let c = core.clone();
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(KitCheckbox::new(p.ticked.contains(&i)).on_toggle(move |_: bool| {
                        c.invoke_or_log(Command::DownloadVideoToggleEntry { index: i as u64 });
                    }))
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .font_size(12.5)
                            .color(text)
                            .text(e.title.clone().unwrap_or_else(|| e.url.clone().unwrap_or_default())),
                    )
                    .child(
                        label()
                            .font_size(11.0)
                            .color(muted)
                            .text(e.duration.map(duration_text).unwrap_or_default()),
                    )
                    .into_element()
            })
            .collect();
        let all = p.ticked.len() == info.entries.len();
        let tick_core = core.clone();
        return rect()
            .width(Size::fill())
            .spacing(8.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .font_size(13.5)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(text)
                            .text(format!(
                                "{} · {} of {} ticked",
                                info.title.clone().unwrap_or_else(|| "Playlist".into()),
                                p.ticked.len(),
                                info.entries.len()
                            )),
                    )
                    .child(
                        KitChip::new(if all { "Tick none" } else { "Tick all" }).on_press(move |_| {
                            tick_core.invoke_or_log(Command::DownloadVideoTickAll { on: !all });
                        }),
                    ),
            )
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::px((info.entries.len() as f32 * 26.0).clamp(26.0, 300.0)))
                    .child(rect().width(Size::fill()).spacing(4.0).children(rows)),
            )
            .child(
                label()
                    .width(Size::fill())
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .font_size(11.5)
                    .color(muted)
                    .text(playlist_destination(core, p, info)),
            )
            .into_element();
    }
    // Title and facts.
    let facts = [
        info.uploader.clone().or(info.channel.clone()),
        info.duration.map(duration_text),
        info.max_height().map(|h| format!("up to {h}p")),
        info.is_live().then(|| "live".to_string()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let title = rect()
        .width(Size::fill())
        .spacing(3.0)
        .child(
            label()
                .width(Size::fill())
                .max_lines(2)
                .text_overflow(TextOverflow::Ellipsis)
                .font_size(14.0)
                .font_weight(FontWeight::SEMI_BOLD)
                .color(text)
                .text(info.title.clone().unwrap_or_else(|| p.url.clone())),
        )
        .child(label().font_size(11.5).color(muted).text(facts));
    // Picks with their size; the size of the chosen one is shown large.
    let chips: Vec<Element> = p
        .picks
        .iter()
        .filter(|k| k.available)
        .map(|k| {
            let c = core.clone();
            let id = k.id.clone();
            KitChip::new(match k.estimate {
                Some(b) => format!("{} · {}", k.label, format_bytes(b)),
                None => k.label.clone(),
            })
            .icon(video_pick_icon(&k.id))
            .selected(p.format.is_none() && p.pick == k.id)
            .on_press(move |_| {
                c.invoke_or_log(Command::DownloadVideoPick { pick: id.clone() });
            })
            .into_element()
        })
        .collect();
    // Rows of four: a wrapped row squeezes its last chip until the label breaks.
    let mut chips = chips.into_iter().peekable();
    let mut chip_rows: Vec<Element> = Vec::new();
    while chips.peek().is_some() {
        let row: Vec<Element> = chips.by_ref().take(4).collect();
        chip_rows.push(
            rect()
                .direction(Direction::Horizontal)
                .spacing(6.0)
                .children(row)
                .into_element(),
        );
    }
    // Every format.
    let table: Option<Element> = (*formats_open.read()).then(|| {
        let rows: Vec<Element> = info
            .formats
            .iter()
            .rev()
            .map(|f| {
                let c = core.clone();
                let id = f.format_id.clone();
                let chosen = p.format.as_deref() == Some(&f.format_id);
                let kind = match (f.has_video(), f.has_audio()) {
                    (true, true) => "video+audio",
                    (true, false) => "video",
                    (false, true) => "audio",
                    _ => "other",
                };
                let res = f
                    .height
                    .map(|h| format!("{h}p"))
                    .or(f.abr.map(|a| format!("{a:.0}k")))
                    .unwrap_or_default();
                crate::ui::kit::PressWrap::new(Corners::Fixed(5.0))
                    .width(Size::fill())
                    // Lifts into glass while pressed, sized to the row (LiquidGlassEverywhere.md).
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .spacing(8.0)
                            .padding(Gaps::new(3.0, 6.0, 3.0, 6.0))
                            .corner_radius(CornerRadius::new_all(5.0))
                            .background(if chosen {
                                theme.color(ThemeRole::Hover)
                            } else {
                                Color::TRANSPARENT
                            })
                            .on_press(move |_| {
                                c.invoke_or_log(Command::DownloadVideoFormat {
                                    format: Some(id.clone()),
                                });
                            })
                            .child(
                                label()
                                    .width(Size::px(70.0))
                                    .font_size(11.5)
                                    .color(text)
                                    .text(f.format_id.clone()),
                            )
                            .child(
                                label()
                                    .width(Size::px(48.0))
                                    .font_size(11.5)
                                    .color(muted)
                                    .text(f.ext.clone().unwrap_or_default()),
                            )
                            .child(label().width(Size::px(80.0)).font_size(11.5).color(muted).text(kind))
                            .child(label().width(Size::px(60.0)).font_size(11.5).color(muted).text(res))
                            .child(
                                label()
                                    .width(Size::flex(1.0))
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .font_size(11.5)
                                    .color(muted)
                                    .text(
                                        f.vcodec
                                            .clone()
                                            .filter(|v| v != "none")
                                            .or(f.acodec.clone())
                                            .unwrap_or_default(),
                                    ),
                            )
                            .child(
                                label()
                                    .font_size(11.5)
                                    .color(muted)
                                    .text(f.estimated_size(info.duration).map(format_bytes).unwrap_or_default()),
                            ),
                    )
                    .into_element()
            })
            .collect();
        ScrollView::new()
            .width(Size::fill())
            .height(Size::px(180.0))
            .child(rect().width(Size::fill()).spacing(1.0).children(rows))
            .into_element()
    });
    // Subtitles.
    let langs = info.subtitle_languages();
    let subs: Vec<Element> = langs
        .iter()
        .take(12)
        .map(|(lang, auto)| {
            let (c, o, l) = (core.clone(), p.options.clone(), lang.clone());
            let on = p.options.subtitles.langs.contains(lang);
            KitChip::new(if *auto { format!("{lang} (auto)") } else { lang.clone() })
                .selected(on)
                .on_press(move |_| {
                    let mut o = o.clone();
                    if on {
                        o.subtitles.langs.retain(|x| *x != l);
                    } else {
                        o.subtitles.langs.push(l.clone());
                    }
                    o.subtitles.write = !o.subtitles.langs.is_empty();
                    o.subtitles.embed = o.subtitles.write;
                    set_options(&c, o, None);
                })
                .into_element()
        })
        .collect();
    let toggle = |title: &'static str, value: bool, set: fn(&mut VideoOptions, bool)| {
        let (c, o) = (core.clone(), p.options.clone());
        SettingsToggleRow::new(title, value, move |v: bool| {
            let mut o = o.clone();
            set(&mut o, v);
            set_options(&c, o, None);
        })
        .key(title)
        .into_element()
    };
    let chosen_pick = p.picks.iter().find(|k| k.id == p.pick);
    let ext = p
        .options
        .format
        .merge_output_format
        .clone()
        .filter(|_| p.format.is_none() && chosen_pick.is_none_or(|k| k.extract_audio.is_none()))
        .or_else(|| {
            p.format
                .as_ref()
                .and_then(|id| info.formats.iter().find(|f| &f.format_id == id))
                .map(|f| f.ext.clone().unwrap_or_else(|| "mp4".into()))
        })
        .or_else(|| chosen_pick.and_then(|k| k.ext.clone()))
        .unwrap_or_else(|| "mp4".into());
    let name = template::preview(
        p.options.filesystem.output.as_deref().unwrap_or(template::CLEAN_NAME),
        info,
        &ext,
        None,
    );
    let (part_core, part_opts) = (core.clone(), p.options.clone());
    let (folder_core, folder_opts) = (core.clone(), p.options.clone());
    rect()
        .width(Size::fill())
        .spacing(10.0)
        .child(title)
        .child(rect().width(Size::fill()).spacing(6.0).children(chip_rows))
        .child(
            KitChip::new(if *formats_open.read() {
                "Hide formats"
            } else {
                "Every format…"
            })
            .on_press(move |_| {
                let open = *formats_open.peek();
                formats_open.set(!open);
            }),
        )
        .maybe_child(table)
        .maybe_child((!subs.is_empty()).then(|| {
            rect()
                .width(Size::fill())
                .spacing(5.0)
                .child(label().font_size(11.5).color(muted).text("Subtitles"))
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::wrap_spacing(5.0))
                        .spacing(5.0)
                        .children(subs),
                )
                .into_element()
        }))
        .child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(6.0)
                .child(
                    label()
                        .width(Size::flex(1.0))
                        .font_size(11.5)
                        .color(muted)
                        .text(format!(
                            "A part only{}",
                            if info.chapters.is_empty() {
                                String::new()
                            } else {
                                format!(" ({} chapters)", info.chapters.len())
                            }
                        )),
                )
                .child(field(from, "from 1:30", Size::px(90.0)))
                .child(field(to, "to 2:45", Size::px(90.0)))
                .child(KitChip::new("Set").on_press(move |_| {
                    let mut o = part_opts.clone();
                    let (a, b) = (from.peek().trim().to_string(), to.peek().trim().to_string());
                    o.download.sections = if a.is_empty() && b.is_empty() {
                        Vec::new()
                    } else {
                        vec![format!(
                            "*{}-{}",
                            if a.is_empty() { "0" } else { &a },
                            if b.is_empty() { "inf" } else { &b }
                        )]
                    };
                    set_options(&part_core, o, None);
                })),
        )
        .child(toggle("Embed chapters", p.options.post.embed_chapters, |o, v| {
            o.post.embed_chapters = v
        }))
        .child(toggle(
            "Embed the thumbnail as cover",
            p.options.post.embed_thumbnail,
            |o, v| o.post.embed_thumbnail = v,
        ))
        .child(toggle(
            "Skip sponsor segments (SponsorBlock)",
            !p.options.sponsorblock.remove.is_empty(),
            |o, v| {
                o.sponsorblock.remove = if v { vec!["sponsor".into()] } else { Vec::new() };
            },
        ))
        .child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(6.0)
                .child(field(folder, "folder", Size::flex(1.0)))
                .child(KitChip::new("Use folder").on_press(move |_| {
                    set_options(&folder_core, folder_opts.clone(), Some(folder.peek().clone()));
                })),
        )
        .child(
            label()
                .width(Size::fill())
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .font_size(11.5)
                .color(muted)
                .text(format!("Saved as {name}")),
        )
        .into_element()
}

/// A gallery gallery-dl reads: where its folder goes, and how many files at most.
fn gallery_body(
    core: &CoreView,
    theme: &crate::ui::theme::ResolvedTheme,
    p: &VideoPanel,
    extractor: &str,
    folder: State<String>,
    limit: State<String>,
) -> Element {
    let text = theme.color(ThemeRole::Text);
    let muted = theme.color(ThemeRole::TextMuted);
    let field = |draft: State<String>, placeholder: &str, width: Size| {
        rect()
            .width(width)
            .height(Size::px(30.0))
            .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
            .corner_radius(CornerRadius::new_all(7.0))
            .background(theme.color(ThemeRole::Hover))
            .main_align(Alignment::center())
            .font_size(12.0)
            .child(
                TextField::new(draft)
                    .placeholder(placeholder.to_string())
                    .width(Size::fill())
                    .background(Color::TRANSPARENT)
                    .focus_background(Color::TRANSPARENT)
                    .color(text)
                    .placeholder_color(muted),
            )
            .into_element()
    };
    let name = zendia_browser_core::downloads::video::gallery_name(&p.url);
    let (folder_core, folder_opts) = (core.clone(), p.options.clone());
    let limit_core = core.clone();
    rect()
        .width(Size::fill())
        .spacing(10.0)
        .child(
            label()
                .font_size(14.0)
                .font_weight(FontWeight::SEMI_BOLD)
                .color(text)
                .text("gallery-dl can download this gallery's pictures"),
        )
        .child(
            label()
                .font_size(11.5)
                .color(muted)
                .text(format!("Read by gallery-dl's {extractor} extractor · {}", p.url)),
        )
        .child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(6.0)
                .child(
                    label()
                        .width(Size::px(90.0))
                        .font_size(12.0)
                        .color(muted)
                        .text("Save to"),
                )
                .child(field(folder, "folder", Size::flex(1.0)))
                .child(KitChip::new("Use folder").on_press(move |_| {
                    set_options(&folder_core, folder_opts.clone(), Some(folder.peek().clone()));
                })),
        )
        .child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(6.0)
                .child(
                    label()
                        .width(Size::px(90.0))
                        .font_size(12.0)
                        .color(muted)
                        .text("Files at most"),
                )
                .child(field(limit, "all", Size::px(110.0)))
                .child(KitChip::new("Set").on_press(move |_| {
                    limit_core.invoke_or_log(Command::DownloadVideoGalleryLimit {
                        limit: limit.peek().trim().parse().ok(),
                    });
                }))
                .child(
                    label()
                        .width(Size::flex(1.0))
                        .font_size(11.5)
                        .color(muted)
                        .text(match p.gallery_limit {
                            Some(n) => format!("the first {n} the site lists (on most sites the newest)"),
                            None => "every file in the gallery".to_string(),
                        }),
                ),
        )
        .child(label().width(Size::fill()).font_size(11.5).color(muted).text(format!(
            "The pictures go into their own folder, \"{name}\". Starting it again later fetches only the new ones."
        )))
        .into_element()
}
