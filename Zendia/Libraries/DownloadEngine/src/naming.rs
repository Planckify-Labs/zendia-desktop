// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Download file naming: RFC 5987/6266 `Content-Disposition` (`filename*` and `filename`), URL path basename,
//! comprehensive MIME-to-extension fallback, control/bidi/FAT32/Windows-device-name sanitization, UTF-8 safe 255-byte
//! filesystem limits preserving extensions, and `name (1).ext` collision numbering.

use percent_encoding::percent_decode_str;
use std::path::Path;
use url::Url;
use zendia_download_protocol::FilenameChoice;

/// Hard POSIX / ext4 / APFS / NTFS UTF-8 filename limit (`255` bytes).
pub const FS_MAX_NAME_BYTES: usize = 255;

/// Maximum UTF-8 byte length for a chosen base filename, leaving headroom for `.zdl.json.tmp` (`13` bytes) within the
/// 255-byte filesystem filename ceiling.
pub const MAX_FILENAME_BYTES: usize = FS_MAX_NAME_BYTES - ".zdl.json.tmp".len();

const COMPOUND_EXTENSIONS: &[&str] = &[
    ".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tar.lz4", ".tar.br", ".user.js",
];

/// Extracts a candidate filename from an HTTP `Content-Disposition` header, preferring RFC 5987 `filename*` over
/// `filename`.
pub fn parse_content_disposition(header: &str) -> Option<String> {
    let mut filename_star: Option<String> = None;
    let mut filename_plain: Option<String> = None;

    for raw_param in split_header_params(header).into_iter().skip(1) {
        let Some((raw_key, raw_val)) = raw_param.split_once('=') else {
            continue;
        };
        let key = raw_key.trim().to_ascii_lowercase();
        let val = raw_val.trim();

        if key == "filename*" {
            let unquoted = unquote_http_value(val);
            if let Some(decoded) = decode_rfc5987_value(&unquoted)
                && !decoded.trim().is_empty()
            {
                filename_star = Some(decoded);
            }
        } else if key == "filename" && filename_plain.is_none() {
            let unquoted = unquote_http_value(val);
            if !unquoted.trim().is_empty() {
                filename_plain = Some(unquoted);
            }
        }
    }

    filename_star.or(filename_plain)
}

fn split_header_params(header: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut in_quotes = false;
    let mut escaped = false;
    let mut start = 0usize;
    for (idx, ch) in header.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_quotes && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == ';' && !in_quotes {
            parts.push(&header[start..idx]);
            start = idx + 1;
        }
    }
    parts.push(&header[start..]);
    parts
}

fn unquote_http_value(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else {
                out.push(c);
            }
        }
        out
    } else {
        trimmed.to_string()
    }
}

fn decode_rfc5987_value(val: &str) -> Option<String> {
    let (charset, rest) = val.split_once('\'')?;
    let (_lang, encoded) = rest.split_once('\'')?;
    let charset_lower = charset.trim().to_ascii_lowercase();
    let bytes = percent_decode_str(encoded).collect::<Vec<u8>>();
    match charset_lower.as_str() {
        "utf-8" | "utf8" | "" => Some(String::from_utf8_lossy(&bytes).into_owned()),
        "iso-8859-1" | "latin1" => Some(bytes.into_iter().map(char::from).collect()),
        _ => Some(String::from_utf8_lossy(&bytes).into_owned()),
    }
}

/// Maps MIME types to a canonical file extension (without leading dot) when a download's URL/header carries none.
pub fn mime_extension(mime: &str) -> Option<&'static str> {
    let clean = mime.split(';').next().unwrap_or(mime).trim().to_ascii_lowercase();
    match clean.as_str() {
        "application/pdf" => Some("pdf"),
        "application/zip" | "application/x-zip-compressed" => Some("zip"),
        "application/gzip" | "application/x-gzip" => Some("gz"),
        "application/x-bzip2" => Some("bz2"),
        "application/x-tar" => Some("tar"),
        "application/x-7z-compressed" => Some("7z"),
        "application/vnd.rar" | "application/x-rar-compressed" => Some("rar"),
        "application/x-xz" => Some("xz"),
        "application/zstd" => Some("zst"),
        "application/x-iso9660-image" | "application/x-cd-image" => Some("iso"),
        "application/x-bittorrent" => Some("torrent"),
        "application/json" => Some("json"),
        "application/xml" | "text/xml" => Some("xml"),
        "application/yaml" | "text/yaml" => Some("yaml"),
        "application/wasm" => Some("wasm"),
        "application/vnd.sqlite3" | "application/x-sqlite3" => Some("sqlite"),
        "text/plain" => Some("txt"),
        "text/html" | "application/xhtml+xml" => Some("html"),
        "text/css" => Some("css"),
        "text/javascript" | "application/javascript" => Some("js"),
        "text/csv" => Some("csv"),
        "text/markdown" => Some("md"),
        "application/rtf" | "text/rtf" => Some("rtf"),
        "application/msword" => Some("doc"),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => Some("docx"),
        "application/vnd.ms-excel" => Some("xls"),
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => Some("xlsx"),
        "application/vnd.ms-powerpoint" => Some("ppt"),
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => Some("pptx"),
        "application/vnd.oasis.opendocument.text" => Some("odt"),
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/avif" => Some("avif"),
        "image/jxl" => Some("jxl"),
        "image/svg+xml" => Some("svg"),
        "image/bmp" => Some("bmp"),
        "image/tiff" => Some("tiff"),
        "image/x-icon" | "image/vnd.microsoft.icon" => Some("ico"),
        "video/mp4" => Some("mp4"),
        "video/webm" => Some("webm"),
        "video/x-matroska" => Some("mkv"),
        "video/quicktime" => Some("mov"),
        "video/x-msvideo" => Some("avi"),
        "video/mp2t" => Some("ts"),
        "audio/mpeg" | "audio/mp3" => Some("mp3"),
        "audio/ogg" => Some("ogg"),
        "audio/opus" => Some("opus"),
        "audio/wav" | "audio/x-wav" => Some("wav"),
        "audio/flac" | "audio/x-flac" => Some("flac"),
        "audio/mp4" | "audio/aac" => Some("m4a"),
        "audio/webm" => Some("weba"),
        "font/woff2" => Some("woff2"),
        "font/woff" => Some("woff"),
        "font/ttf" => Some("ttf"),
        "font/otf" => Some("otf"),
        "application/epub+zip" => Some("epub"),
        "application/vnd.debian.binary-package" => Some("deb"),
        "application/x-rpm" => Some("rpm"),
        "application/vnd.android.package-archive" => Some("apk"),
        "application/x-apple-diskimage" => Some("dmg"),
        "application/x-msdownload" | "application/vnd.microsoft.portable-executable" => Some("exe"),
        "application/x-msi" => Some("msi"),
        _ => None,
    }
}

fn is_bidi_or_forbidden_char(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '/' | '\\'
                | ':'
                | '*'
                | '?'
                | '"'
                | '<'
                | '>'
                | '|'
                | '\u{200E}'
                | '\u{200F}'
                | '\u{061C}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2066}'..='\u{2069}'
        )
}

fn is_windows_reserved_stem(stem: &str) -> bool {
    // Windows also treats `CON.tar.gz` (first dot-delimited component) and `COM¹`/`COM²`/`COM³` as device names.
    let head = stem.split('.').next().unwrap_or(stem).trim_end_matches([' ', '.']);
    matches!(
        head.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Splits `filename` into `(stem, ext_with_leading_dot)` preserving compound extensions such as `.tar.gz`.
pub fn split_stem_and_ext(filename: &str) -> (&str, &str) {
    let lower = filename.to_ascii_lowercase();
    for compound in COMPOUND_EXTENSIONS {
        if lower.ends_with(compound) && filename.len() > compound.len() {
            let cut = filename.len() - compound.len();
            return (&filename[..cut], &filename[cut..]);
        }
    }
    match filename.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < filename.len() => (&filename[..dot], &filename[dot..]),
        _ => (filename, ""),
    }
}

/// Sanitizes an untrusted filename so it is safe on Linux, macOS, Windows, and FAT32 filesystems.
pub fn sanitize_filename(raw: &str) -> String {
    let leaf = raw.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or(raw);

    let mut cleaned = String::with_capacity(leaf.len());
    for ch in leaf.chars() {
        if is_bidi_or_forbidden_char(ch) {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }

    let mut trimmed = cleaned.trim().trim_end_matches(['.', ' ']).to_string();
    while trimmed.starts_with('.') && trimmed.chars().all(|c| c == '.') {
        trimmed.clear();
    }
    // Prevent colliding with Zendia's internal sidecar extensions.
    for reserved_suffix in [".zdl.part", ".zdl.json", ".zdl.json.tmp"] {
        if trimmed.to_ascii_lowercase().ends_with(reserved_suffix) {
            trimmed.truncate(trimmed.len() - reserved_suffix.len());
            trimmed = trimmed.trim_end_matches(['.', ' ']).to_string();
        }
    }

    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        trimmed = "download".to_string();
    }

    let (stem, ext) = split_stem_and_ext(&trimmed);
    if is_windows_reserved_stem(stem) {
        trimmed = format!("_{stem}{ext}");
    }

    truncate_filename_bytes(&trimmed, MAX_FILENAME_BYTES)
}

/// Truncates `name` to at most `max_bytes` UTF-8 bytes on a valid `char` boundary while preserving its file extension.
pub fn truncate_filename_bytes(name: &str, max_bytes: usize) -> String {
    if name.len() <= max_bytes {
        return name.to_string();
    }
    let (stem, ext) = split_stem_and_ext(name);
    if ext.len() >= max_bytes.saturating_sub(4) {
        let mut end = max_bytes;
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        return name[..end].to_string();
    }
    let max_stem = max_bytes - ext.len();
    let mut end = max_stem.min(stem.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ext}", &stem[..end])
}

fn filename_from_url(url: &Url) -> Option<String> {
    let seg = url.path_segments()?.next_back()?;
    if seg.is_empty() {
        return None;
    }
    let decoded = percent_decode_str(seg).decode_utf8_lossy().into_owned();
    let trimmed = decoded.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Derives a sanitized base filename from caller choice, `Content-Disposition`, URL path, and `Content-Type`.
pub fn derive_base_filename(
    choice: &FilenameChoice,
    content_disposition: Option<&str>,
    final_url: &Url,
    mime_type: Option<&str>,
) -> String {
    if let FilenameChoice::Explicit(explicit) = choice
        && !explicit.trim().is_empty()
    {
        let mut s = sanitize_filename(explicit);
        let (_, ext) = split_stem_and_ext(&s);
        if ext.is_empty()
            && let Some(mime) = mime_type
            && let Some(mapped) = mime_extension(mime)
        {
            s = truncate_filename_bytes(&format!("{s}.{mapped}"), MAX_FILENAME_BYTES);
        }
        return s;
    }

    let raw = content_disposition
        .and_then(parse_content_disposition)
        .or_else(|| filename_from_url(final_url))
        .unwrap_or_else(|| "download".to_string());

    let mut sanitized = sanitize_filename(&raw);
    let (_, existing_ext) = split_stem_and_ext(&sanitized);
    if existing_ext.is_empty()
        && let Some(mime) = mime_type
        && let Some(ext) = mime_extension(mime)
    {
        sanitized = truncate_filename_bytes(&format!("{sanitized}.{ext}"), MAX_FILENAME_BYTES);
    }
    sanitized
}

/// Deduplicates `desired_filename` inside `target_dir` using `name (1).ext`, `name (2).ext`, checking both completed
/// files and in-flight `.zdl.part` / `.zdl.json` sidecars.
pub fn choose_unique_filename(target_dir: &Path, desired_filename: &str, overwrite_existing: bool) -> String {
    let clean = sanitize_filename(desired_filename);
    if overwrite_existing || !collides_in_dir(target_dir, &clean) {
        return clean;
    }

    let (stem, ext) = split_stem_and_ext(&clean);
    for n in 1u32..=99_999 {
        let suffix = format!(" ({n}){ext}");
        let max_stem = MAX_FILENAME_BYTES.saturating_sub(suffix.len()).max(1);
        let mut end = stem.len().min(max_stem);
        while !stem.is_char_boundary(end) {
            end -= 1;
        }
        let candidate = format!("{}{suffix}", &stem[..end]);
        if !collides_in_dir(target_dir, &candidate) {
            return candidate;
        }
    }
    clean
}

fn collides_in_dir(dir: &Path, filename: &str) -> bool {
    dir.join(filename).exists()
        || dir.join(format!("{filename}.zdl.part")).exists()
        || dir.join(format!("{filename}.zdl.json")).exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rfc5987_and_quoted_content_disposition() {
        let cd = "attachment; filename=\"fallback.txt\"; filename*=UTF-8''hello%20%E4%B8%96%E7%95%8C.txt";
        assert_eq!(parse_content_disposition(cd).as_deref(), Some("hello 世界.txt"));

        let quoted = "attachment; filename=\"report \\\"final\\\".pdf\"";
        assert_eq!(
            parse_content_disposition(quoted).as_deref(),
            Some("report \"final\".pdf")
        );
    }

    #[test]
    fn sanitizes_traversal_bidi_windows_reserved_fat32_and_multibyte_utf8_limits() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("evil\u{202E}txt.exe"), "evil_txt.exe");
        assert_eq!(sanitize_filename("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_filename("lpt9.tar.gz"), "_lpt9.tar.gz");
        assert_eq!(sanitize_filename("aux"), "_aux");
        assert_eq!(sanitize_filename("a:b*c?d\"e<f>g|h.mp3"), "a_b_c_d_e_f_g_h.mp3");
        assert_eq!(sanitize_filename("sneaky.bin.zdl.part"), "sneaky.bin");

        let multibyte_huge = format!("{}.tar.gz", "世".repeat(120)); // 360 UTF-8 bytes + 7
        let capped = sanitize_filename(&multibyte_huge);
        assert!(capped.len() <= MAX_FILENAME_BYTES);
        assert!(format!("{capped}.zdl.json.tmp").len() <= FS_MAX_NAME_BYTES);
        assert!(capped.ends_with(".tar.gz"));
    }

    #[test]
    fn derives_mime_extension_and_numbers_duplicates_including_part_files() {
        let url = Url::parse("https://example.org/download?id=42").unwrap();
        let derived = derive_base_filename(&FilenameChoice::Choose, None, &url, Some("application/x-iso9660-image"));
        assert_eq!(derived, "download.iso");

        let tmp = std::env::temp_dir().join(format!("zdl-naming-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        std::fs::write(tmp.join("archive.tar.gz"), b"done").unwrap();
        std::fs::write(tmp.join("archive (1).tar.gz.zdl.part"), b"partial").unwrap();

        let unique = choose_unique_filename(&tmp, "archive.tar.gz", false);
        assert_eq!(unique, "archive (2).tar.gz");

        std::fs::write(tmp.join("notes.txt"), b"1").unwrap();
        assert_eq!(choose_unique_filename(&tmp, "notes.txt", false), "notes (1).txt");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
