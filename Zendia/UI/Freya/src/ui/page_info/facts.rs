/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What Page Info shows, and Firefox's rules for writing it (`pageInfo.js`, `security.js`, `pageInfo.ftl`,
//! `pipnss.properties` of the old fork).

use serde::Deserialize;
use zendia_browser_core::site_info::SiteDataUsage;

/// The document's facts, as the automation world's `pageInfo()` collects them.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PageFacts {
    pub title: String,
    pub url: String,
    pub referrer: String,
    pub content_type: String,
    pub quirks: bool,
    pub encoding: String,
    pub size: u64,
    pub modified: String,
    pub meta: Vec<(String, String)>,
    pub media: Vec<MediaItem>,
    /// Local midnight today, in Unix seconds (for "Have I visited this website prior to today?").
    pub today_start: u64,
}

/// One row of the Media tab.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaItem {
    pub url: String,
    #[serde(rename = "type")]
    pub kind: String,
    /// `None` when the element has no `alt` ("Not specified").
    pub alt: Option<String>,
    pub is_bg: bool,
    pub count: u32,
    pub mime: String,
    pub size: u64,
    pub image_text: String,
    pub natural_width: u32,
    pub natural_height: u32,
    pub width: u32,
    pub height: u32,
}

impl MediaItem {
    /// The Type column (`MEDIA_STRINGS`).
    pub fn type_label(&self) -> &'static str {
        match self.kind.as_str() {
            "img" => "Image",
            "bg-img" => "Background",
            "border-img" => "Border",
            "list-img" => "Bullet",
            "cursor" => "Cursor",
            "object" => "Object",
            "embed" => "Embed",
            "link" => "Icon",
            "input" => "Input",
            "video" => "Video",
            "audio" => "Audio",
            _ => "",
        }
    }

    /// The Alternate Text column.
    pub fn alt_label(&self) -> String {
        self.alt.clone().unwrap_or_else(|| "Not specified".to_string())
    }

    /// The Size column: known only when the page's resource timing told it ("Unknown" otherwise).
    pub fn size_label(&self) -> String {
        if self.size == 0 {
            return "Unknown".to_string();
        }
        media_file_size(self.size)
    }

    /// Whether the preview can show it as an image (`makePreview`).
    pub fn previews_as_image(&self, mime: Option<&str>) -> bool {
        matches!(self.kind.as_str(), "link" | "input" | "img")
            || self.is_bg
            || (self.kind == "object" && mime.is_some_and(|mime| mime.starts_with("image/")))
    }

    /// The details' Dimensions line, or empty.
    pub fn dimensions(&self) -> String {
        let (natural_w, natural_h) = (self.natural_width, self.natural_height);
        if natural_w == 0 || natural_h == 0 {
            return String::new();
        }
        let (w, h) = (self.width, self.height);
        if self.kind == "video" || w == 0 || h == 0 || (w == natural_w && h == natural_h) {
            format!(
                "{}px × {}px",
                format_number(natural_w as f64),
                format_number(natural_h as f64)
            )
        } else {
            format!(
                "{}px × {}px (scaled to {}px × {}px)",
                format_number(natural_w as f64),
                format_number(natural_h as f64),
                format_number(w as f64),
                format_number(h as f64)
            )
        }
    }
}

/// The details' Type line: "PNG Image" from an image MIME type, the raw type otherwise, else the row's type.
pub fn media_type_line(item: &MediaItem, fetched_mime: Option<&str>) -> String {
    let mime = Some(item.mime.as_str())
        .filter(|mime| !mime.is_empty())
        .or(fetched_mime);
    match mime {
        Some(mime) => match mime.strip_prefix("image/") {
            Some(kind) => format!("{} Image", kind.to_ascii_uppercase()),
            None => mime.to_string(),
        },
        None => item.type_label().to_string(),
    }
}

/// `(+number).toLocaleString()` in en-US: grouping, at most three fraction digits.
pub fn format_number(number: f64) -> String {
    let rounded = (number * 1000.0).round() / 1000.0;
    let negative = rounded < 0.0;
    let text = format!("{:.3}", rounded.abs());
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let fraction = fraction.trim_end_matches('0');
    let mut grouped = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let sign = if negative { "-" } else { "" };
    if fraction.is_empty() {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}.{fraction}")
    }
}

fn kb(bytes: u64) -> f64 {
    (bytes as f64 / 1024.0 * 100.0).round() / 100.0
}

/// `properties-general-size`: "0.33 KB (334 bytes)".
pub fn general_size(bytes: u64) -> String {
    let unit = if bytes == 1 { "byte" } else { "bytes" };
    format!(
        "{} KB ({} {unit})",
        format_number(kb(bytes)),
        format_number(bytes as f64)
    )
}

/// `media-file-size`: "1.5 KB".
pub fn media_file_size(bytes: u64) -> String {
    format!("{} KB", format_number(kb(bytes)))
}

/// `DownloadUtils.convertByteUnits`: the value and its unit.
pub fn convert_byte_units(bytes: u64) -> (String, &'static str) {
    const UNITS: [&str; 4] = ["bytes", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 999.5 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let text = if value > 0.0 && value < 100.0 && unit != 0 {
        format!("{value:.1}")
    } else {
        format!("{value:.0}")
    };
    let number: f64 = text.parse().unwrap_or(0.0);
    (format_number(number), UNITS[unit])
}

/// "Is this website storing information on my computer?".
pub fn site_data_text(usage: &SiteDataUsage) -> String {
    if !usage.has_data() {
        return "No".to_string();
    }
    if usage.storage_bytes > 0 {
        let (value, unit) = convert_byte_units(usage.storage_bytes);
        if usage.has_cookies {
            format!("Yes, cookies and {value} {unit} of site data")
        } else {
            format!("Yes, {value} {unit} of site data")
        }
    } else {
        "Yes, cookies".to_string()
    }
}

/// `security-visits-number`.
pub fn visits_text(visits: u64) -> String {
    match visits {
        0 => "No".to_string(),
        1 => "Yes, once".to_string(),
        n => format!("Yes, {} times", format_number(n as f64)),
    }
}

/// The Technical Details lines: heading, two explanations, and the Certificate Transparency line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TechnicalDetails {
    pub heading: String,
    pub line1: String,
    pub line2: String,
    pub transparency: Option<String>,
}

pub fn technical_details(
    https: bool,
    host: Option<&str>,
    tls: Option<&Result<zendia_site_security::TlsDetails, String>>,
) -> Option<TechnicalDetails> {
    const NONE2: &str =
        "Information sent over the Internet without encryption can be seen by other people while it is in transit.";
    if !https {
        let line1 = match host.filter(|host| !host.is_empty()) {
            Some(host) => format!("The website {host} does not support encryption for the page you are viewing."),
            None => {
                "The page you are viewing was not encrypted before being transmitted over the Internet.".to_string()
            }
        };
        return Some(TechnicalDetails {
            heading: "Connection Not Encrypted".to_string(),
            line1,
            line2: NONE2.to_string(),
            transparency: None,
        });
    }
    let details = tls?.as_ref().ok()?;
    if !details.verified {
        return Some(TechnicalDetails {
            heading: format!(
                "Broken Encryption ({}, {} bit keys, {})",
                details.cipher_suite, details.key_bits, details.protocol
            ),
            line1: "Your connection to this website uses weak encryption and is not private. Other people can view \
                    your information or modify the website’s behavior."
                .to_string(),
            line2: NONE2.to_string(),
            transparency: None,
        });
    }
    Some(TechnicalDetails {
        heading: format!(
            "Connection Encrypted ({}, {} bit keys, {})",
            details.cipher_suite, details.key_bits, details.protocol
        ),
        line1: "The page you are viewing was encrypted before being transmitted over the Internet.".to_string(),
        line2: "Encryption makes it difficult for unauthorized people to view information traveling between \
                computers. It is therefore unlikely that anyone read this page as it traveled across the network."
            .to_string(),
        transparency: details
            .certificate_transparency
            .then(|| "This website complies with the Certificate Transparency policy.".to_string()),
    })
}

/// Firefox's `displayHost`: the URL's host without its port.
pub fn display_host(url: &str) -> String {
    let host = zendia_browser_core::site_info::host_for_url(url);
    if let Some(bracketed) = host.strip_prefix('[') {
        return bracketed.split(']').next().unwrap_or_default().to_string();
    }
    match host.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name.to_string(),
        _ => host,
    }
}

/// The pixel size an image file declares in its header (PNG, GIF, JPEG, WebP, BMP, ICO), for the Media tab's
/// Dimensions and preview of items the page gives no size for.
pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let be16 = |i: usize| bytes.get(i..i + 2).map(|b| u32::from(u16::from_be_bytes([b[0], b[1]])));
    let le16 = |i: usize| bytes.get(i..i + 2).map(|b| u32::from(u16::from_le_bytes([b[0], b[1]])));
    let be32 = |i: usize| {
        bytes
            .get(i..i + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let le32 = |i: usize| {
        bytes
            .get(i..i + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((be32(16)?, be32(20)?));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some((le16(6)?, le16(8)?));
    }
    if bytes.starts_with(b"BM") {
        return Some((le32(18)?, le32(22)?.cast_signed().unsigned_abs()));
    }
    if bytes.starts_with(&[0, 0, 1, 0]) {
        let w = u32::from(*bytes.get(6)?);
        let h = u32::from(*bytes.get(7)?);
        return Some((if w == 0 { 256 } else { w }, if h == 0 { 256 } else { h }));
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return match bytes.get(12..16)? {
            b"VP8 " => Some((le16(26)? & 0x3fff, le16(28)? & 0x3fff)),
            b"VP8L" => {
                let bits = le32(21)?;
                Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
            }
            b"VP8X" => {
                let w = le32(24)? & 0xff_ffff;
                let h = le32(27)? & 0xff_ffff;
                Some((w + 1, h + 1))
            }
            _ => None,
        };
    }
    if bytes.starts_with(&[0xff, 0xd8]) {
        let mut i = 2;
        while i + 9 < bytes.len() {
            if bytes[i] != 0xff {
                i += 1;
                continue;
            }
            let marker = bytes[i + 1];
            let length = be16(i + 2)? as usize;
            if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
                return Some((be16(i + 7)?, be16(i + 5)?));
            }
            i += 2 + length;
        }
    }
    None
}

/// The size an image is shown at in the preview: its own, scaled down to fit (never up), as Firefox's
/// `mediaBrowser` shows it.
pub fn preview_size(natural: (u32, u32), room: (f32, f32)) -> (f32, f32) {
    let (w, h) = (natural.0.max(1) as f32, natural.1.max(1) as f32);
    let scale = (room.0 / w).min(room.1 / h).min(1.0);
    (w * scale, h * scale)
}

/// Firefox's Help button target for Page Info (`app.support.baseURL` + `page-info-window`, with the old fork's
/// version, OS and locale).
pub const HELP_URL: &str = "https://support.mozilla.org/1/firefox/0.2.0b/Linux/en-US/page-info-window";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sizes_as_firefox() {
        assert_eq!(general_size(334), "0.33 KB (334 bytes)");
        assert_eq!(general_size(1), "0 KB (1 byte)");
        assert_eq!(general_size(1_234_567), "1,205.63 KB (1,234,567 bytes)");
        assert_eq!(media_file_size(2048), "2 KB");
        assert_eq!(convert_byte_units(500), ("500".to_string(), "bytes"));
        assert_eq!(convert_byte_units(4300), ("4.2".to_string(), "KB"));
        assert_eq!(convert_byte_units(150 * 1024), ("150".to_string(), "KB"));
    }

    #[test]
    fn writes_site_data_and_visits() {
        let mut usage = SiteDataUsage::default();
        assert_eq!(site_data_text(&usage), "No");
        usage.has_cookies = true;
        assert_eq!(site_data_text(&usage), "Yes, cookies");
        usage.has_storage = true;
        usage.storage_bytes = 4300;
        assert_eq!(site_data_text(&usage), "Yes, cookies and 4.2 KB of site data");
        usage.has_cookies = false;
        assert_eq!(site_data_text(&usage), "Yes, 4.2 KB of site data");
        assert_eq!(visits_text(0), "No");
        assert_eq!(visits_text(1), "Yes, once");
        assert_eq!(visits_text(1200), "Yes, 1,200 times");
    }

    #[test]
    fn describes_media() {
        let mut item = MediaItem {
            kind: "img".into(),
            natural_width: 600,
            natural_height: 300,
            width: 300,
            height: 150,
            ..Default::default()
        };
        assert_eq!(item.dimensions(), "600px × 300px (scaled to 300px × 150px)");
        item.width = 600;
        item.height = 300;
        assert_eq!(item.dimensions(), "600px × 300px");
        assert_eq!(media_type_line(&item, Some("image/png")), "PNG Image");
        assert_eq!(media_type_line(&item, None), "Image");
        assert_eq!(item.alt_label(), "Not specified");
        let facts: PageFacts = serde_json::from_str(
            r#"{"title":"T","meta":[["viewport","w"]],"media":[{"url":"data:,","type":"link","alt":"","count":1}]}"#,
        )
        .unwrap();
        assert_eq!(facts.media[0].type_label(), "Icon");
        assert_eq!(facts.meta[0].0, "viewport");
    }

    #[test]
    fn reads_image_headers() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&600u32.to_be_bytes());
        png.extend_from_slice(&300u32.to_be_bytes());
        assert_eq!(image_size(&png), Some((600, 300)));
        assert_eq!(image_size(b"GIF89a\x10\x00\x20\x00"), Some((16, 32)));
        assert_eq!(image_size(&[0, 0, 1, 0, 1, 0, 0, 0]), Some((256, 256)));
        assert_eq!(preview_size((32, 32), (640.0, 130.0)), (32.0, 32.0));
        assert_eq!(preview_size((600, 300), (640.0, 130.0)), (260.0, 130.0));
        assert_eq!(display_host("http://127.0.0.1:8747/a"), "127.0.0.1");
        assert_eq!(display_host("https://example.com/"), "example.com");
    }

    #[test]
    fn explains_the_connection() {
        let plain = technical_details(false, Some("a.com"), None).unwrap();
        assert_eq!(plain.heading, "Connection Not Encrypted");
        assert_eq!(
            plain.line1,
            "The website a.com does not support encryption for the page you are viewing."
        );
        let tls = Ok(zendia_site_security::TlsDetails {
            protocol: "TLS 1.3".into(),
            cipher_suite: "TLS_AES_128_GCM_SHA256".into(),
            key_bits: 128,
            verified: true,
            certificate_transparency: true,
            ..Default::default()
        });
        let secure = technical_details(true, Some("a.com"), Some(&tls)).unwrap();
        assert_eq!(
            secure.heading,
            "Connection Encrypted (TLS_AES_128_GCM_SHA256, 128 bit keys, TLS 1.3)"
        );
        assert!(secure.transparency.is_some());
    }
}
