// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! RSS 2.0 and Atom feeds of torrents, parsed here in the sandbox so the browser only sees plain items.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use zendia_download_protocol::torrent::FeedItem;

/// A parsed feed: its title and items, newest first as the feed lists them.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Feed {
    pub title: String,
    pub items: Vec<FeedItem>,
}

#[derive(Default)]
struct Draft {
    guid: Option<String>,
    title: String,
    link: Option<String>,
    enclosure: Option<String>,
    magnet: Option<String>,
    torrent_link: Option<String>,
    published: Option<u64>,
    size: Option<u64>,
}

impl Draft {
    fn finish(self) -> FeedItem {
        let is_torrent = |u: &str| u.starts_with("magnet:") || u.to_ascii_lowercase().contains(".torrent");
        let torrent = self
            .magnet
            .clone()
            .or_else(|| self.enclosure.clone())
            .or_else(|| self.torrent_link.clone())
            .or_else(|| self.link.clone().filter(|l| is_torrent(l)));
        let page = self.link.clone().filter(|l| !l.starts_with("magnet:"));
        FeedItem {
            id: self
                .guid
                .or_else(|| torrent.clone())
                .or_else(|| self.link.clone())
                .unwrap_or_else(|| self.title.clone()),
            title: self.title.trim().to_string(),
            torrent,
            link: page,
            published_unix: self.published,
            size: self.size,
        }
    }
}

fn attr(start: &BytesStart, name: &[u8]) -> Option<String> {
    start
        .attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == name)
        .and_then(|a| {
            a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .ok()
                .map(|v| v.into_owned())
        })
}

/// Parses an RSS 2.0 or Atom document. Unknown elements are skipped; a document that is not XML gives an error.
pub fn parse(xml: &str) -> Result<Feed, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut feed = Feed::default();
    let mut item: Option<Draft> = None;
    let mut path: Vec<String> = Vec::new();
    let mut saw_root = false;
    loop {
        let event = reader.read_event().map_err(|e| format!("Not a feed: {e}"))?;
        match event {
            Event::Start(start) => {
                let local = open_element(&start, &mut item, &mut saw_root);
                path.push(local);
            }
            // `<a/>` has no end tag, so it does not join the path.
            Event::Empty(start) => {
                open_element(&start, &mut item, &mut saw_root);
            }
            Event::End(end) => {
                let local = String::from_utf8_lossy(end.local_name().as_ref()).to_ascii_lowercase();
                if matches!(local.as_str(), "item" | "entry")
                    && let Some(draft) = item.take()
                {
                    feed.items.push(draft.finish());
                }
                path.pop();
            }
            Event::Text(text) => {
                let value = text.decode().map(|t| t.into_owned()).unwrap_or_default();
                take_text(&mut feed, item.as_mut(), &path, value);
            }
            Event::CData(data) => {
                let value = String::from_utf8_lossy(&data).into_owned();
                take_text(&mut feed, item.as_mut(), &path, value);
            }
            Event::GeneralRef(entity) => {
                let name = String::from_utf8_lossy(&entity).into_owned();
                let value = match name.as_str() {
                    "amp" => "&".to_string(),
                    "lt" => "<".to_string(),
                    "gt" => ">".to_string(),
                    "quot" => "\"".to_string(),
                    "apos" => "'".to_string(),
                    other => other
                        .strip_prefix("#x")
                        .and_then(|h| u32::from_str_radix(h, 16).ok())
                        .or_else(|| other.strip_prefix('#').and_then(|d| d.parse().ok()))
                        .and_then(char::from_u32)
                        .map(String::from)
                        .unwrap_or_default(),
                };
                take_text(&mut feed, item.as_mut(), &path, value);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !saw_root {
        return Err("Not an RSS or Atom feed".to_string());
    }
    Ok(feed)
}

/// Notes an element's start: a new item, and the attributes that carry links. Returns its lowercase local name.
fn open_element(start: &BytesStart, item: &mut Option<Draft>, saw_root: &mut bool) -> String {
    let local = String::from_utf8_lossy(start.local_name().as_ref()).to_ascii_lowercase();
    *saw_root |= matches!(local.as_str(), "rss" | "feed" | "rdf");
    if matches!(local.as_str(), "item" | "entry") {
        *item = Some(Draft::default());
    }
    let Some(draft) = item.as_mut() else {
        return local;
    };
    match local.as_str() {
        "enclosure" => {
            let url = attr(start, b"url");
            let kind = attr(start, b"type").unwrap_or_default();
            if url.is_some() && (kind.contains("bittorrent") || draft.enclosure.is_none()) {
                draft.enclosure = url;
            }
            if let Some(len) = attr(start, b"length").and_then(|l| l.parse().ok())
                && len > 0
            {
                draft.size = Some(len);
            }
        }
        // Atom links: `rel="enclosure"` is the file, the plain one the page.
        "link" => {
            if let Some(href) = attr(start, b"href") {
                let rel = attr(start, b"rel").unwrap_or_default();
                if rel == "enclosure" {
                    draft.enclosure = Some(href);
                } else if draft.link.is_none() {
                    draft.link = Some(href);
                }
            }
        }
        _ => {}
    }
    local
}

fn take_text(feed: &mut Feed, item: Option<&mut Draft>, path: &[String], value: String) {
    let Some(leaf) = path.last().map(String::as_str) else {
        return;
    };
    let Some(draft) = item else {
        if leaf == "title" && feed.title.is_empty() && path.len() <= 3 {
            feed.title = value.trim().to_string();
        }
        return;
    };
    match leaf {
        // Text arrives in pieces around entities; the pieces are joined.
        "title" => draft.title.push_str(&value),
        "guid" | "id" => draft.guid.get_or_insert_with(String::new).push_str(value.trim()),
        "link" => {
            let link = draft.link.get_or_insert_with(String::new);
            link.push_str(value.trim());
        }
        "magneturi" | "magnetlink" => draft.magnet = Some(value.trim().to_string()),
        "contentlength" | "size" => {
            if let Ok(n) = value.trim().parse() {
                draft.size = Some(n);
            }
        }
        "pubdate" | "published" | "updated" | "date" => {
            if draft.published.is_none() {
                draft.published = parse_date(value.trim());
            }
        }
        "infohash" => {
            let hash = value.trim();
            if draft.magnet.is_none() && hash.len() == 40 {
                draft.magnet = Some(format!("magnet:?xt=urn:btih:{hash}"));
            }
        }
        _ => {
            if draft.torrent_link.is_none() && value.trim().starts_with("magnet:?") {
                draft.torrent_link = Some(value.trim().to_string());
            }
        }
    }
}

/// RFC 822 dates (RSS) and RFC 3339 dates (Atom), to Unix seconds.
pub fn parse_date(text: &str) -> Option<u64> {
    if let Some(t) = parse_rfc3339(text) {
        return Some(t);
    }
    // "Tue, 03 Dec 2026 10:00:00 +0000" or without the weekday.
    let text = text.split_once(", ").map(|(_, rest)| rest).unwrap_or(text);
    let mut parts = text.split_whitespace();
    let day: u64 = parts.next()?.parse().ok()?;
    let month = month_number(parts.next()?)?;
    let year: i64 = parts.next()?.parse().ok()?;
    let mut hms = parts.next()?.split(':');
    let (h, m, s): (u64, u64, u64) = (
        hms.next()?.parse().ok()?,
        hms.next()?.parse().ok()?,
        hms.next().and_then(|s| s.parse().ok()).unwrap_or(0),
    );
    let zone = parts.next().unwrap_or("+0000");
    let offset = zone_offset_secs(zone);
    let base = days_from_civil(year, month, day)? * 86_400 + h * 3600 + m * 60 + s;
    Some((base as i64 - offset).max(0) as u64)
}

fn parse_rfc3339(text: &str) -> Option<u64> {
    if text.len() < 19 || text.as_bytes().get(4) != Some(&b'-') || text.as_bytes().get(10) != Some(&b'T') {
        return None;
    }
    let year: i64 = text[0..4].parse().ok()?;
    let month: u64 = text[5..7].parse().ok()?;
    let day: u64 = text[8..10].parse().ok()?;
    let h: u64 = text[11..13].parse().ok()?;
    let m: u64 = text[14..16].parse().ok()?;
    let s: u64 = text[17..19].parse().ok()?;
    let rest = text[19..].trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = if rest.is_empty() || rest == "Z" {
        0
    } else {
        zone_offset_secs(&rest.replace(':', ""))
    };
    let base = days_from_civil(year, month, day)? * 86_400 + h * 3600 + m * 60 + s;
    Some((base as i64 - offset).max(0) as u64)
}

fn zone_offset_secs(zone: &str) -> i64 {
    match zone {
        "GMT" | "UT" | "UTC" | "Z" => 0,
        "EST" => -5 * 3600,
        "EDT" => -4 * 3600,
        "CST" => -6 * 3600,
        "CDT" => -5 * 3600,
        "MST" => -7 * 3600,
        "MDT" => -6 * 3600,
        "PST" => -8 * 3600,
        "PDT" => -7 * 3600,
        z if z.len() == 5 && (z.starts_with('+') || z.starts_with('-')) => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let h: i64 = z[1..3].parse().unwrap_or(0);
            let m: i64 = z[3..5].parse().unwrap_or(0);
            sign * (h * 3600 + m * 60)
        }
        _ => 0,
    }
}

fn month_number(name: &str) -> Option<u64> {
    let months = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let lower = name.to_ascii_lowercase();
    months.iter().position(|m| lower.starts_with(m)).map(|i| i as u64 + 1)
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(year: i64, month: u64, day: u64) -> Option<u64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = month as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RSS: &str = include_str!("../tests/feeds/show-rss.xml");
    const ATOM: &str = include_str!("../tests/feeds/releases-atom.xml");

    #[test]
    fn rss_items_give_their_torrent_and_date() {
        let feed = parse(RSS).unwrap();
        assert_eq!(feed.title, "Example Shows");
        assert_eq!(feed.items.len(), 4);
        let first = &feed.items[0];
        assert_eq!(first.title, "Some Show S01E02 1080p & more");
        assert_eq!(
            first.torrent.as_deref(),
            Some("https://feeds.example.org/t/some.show.s01e02.torrent")
        );
        assert_eq!(first.id, "some-show-s01e02");
        assert_eq!(first.size, Some(1_234_567_890));
        assert_eq!(first.published_unix, Some(1_764_756_000));
        assert_eq!(
            feed.items[1].torrent.as_deref(),
            Some("magnet:?xt=urn:btih:c9e15763f722f23e98a29decdfae341b98d53056&dn=Some.Show.S01E01")
        );
        assert_eq!(feed.items[2].torrent, None, "an item without a torrent has none");
        assert!(
            feed.items[3]
                .torrent
                .as_deref()
                .unwrap()
                .starts_with("magnet:?xt=urn:btih:0123456789abcdef")
        );
    }

    #[test]
    fn atom_entries_use_their_enclosure_link() {
        let feed = parse(ATOM).unwrap();
        assert_eq!(feed.title, "Distro releases");
        assert_eq!(feed.items.len(), 2);
        assert_eq!(feed.items[0].title, "Distro 24.04 amd64");
        assert_eq!(
            feed.items[0].torrent.as_deref(),
            Some("https://releases.example.org/distro-24.04-amd64.iso.torrent")
        );
        assert_eq!(
            feed.items[0].link.as_deref(),
            Some("https://releases.example.org/24.04")
        );
        assert_eq!(feed.items[0].published_unix, Some(1_713_960_000));
        assert_eq!(feed.items[0].id, "urn:release:24.04:amd64");
    }

    #[test]
    fn junk_is_not_a_feed() {
        assert!(parse("<html><body>nope</body></html>").is_err());
        assert!(parse("not xml at all <").is_err());
    }

    #[test]
    fn dates_in_both_formats() {
        assert_eq!(parse_date("Wed, 03 Dec 2025 10:00:00 +0000"), Some(1_764_756_000));
        assert_eq!(parse_date("03 Dec 2025 05:00:00 EST"), Some(1_764_756_000));
        assert_eq!(parse_date("2024-04-24T12:00:00Z"), Some(1_713_960_000));
        assert_eq!(parse_date("2024-04-24T14:00:00+02:00"), Some(1_713_960_000));
        assert_eq!(parse_date("yesterday"), None);
    }
}
