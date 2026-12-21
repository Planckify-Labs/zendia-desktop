// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Settings -> Downloads -> Helpers (yt-dlp, ffmpeg, a JavaScript runtime, gallery-dl, 7-Zip: versions, installs,
//! updates, own copies) and Video (the defaults of every video download, by yt-dlp's option groups).

use super::settings::{buttons_row, note, text_row};
use crate::ui::core_view::{CoreView, use_core};
use crate::ui::kit::KitChip;
use crate::ui::settings::controls::{
    SettingsButton, SettingsChoiceRow, SettingsPalette, SettingsToggleRow, settings_card, subsection_heading,
};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::format_bytes;
use zendia_browser_core::downloads::video::VideoPrefs;
use zendia_download_protocol::video::options::VideoOptions;

fn commit(core: &CoreView, prefs: Box<VideoPrefs>) {
    core.invoke_or_log(Command::DownloadPrefsSetVideo { prefs });
}

#[derive(Clone, PartialEq)]
pub(super) struct HelpersPage;

impl Component for HelpersPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let (helpers, prefs) = {
            let m = core.model().read();
            (m.helpers.clone(), m.download_prefs.video.clone())
        };
        let mut own_draft = use_state(String::new);
        let mut own_for = use_state(|| "yt-dlp".to_string());
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let rows: Vec<Element> = helpers
            .helpers
            .iter()
            .map(|h| {
                let installing = helpers.installing.get(&h.name).copied();
                let installable = ["yt-dlp", "ffmpeg", "deno", "gallery-dl"].contains(&h.name.as_str());
                let (c_inst, c_back) = (core.clone(), core.clone());
                let name = h.name.clone();
                let name2 = h.name.clone();
                let latest = h.latest.clone();
                let status = match (&h.version, &h.source) {
                    (Some(v), Some(src)) => format!("{v} · {src}"),
                    (None, Some(src)) => format!("found · {src}"),
                    _ => "not found".to_string(),
                };
                let action: Option<Element> = if let Some((done, total)) = installing {
                    Some(
                        label()
                            .font_size(11.5)
                            .color(muted)
                            .text(match total {
                                Some(t) if t > 0 => format!("Installing {}%", done * 100 / t),
                                _ => format!("Installing {}", format_bytes(done)),
                            })
                            .into_element(),
                    )
                } else if installable {
                    let label_text = if latest.is_some() {
                        "Update"
                    } else if h.source.as_deref() == Some("managed") {
                        "Reinstall"
                    } else {
                        "Install"
                    };
                    Some(
                        KitChip::new(label_text)
                            .on_press(move |_| {
                                c_inst.invoke_or_log(Command::DownloadHelpersInstall {
                                    name: name.clone(),
                                    version: latest.clone(),
                                });
                            })
                            .into_element(),
                    )
                } else {
                    None
                };
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .spacing(2.0)
                            .child(
                                label()
                                    .font_size(13.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(text)
                                    .text(h.name.clone()),
                            )
                            .child(
                                label()
                                    .font_size(11.5)
                                    .color(muted)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .text(status),
                            )
                            .maybe_child(h.path.clone().map(|p| {
                                label()
                                    .font_size(10.5)
                                    .color(muted)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .text(p)
                                    .into_element()
                            }))
                            .maybe_child(helpers.notes.get(&h.name).cloned().map(|n| {
                                label()
                                    .font_size(11.0)
                                    .color(theme.color(ThemeRole::Accent))
                                    .text(n)
                                    .into_element()
                            })),
                    )
                    .maybe_child(h.previous.clone().map(|prev| {
                        KitChip::new(format!("Back to {prev}"))
                            .on_press(move |_| {
                                c_back.invoke_or_log(Command::DownloadHelpersRollBack { name: name2.clone() });
                            })
                            .into_element()
                    }))
                    .maybe_child(action)
                    .into_element()
            })
            .collect();
        let toggle = |title: &'static str,
                      desc: &'static str,
                      value: bool,
                      key: &'static str,
                      set: fn(&mut VideoPrefs, bool)| {
            let (core, base) = (core.clone(), prefs.clone());
            SettingsToggleRow::new(title, value, move |v: bool| {
                let mut p = base.clone();
                set(&mut p, v);
                commit(&core, p);
            })
            .description(desc)
            .key(key)
            .into_element()
        };
        let (c_check, c_refresh, c_own) = (core.clone(), core.clone(), core.clone());
        let choices: Vec<(String, String)> = ["yt-dlp", "ffmpeg", "ffprobe", "deno", "node", "gallery-dl", "7z"]
            .iter()
            .map(|n| (n.to_string(), n.to_string()))
            .collect();
        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(settings_card({
                let mut v = vec![subsection_heading(
                    "Programs for video and galleries",
                    Some("Zendia installs pinned, verified copies; your own or the system's are used when present."),
                )];
                v.extend(rows);
                v.push(buttons_row(vec![
                    SettingsButton::new("Look again", move |_| {
                        c_refresh.invoke_or_log(Command::DownloadHelpersRefresh);
                    })
                    .into_element(),
                    SettingsButton::new("Check for a newer yt-dlp", move |_| {
                        c_check.invoke_or_log(Command::DownloadHelpersCheckUpdates);
                    })
                    .into_element(),
                ]));
                v.push(note("yt-dlp updates are checked against the signature of yt-dlp's own checksum file; others against the digests Zendia ships."));
                v
            }))
            .child(settings_card(vec![
                subsection_heading("Your own copies", None),
                SettingsChoiceRow::new("Program", own_for.read().clone(), choices, move |v: String| own_for.set(v))
                    .key("own-for")
                    .into_element(),
                text_row(
                    "Path",
                    Some("Leave empty to use Zendia's or the system's."),
                    own_draft,
                    if cfg!(target_os = "windows") {
                        r"C:\Tools\yt-dlp.exe"
                    } else {
                        "/usr/local/bin/yt-dlp"
                    },
                    false,
                    palette,
                ),
                buttons_row(vec![
                    SettingsButton::new("Use it", move |_| {
                        let path = own_draft.peek().trim().to_string();
                        c_own.invoke_or_log(Command::DownloadHelpersSetOwn {
                            name: own_for.peek().clone(),
                            path: (!path.is_empty()).then_some(path),
                        });
                        own_draft.set(String::new());
                    })
                    .into_element(),
                ]),
            ]))
            .child(settings_card(vec![
                toggle(
                    "Install and update helpers by themselves",
                    "yt-dlp, ffmpeg and a JavaScript runtime when missing, gallery-dl when a gallery needs it; each checked before use.",
                    prefs.auto_install,
                    "vid-auto",
                    |p, v| p.auto_install = v,
                ),
                toggle("Check for a newer yt-dlp every day", "Sites change; yt-dlp follows them often.", prefs.check_updates, "vid-upd", |p, v| p.check_updates = v),
                toggle(
                    "Fetch streams with Zendia's engine",
                    "Faster, with several connections; yt-dlp still downloads what needs its post-processing.",
                    prefs.use_engine,
                    "vid-engine",
                    |p, v| p.use_engine = v,
                ),
                toggle(
                    "Send the site's cookies from the browser",
                    "For videos you can watch signed in; written to a private file for that run only.",
                    prefs.browser_cookies,
                    "vid-cookies",
                    |p, v| p.browser_cookies = v,
                ),
            ]))
            .into_element()
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct VideoPage;

impl Component for VideoPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let prefs = core.model().read().download_prefs.video.clone();
        let o = prefs.defaults.clone();
        let mut output = use_state(String::new);
        let mut sub_langs = use_state(String::new);
        let mut rate = use_state(String::new);
        let mut fragments = use_state(String::new);
        let mut synced = use_state(|| None::<VideoOptions>);
        if synced.peek().as_ref() != Some(&o) {
            synced.set(Some(o.clone()));
            output.set(o.filesystem.output.clone().unwrap_or_default());
            sub_langs.set(o.subtitles.langs.join(","));
            rate.set(o.download.limit_rate.clone().unwrap_or_default());
            fragments.set(
                o.download
                    .concurrent_fragments
                    .map(|n| n.to_string())
                    .unwrap_or_default(),
            );
        }
        let toggle = |title: &'static str, value: bool, key: &'static str, set: fn(&mut VideoOptions, bool)| {
            let (core, base) = (core.clone(), prefs.clone());
            SettingsToggleRow::new(title, value, move |v: bool| {
                let mut p = base.clone();
                set(&mut p.defaults, v);
                commit(&core, p);
            })
            .key(key)
            .into_element()
        };
        let (c_pick, p_pick) = (core.clone(), prefs.clone());
        let (c_save, p_save) = (core.clone(), prefs.clone());
        let picks: Vec<(String, String)> = [
            "best", "2160p", "1440p", "1080p", "720p", "480p", "audio", "mp3", "m4a", "opus",
        ]
        .iter()
        .map(|p| (p.to_string(), p.to_string()))
        .collect();
        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(settings_card(vec![
                subsection_heading("Format", Some("What a new video starts with; the video panel changes it per download.")),
                SettingsChoiceRow::new("Quality", prefs.pick.clone(), picks, move |v: String| {
                    let mut p = p_pick.clone();
                    p.pick = v;
                    commit(&c_pick, p);
                })
                .key("vid-pick")
                .into_element(),
                toggle("Prefer free formats (WebM, Opus)", o.format.prefer_free, "f-free", |o, v| o.format.prefer_free = v),
                toggle("Check that formats can be downloaded", o.format.check_formats, "f-check", |o, v| o.format.check_formats = v),
            ]))
            .child(settings_card(vec![
                subsection_heading("Subtitles", None),
                toggle("Download subtitles", o.subtitles.write, "s-write", |o, v| o.subtitles.write = v),
                toggle("Also automatic captions", o.subtitles.write_auto, "s-auto", |o, v| o.subtitles.write_auto = v),
                toggle("Embed them in the video", o.subtitles.embed, "s-embed", |o, v| o.subtitles.embed = v),
                text_row("Languages", Some("Comma separated, like en,de or all"), sub_langs, "en", false, palette),
            ]))
            .child(settings_card(vec![
                subsection_heading("Post-processing", None),
                toggle("Embed the thumbnail", o.post.embed_thumbnail, "p-thumb", |o, v| o.post.embed_thumbnail = v),
                toggle("Embed metadata", o.post.embed_metadata, "p-meta", |o, v| o.post.embed_metadata = v),
                toggle("Embed chapters", o.post.embed_chapters, "p-chap", |o, v| o.post.embed_chapters = v),
                toggle("Split by chapters", o.post.split_chapters, "p-split", |o, v| o.post.split_chapters = v),
                toggle("Remove sponsor segments (SponsorBlock)", !o.sponsorblock.remove.is_empty(), "sb", |o, v| {
                    o.sponsorblock.remove = if v { vec!["sponsor".into()] } else { Vec::new() }
                }),
                toggle("Mark all SponsorBlock segments as chapters", !o.sponsorblock.mark.is_empty(), "sb-mark", |o, v| {
                    o.sponsorblock.mark = if v { vec!["all".into()] } else { Vec::new() }
                }),
            ]))
            .child(settings_card(vec![
                subsection_heading("Download and files", None),
                text_row("File name", Some("yt-dlp's output template, like %(title)s [%(id)s].%(ext)s. Empty: the title alone."), output, "%(title)s.%(ext)s", false, palette),
                text_row("Speed limit", Some("Like 2M; empty for none"), rate, "", false, palette),
                text_row("Fragments at once", Some("For HLS and DASH"), fragments, "4", false, palette),
                toggle("Record live streams from their start", o.general.live_from_start, "g-live", |o, v| o.general.live_from_start = v),
                toggle("Write the description", o.filesystem.write_description, "fs-desc", |o, v| o.filesystem.write_description = v),
                toggle("Write the info JSON", o.filesystem.write_info_json, "fs-json", |o, v| o.filesystem.write_info_json = v),
                toggle("Restrict file names to ASCII", o.filesystem.restrict_filenames, "fs-ascii", |o, v| o.filesystem.restrict_filenames = v),
                toggle("Keep the server's file date", o.filesystem.mtime, "fs-mtime", |o, v| o.filesystem.mtime = v),
                buttons_row(vec![
                    SettingsButton::new("Save", move |_| {
                        let mut p = p_save.clone();
                        let t = output.peek().trim().to_string();
                        p.defaults.filesystem.output = (!t.is_empty()).then_some(t);
                        p.defaults.subtitles.langs =
                            sub_langs.peek().split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                        let r = rate.peek().trim().to_string();
                        p.defaults.download.limit_rate = (!r.is_empty()).then_some(r);
                        p.defaults.download.concurrent_fragments = fragments.peek().trim().parse().ok();
                        commit(&c_save, p);
                    })
                    .into_element(),
                ]),
                note("Every other yt-dlp option is part of each download's settings; the risky ones (running programs, local files, no certificate checks) always ask first."),
            ]))
            .into_element()
    }
}
