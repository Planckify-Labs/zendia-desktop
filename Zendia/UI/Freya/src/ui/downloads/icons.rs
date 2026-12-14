/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Icon mappings for download file types, categories, and video quality / audio format picks.
//!
//! Every returned name is a canonical interface meaning from `Meta/icons/interface.py` (`IconGuide.md`, section 9).

use crate::ui::theme::ThemeRole;
use zendia_browser_core::downloads::{DownloadFileGroup, extension_of};
use zendia_browser_core::model::DownloadKind;

/// Interface icon and semantic colour role for a download entry based on its kind and filename extension.
pub fn download_file_icon(filename: &str, kind: DownloadKind) -> (&'static str, ThemeRole) {
    if kind == DownloadKind::Torrent {
        return ("torrent", ThemeRole::Accent);
    }

    match extension_of(filename).as_str() {
        // Documents & structured files
        "pdf" => ("file-pdf", ThemeRole::Text),
        "xls" | "xlsx" | "ods" | "csv" | "tsv" | "numbers" => ("file-spreadsheet", ThemeRole::Text),
        "ppt" | "pptx" | "odp" | "key" => ("file-presentation", ThemeRole::Text),
        "epub" | "mobi" | "azw" | "azw3" | "fb2" | "djvu" => ("file-ebook", ThemeRole::Text),
        "doc" | "docx" | "odt" | "rtf" | "txt" | "md" | "pages" => ("document", ThemeRole::Text),

        // Media: images, video, audio formats, subtitles
        "jpg" | "jpeg" | "jpe" | "png" | "gif" | "webp" | "avif" | "bmp" | "ico" | "icns" | "svg" | "heic" | "heif"
        | "jxl" | "tif" | "tiff" | "cr2" | "cr3" | "nef" | "arw" | "dng" | "raf" | "orf" | "rw2" | "raw" => {
            ("image", ThemeRole::Accent)
        }
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "avi" | "wmv" | "flv" | "mpg" | "mpeg" | "mpe" | "3gp" | "3g2"
        | "ogv" | "mts" | "m2ts" | "ts" => ("video", ThemeRole::Accent),
        "mp3" => ("audio-mp3", ThemeRole::Accent),
        "m4a" | "aac" => ("audio-m4a", ThemeRole::Accent),
        "opus" => ("audio-opus", ThemeRole::Accent),
        "wav" | "flac" | "ogg" | "wma" | "aiff" | "weba" | "ape" | "mka" => ("audio", ThemeRole::Accent),
        "srt" | "vtt" | "ass" | "ssa" | "sub" => ("captions", ThemeRole::Text),

        // Archives, disk images, apps & packages, fonts, source code, torrents
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "tgz" | "tbz2" | "txz" | "zst" | "lz" | "lzma" | "cab"
        | "arj" => ("archive", ThemeRole::Text),
        "iso" | "img" | "dmg" | "vhd" | "vmdk" | "qcow2" => ("file-disk", ThemeRole::Text),
        "exe" | "msi" | "msix" | "deb" | "rpm" | "apk" | "appimage" | "flatpakref" | "pkg" | "app" | "run" | "jar"
        | "bin" => ("file-package", ThemeRole::Text),
        "ttf" | "otf" | "woff" | "woff2" | "eot" => ("file-font", ThemeRole::Text),
        "rs" | "py" | "js" | "tsx" | "jsx" | "json" | "toml" | "yaml" | "yml" | "xml" | "html" | "htm" | "css"
        | "c" | "h" | "cpp" | "hpp" | "go" | "java" | "kt" | "swift" | "sh" | "bash" | "zsh" | "sql" => {
            ("code", ThemeRole::Text)
        }
        "torrent" => ("torrent", ThemeRole::Accent),

        _ if kind == DownloadKind::Video => ("video", ThemeRole::Accent),
        _ => ("downloads", ThemeRole::TextMuted),
    }
}

/// Interface icon for a built-in download file-type filter group.
pub fn file_group_icon(group: DownloadFileGroup) -> &'static str {
    match group {
        DownloadFileGroup::Images => "image",
        DownloadFileGroup::Video => "video",
        DownloadFileGroup::Audio => "audio",
        DownloadFileGroup::Documents => "document",
        DownloadFileGroup::Archives => "archive",
        DownloadFileGroup::Apps => "file-package",
    }
}

/// Interface icon for a download category id (`compressed`, `documents`, `music`, `programs`, `video`, `images`, ...).
pub fn category_icon(category_id: &str) -> &'static str {
    match category_id {
        "compressed" => "archive",
        "documents" => "document",
        "music" => "audio",
        "programs" => "file-package",
        "video" => "video",
        "images" => "image",
        "other" => "downloads",
        _ => "folder",
    }
}

/// Interface icon for a video quality or audio extraction pick id (`best`, `2160p`, `1440p`, `1080p`, `720p`, `480p`,
/// `audio`, `mp3`, `m4a`, `opus`).
pub fn video_pick_icon(pick_id: &str) -> &'static str {
    match pick_id.to_ascii_lowercase().as_str() {
        "best" => "quality-best",
        "2160p" | "4k" | "4320p" | "8k" => "quality-uhd",
        "1440p" | "2k" => "quality-qhd",
        "1080p" => "quality-fhd",
        "720p" => "quality-hd",
        "480p" | "360p" | "240p" | "144p" => "quality-sd",
        "audio" => "audio",
        "mp3" => "audio-mp3",
        "m4a" | "aac" => "audio-m4a",
        "opus" | "ogg" => "audio-opus",
        _ => "video",
    }
}

/// Interface icon for a video quality label shown on the download button (`"4K"`, `"1440p"`, `"1080p"`, `"720p"`, ...).
pub fn video_quality_label_icon(label: &str) -> &'static str {
    let trimmed = label.trim();
    if trimmed.eq_ignore_ascii_case("4k") || trimmed.eq_ignore_ascii_case("8k") {
        return "quality-uhd";
    }
    if let Some(height) = trimmed
        .strip_suffix('p')
        .or_else(|| trimmed.strip_suffix('P'))
        .and_then(|n| n.parse::<u32>().ok())
    {
        return match height {
            2160.. => "quality-uhd",
            1440..=2159 => "quality-qhd",
            1080..=1439 => "quality-fhd",
            720..=1079 => "quality-hd",
            _ => "quality-sd",
        };
    }
    video_pick_icon(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::kit::icon_entry;

    #[test]
    fn every_download_file_type_maps_to_a_valid_interface_icon() {
        let samples = [
            ("manual.pdf", DownloadKind::Http, "file-pdf"),
            ("budget.xlsx", DownloadKind::Http, "file-spreadsheet"),
            ("keynote.pptx", DownloadKind::Http, "file-presentation"),
            ("novel.epub", DownloadKind::Http, "file-ebook"),
            ("notes.docx", DownloadKind::Http, "document"),
            ("photo.webp", DownloadKind::Http, "image"),
            ("clip.mkv", DownloadKind::Http, "video"),
            ("song.mp3", DownloadKind::Http, "audio-mp3"),
            ("album.m4a", DownloadKind::Http, "audio-m4a"),
            ("voice.opus", DownloadKind::Http, "audio-opus"),
            ("master.flac", DownloadKind::Http, "audio"),
            ("captions.vtt", DownloadKind::Http, "captions"),
            ("backup.tar.gz", DownloadKind::Http, "archive"),
            ("linux.iso", DownloadKind::Http, "file-disk"),
            ("zendia.AppImage", DownloadKind::Http, "file-package"),
            ("inter.woff2", DownloadKind::Http, "file-font"),
            ("main.rs", DownloadKind::Http, "code"),
            ("distro.torrent", DownloadKind::Http, "torrent"),
            ("stream", DownloadKind::Video, "video"),
            ("swarm", DownloadKind::Torrent, "torrent"),
            ("README", DownloadKind::Http, "downloads"),
        ];
        for (name, kind, expected) in samples {
            let (icon, _) = download_file_icon(name, kind);
            assert_eq!(icon, expected, "unexpected icon for {name}");
            assert!(icon_entry(icon).is_some(), "missing icon entry for {icon}");
        }
    }

    #[test]
    fn every_video_pick_and_quality_label_maps_to_a_valid_interface_icon() {
        for (id, expected) in [
            ("best", "quality-best"),
            ("2160p", "quality-uhd"),
            ("1440p", "quality-qhd"),
            ("1080p", "quality-fhd"),
            ("720p", "quality-hd"),
            ("480p", "quality-sd"),
            ("audio", "audio"),
            ("mp3", "audio-mp3"),
            ("m4a", "audio-m4a"),
            ("opus", "audio-opus"),
        ] {
            let icon = video_pick_icon(id);
            assert_eq!(icon, expected);
            assert!(icon_entry(icon).is_some(), "missing icon entry for {icon}");
        }

        assert_eq!(video_quality_label_icon("4K"), "quality-uhd");
        assert_eq!(video_quality_label_icon("1440p"), "quality-qhd");
        assert_eq!(video_quality_label_icon("1080p"), "quality-fhd");
        assert_eq!(video_quality_label_icon("720p"), "quality-hd");
        assert_eq!(video_quality_label_icon("360p"), "quality-sd");
    }

    #[test]
    fn every_filter_group_and_category_maps_to_a_valid_interface_icon() {
        for group in DownloadFileGroup::ALL {
            assert!(icon_entry(file_group_icon(group)).is_some());
        }
        for id in [
            "compressed",
            "documents",
            "music",
            "programs",
            "video",
            "images",
            "other",
            "custom",
        ] {
            assert!(icon_entry(category_icon(id)).is_some());
        }
    }
}
