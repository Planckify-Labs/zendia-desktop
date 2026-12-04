// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! HLS playlists (RFC 8216): a master playlist's variants and renditions, a media playlist's segments with their
//! keys, init sections and byte ranges. Pure; addresses are resolved against the playlist's own address.

use url::Url;

/// A variant stream of a master playlist.
#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub uri: Url,
    pub bandwidth: u64,
    pub resolution: Option<(u32, u32)>,
    pub codecs: Option<String>,
    /// The audio rendition group it plays with.
    pub audio: Option<String>,
}

/// An alternative rendition (`EXT-X-MEDIA`), usually audio in another language.
#[derive(Clone, Debug, PartialEq)]
pub struct Rendition {
    pub kind: String,
    pub group: String,
    pub language: Option<String>,
    pub name: Option<String>,
    pub uri: Option<Url>,
    pub default: bool,
}

/// How a segment is encrypted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    None,
    /// AES-128-CBC with the key at `uri`; the IV is given, or the segment's sequence number.
    Aes128 {
        uri: Url,
        iv: Option<[u8; 16]>,
    },
    /// SAMPLE-AES and others Zendia leaves to yt-dlp.
    Unsupported(String),
}

/// One segment.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub uri: Url,
    pub duration: f64,
    pub sequence: u64,
    /// (length, offset) within the file at `uri`.
    pub byte_range: Option<(u64, u64)>,
    pub key: Key,
    /// The init section (`EXT-X-MAP`) to put before this segment, when it differs from the previous one.
    pub map: Option<(Url, Option<(u64, u64)>)>,
}

/// A media playlist.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MediaPlaylist {
    pub segments: Vec<Segment>,
    /// No `EXT-X-ENDLIST`: a live stream that grows.
    pub live: bool,
    pub target_duration: Option<f64>,
}

/// What an `.m3u8` is.
#[derive(Clone, Debug, PartialEq)]
pub enum Playlist {
    Master {
        variants: Vec<Variant>,
        renditions: Vec<Rendition>,
    },
    Media(MediaPlaylist),
}

/// Splits an attribute list (`A=1,B="x,y",C=z`).
pub fn attributes(list: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = list.trim();
    while !rest.is_empty() {
        let Some(eq) = rest.find('=') else {
            break;
        };
        let key = rest[..eq].trim().to_string();
        rest = &rest[eq + 1..];
        let value;
        if let Some(r) = rest.strip_prefix('"') {
            let end = r.find('"').unwrap_or(r.len());
            value = r[..end].to_string();
            rest = r.get(end + 1..).unwrap_or("");
        } else {
            let end = rest.find(',').unwrap_or(rest.len());
            value = rest[..end].trim().to_string();
            rest = &rest[end..];
        }
        rest = rest.trim_start_matches(',').trim_start();
        out.push((key, value));
    }
    out
}

fn attr<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn parse_byte_range(s: &str, last_end: u64) -> Option<(u64, u64)> {
    let (len, off) = match s.split_once('@') {
        Some((l, o)) => (l.trim().parse().ok()?, o.trim().parse().ok()?),
        None => (s.trim().parse().ok()?, last_end),
    };
    Some((len, off))
}

fn parse_iv(s: &str) -> Option<[u8; 16]> {
    let hex = s.trim_start_matches("0x").trim_start_matches("0X");
    let bytes = hex::decode(format!("{hex:0>32}")).ok()?;
    bytes.try_into().ok()
}

/// Reads a playlist fetched from `base`.
pub fn parse(text: &str, base: &Url) -> Result<Playlist, String> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    if lines.next() != Some("#EXTM3U") {
        return Err("not an HLS playlist (no #EXTM3U)".into());
    }
    let join = |u: &str| base.join(u).map_err(|e| format!("bad address `{u}`: {e}"));
    let mut variants = Vec::new();
    let mut renditions = Vec::new();
    let mut media = MediaPlaylist {
        live: true,
        ..MediaPlaylist::default()
    };
    let mut pending_variant: Option<Vec<(String, String)>> = None;
    let mut duration = None;
    let mut sequence = 0u64;
    let mut key = Key::None;
    let mut map: Option<(Url, Option<(u64, u64)>)> = None;
    let mut map_used = false;
    let mut range: Option<(u64, u64)> = None;
    let mut last_end = 0u64;
    let mut is_media = false;
    for line in lines {
        if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            pending_variant = Some(attributes(rest));
        } else if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA:") {
            let a = attributes(rest);
            renditions.push(Rendition {
                kind: attr(&a, "TYPE").unwrap_or("").to_string(),
                group: attr(&a, "GROUP-ID").unwrap_or("").to_string(),
                language: attr(&a, "LANGUAGE").map(str::to_string),
                name: attr(&a, "NAME").map(str::to_string),
                uri: attr(&a, "URI").map(join).transpose()?,
                default: attr(&a, "DEFAULT") == Some("YES"),
            });
        } else if let Some(rest) = line.strip_prefix("#EXTINF:") {
            is_media = true;
            duration = rest.split(',').next().and_then(|d| d.trim().parse::<f64>().ok());
        } else if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            sequence = rest.trim().parse().unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            media.target_duration = rest.trim().parse().ok();
            is_media = true;
        } else if line == "#EXT-X-ENDLIST" {
            media.live = false;
        } else if let Some(rest) = line.strip_prefix("#EXT-X-PLAYLIST-TYPE:") {
            if rest.trim() == "VOD" {
                media.live = false;
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            range = parse_byte_range(rest, last_end);
        } else if let Some(rest) = line.strip_prefix("#EXT-X-KEY:") {
            let a = attributes(rest);
            key = match attr(&a, "METHOD") {
                Some("NONE") | None => Key::None,
                Some("AES-128") => Key::Aes128 {
                    uri: join(attr(&a, "URI").ok_or("an AES-128 key without an address")?)?,
                    iv: attr(&a, "IV").and_then(parse_iv),
                },
                Some(other) => Key::Unsupported(other.to_string()),
            };
        } else if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            let a = attributes(rest);
            let uri = join(attr(&a, "URI").ok_or("an init section without an address")?)?;
            let r = attr(&a, "BYTERANGE").and_then(|r| parse_byte_range(r, 0));
            map = Some((uri, r));
            map_used = false;
        } else if line.starts_with('#') {
            continue;
        } else if let Some(a) = pending_variant.take() {
            let resolution = attr(&a, "RESOLUTION").and_then(|r| {
                let (w, h) = r.split_once(['x', 'X'])?;
                Some((w.parse().ok()?, h.parse().ok()?))
            });
            variants.push(Variant {
                uri: join(line)?,
                bandwidth: attr(&a, "BANDWIDTH").and_then(|b| b.parse().ok()).unwrap_or(0),
                resolution,
                codecs: attr(&a, "CODECS").map(str::to_string),
                audio: attr(&a, "AUDIO").map(str::to_string),
            });
        } else {
            let uri = join(line)?;
            if let Some((len, off)) = range {
                last_end = off + len;
            }
            media.segments.push(Segment {
                uri,
                duration: duration.take().unwrap_or(0.0),
                sequence,
                byte_range: range.take(),
                key: key.clone(),
                map: if map_used { None } else { map.clone() },
            });
            map_used = map.is_some();
            sequence += 1;
        }
    }
    if !variants.is_empty() {
        return Ok(Playlist::Master { variants, renditions });
    }
    if !is_media && media.segments.is_empty() {
        return Err("the playlist lists nothing".into());
    }
    Ok(Playlist::Media(media))
}

/// The IV of a segment: the key's own, or its sequence number as a 128-bit big-endian number.
pub fn segment_iv(segment: &Segment) -> [u8; 16] {
    match &segment.key {
        Key::Aes128 { iv: Some(iv), .. } => *iv,
        _ => {
            let mut iv = [0u8; 16];
            iv[8..].copy_from_slice(&segment.sequence.to_be_bytes());
            iv
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://cdn.example/v/master.m3u8").unwrap()
    }

    #[test]
    fn a_master_playlist_lists_variants_and_audio() {
        let text = "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"aud\",LANGUAGE=\"de\",NAME=\"Deutsch\",DEFAULT=YES,URI=\"a/de.m3u8\"\n\
            #EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS=\"avc1.4d401e,mp4a.40.2\",AUDIO=\"aud\"\nlow.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080\nhttps://other.example/hi.m3u8\n";
        let Playlist::Master { variants, renditions } = parse(text, &base()).unwrap() else {
            panic!()
        };
        assert_eq!(variants.len(), 2);
        assert_eq!(variants[0].uri.as_str(), "https://cdn.example/v/low.m3u8");
        assert_eq!(variants[1].resolution, Some((1920, 1080)));
        assert_eq!(variants[0].codecs.as_deref(), Some("avc1.4d401e,mp4a.40.2"));
        assert_eq!(
            renditions[0].uri.as_ref().unwrap().as_str(),
            "https://cdn.example/v/a/de.m3u8"
        );
        assert!(renditions[0].default);
    }

    #[test]
    fn a_media_playlist_with_keys_maps_and_ranges() {
        let text = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:100\n#EXT-X-MAP:URI=\"init.mp4\"\n\
            #EXT-X-KEY:METHOD=AES-128,URI=\"k.bin\",IV=0x0000000000000000000000000000000A\n#EXTINF:6.0,\ns1.m4s\n\
            #EXT-X-KEY:METHOD=AES-128,URI=\"k2.bin\"\n#EXTINF:5.5,\n#EXT-X-BYTERANGE:1000@0\nall.ts\n#EXTINF:5.5,\n#EXT-X-BYTERANGE:500\nall.ts\n\
            #EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"x\"\n#EXTINF:1,\ns4.ts\n#EXT-X-ENDLIST\n";
        let Playlist::Media(m) = parse(text, &base()).unwrap() else {
            panic!()
        };
        assert!(!m.live);
        assert_eq!(m.segments.len(), 4);
        let s = &m.segments;
        assert_eq!(s[0].sequence, 100);
        assert!(s[0].map.is_some() && s[1].map.is_none(), "the init section goes once");
        assert_eq!(segment_iv(&s[0])[15], 10);
        assert_eq!(&segment_iv(&s[1])[8..], &101u64.to_be_bytes());
        assert_eq!((s[1].byte_range, s[2].byte_range), (Some((1000, 0)), Some((500, 1000))));
        assert!(matches!(s[3].key, Key::Unsupported(_)));
        let live = parse("#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\na.ts\n", &base()).unwrap();
        assert!(matches!(live, Playlist::Media(MediaPlaylist { live: true, .. })));
        assert!(parse("<html>", &base()).is_err());
    }
}
