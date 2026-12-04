// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! A preview of yt-dlp's output template for a resolved video, as the panel shows it while the template is edited.
//! It covers the common forms: `%(field)s`, `%(field)d` with a width (`%(playlist_index)03d`), alternatives
//! (`%(uploader,channel)s`) and defaults (`%(album|Unknown)s`). Unknown fields print `NA`, as yt-dlp does.

use crate::video::info::VideoInfo;

/// The value of `field` for `info` (and `ext`, `playlist_index` given separately).
fn field(info: &VideoInfo, name: &str, ext: &str, playlist_index: Option<u64>) -> Option<String> {
    Some(match name {
        "id" => info.id.clone()?,
        "title" | "fulltitle" => info.title.clone()?,
        "ext" => ext.to_string(),
        "uploader" => info.uploader.clone()?,
        "channel" => info.channel.clone()?,
        "upload_date" => info.upload_date.clone()?,
        "extractor" => info.extractor.clone()?,
        "extractor_key" => info.extractor_key.clone()?,
        "duration" => format!("{}", info.duration? as u64),
        "height" => info.max_height()?.to_string(),
        "playlist_index" => playlist_index?.to_string(),
        "webpage_url" => info.webpage_url.clone()?,
        _ => return None,
    })
}

/// A video's file name when no template is set: its title alone (a clash gets " (2)", like any download).
pub const CLEAN_NAME: &str = "%(title)s.%(ext)s";

/// The file name `template` gives for `info`.
pub fn preview(template: &str, info: &VideoInfo, ext: &str, playlist_index: Option<u64>) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(at) = rest.find("%(") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        let Some(close) = after.find(')') else {
            out.push_str(&rest[at..]);
            return out;
        };
        let inner = &after[..close];
        // The conversion: optional width digits, then a letter.
        let tail = &after[close + 1..];
        let spec_len = tail.chars().take_while(|c| c.is_ascii_digit()).count();
        let conv = tail[spec_len..].chars().next().unwrap_or('s');
        let width: usize = tail[..spec_len].parse().unwrap_or(0);
        let (names, default) = match inner.split_once('|') {
            Some((n, d)) => (n, Some(d)),
            None => (inner, None),
        };
        let value = names
            .split(',')
            .find_map(|n| field(info, n.trim(), ext, playlist_index))
            .or_else(|| default.map(str::to_string))
            .unwrap_or_else(|| "NA".to_string());
        let value = if conv == 'd' {
            format!("{:0width$}", value.parse::<u64>().unwrap_or(0))
        } else {
            value
        };
        // yt-dlp keeps names usable as files: no path separators from values.
        out.push_str(&value.replace(['/', '\\'], "_"));
        rest = &tail[spec_len + conv.len_utf8().min(tail.len() - spec_len)..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_templates_preview() {
        let info = VideoInfo {
            id: Some("abc".into()),
            title: Some("A/B talk".into()),
            uploader: None,
            channel: Some("Chan".into()),
            upload_date: Some("20261201".into()),
            ..VideoInfo::default()
        };
        assert_eq!(
            preview("%(title)s [%(id)s].%(ext)s", &info, "mp4", None),
            "A_B talk [abc].mp4"
        );
        assert_eq!(
            preview("%(playlist_index)03d - %(title)s", &info, "mp4", Some(7)),
            "007 - A_B talk"
        );
        assert_eq!(
            preview("%(uploader,channel)s/%(album|Singles)s", &info, "m4a", None),
            "Chan/Singles"
        );
        assert_eq!(preview("%(nope)s.%(ext)s", &info, "webm", None), "NA.webm");
        assert_eq!(preview("plain name", &info, "mp4", None), "plain name");
    }
}
