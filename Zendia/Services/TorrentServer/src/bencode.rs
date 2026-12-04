// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Just enough bencode to read a `.torrent` file's trackers and to rewrite its tracker list for the tracker policy.
//! Values are kept as the exact bytes they came in, so the `info` dictionary, and with it the info hash, never
//! changes.

/// A bencoded value, borrowing the bytes it was read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value<'a> {
    Int(i64),
    Bytes(&'a [u8]),
    List(Vec<Value<'a>>),
    /// Keys in file order, each with its value and the value's raw bytes.
    Dict(Vec<(&'a [u8], Value<'a>, &'a [u8])>),
}

impl<'a> Value<'a> {
    pub fn get(&self, key: &str) -> Option<&Value<'a>> {
        match self {
            Value::Dict(entries) => entries.iter().find(|(k, _, _)| *k == key.as_bytes()).map(|(_, v, _)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&'a str> {
        match self {
            Value::Bytes(b) => std::str::from_utf8(b).ok(),
            _ => None,
        }
    }
}

/// Parses one value that spans all of `input`.
pub fn parse(input: &[u8]) -> Option<Value<'_>> {
    let (value, rest) = parse_value(input, 0)?;
    rest.is_empty().then_some(value)
}

fn parse_value(input: &[u8], depth: usize) -> Option<(Value<'_>, &[u8])> {
    if depth > 64 {
        return None;
    }
    match *input.first()? {
        b'i' => {
            let end = input.iter().position(|&b| b == b'e')?;
            let number = std::str::from_utf8(&input[1..end]).ok()?.parse().ok()?;
            Some((Value::Int(number), &input[end + 1..]))
        }
        b'l' => {
            let mut rest = &input[1..];
            let mut items = Vec::new();
            while *rest.first()? != b'e' {
                let (item, next) = parse_value(rest, depth + 1)?;
                items.push(item);
                rest = next;
            }
            Some((Value::List(items), &rest[1..]))
        }
        b'd' => {
            let mut rest = &input[1..];
            let mut entries = Vec::new();
            while *rest.first()? != b'e' {
                let (key, next) = parse_bytes(rest)?;
                let (value, after) = parse_value(next, depth + 1)?;
                let raw = &next[..next.len() - after.len()];
                entries.push((key, value, raw));
                rest = after;
            }
            Some((Value::Dict(entries), &rest[1..]))
        }
        b'0'..=b'9' => {
            let (bytes, rest) = parse_bytes(input)?;
            Some((Value::Bytes(bytes), rest))
        }
        _ => None,
    }
}

fn parse_bytes(input: &[u8]) -> Option<(&[u8], &[u8])> {
    let colon = input.iter().position(|&b| b == b':')?;
    let len: usize = std::str::from_utf8(&input[..colon]).ok()?.parse().ok()?;
    let start = colon + 1;
    let end = start.checked_add(len)?;
    (end <= input.len()).then(|| (&input[start..end], &input[end..]))
}

fn encode_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(bytes.len().to_string().as_bytes());
    out.push(b':');
    out.extend_from_slice(bytes);
}

/// Every tracker of a `.torrent` file: `announce` first, then `announce-list` tiers in order, without repeats.
pub fn trackers(torrent: &[u8]) -> Vec<String> {
    let Some(root) = parse(torrent) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    let mut push = |url: &str| {
        if !url.is_empty() && !out.iter().any(|u| u == url) {
            out.push(url.to_string());
        }
    };
    if let Some(url) = root.get("announce").and_then(Value::as_str) {
        push(url);
    }
    if let Some(Value::List(tiers)) = root.get("announce-list") {
        for tier in tiers {
            if let Value::List(urls) = tier {
                for url in urls.iter().filter_map(Value::as_str) {
                    push(url);
                }
            }
        }
    }
    out
}

/// The same `.torrent` file with its tracker list replaced by `keep` (one tier each). Every other key keeps its exact
/// bytes, so the info hash stays the same. `None` when the file is not a bencoded dictionary.
pub fn with_trackers(torrent: &[u8], keep: &[String]) -> Option<Vec<u8>> {
    let Value::Dict(entries) = parse(torrent)? else {
        return None;
    };
    let mut out = Vec::with_capacity(torrent.len());
    out.push(b'd');
    let mut written_trackers = false;
    let write_trackers = |out: &mut Vec<u8>| {
        if keep.is_empty() {
            return;
        }
        encode_bytes(out, b"announce");
        encode_bytes(out, keep[0].as_bytes());
        encode_bytes(out, b"announce-list");
        out.push(b'l');
        for url in keep {
            out.push(b'l');
            encode_bytes(out, url.as_bytes());
            out.push(b'e');
        }
        out.push(b'e');
    };
    // Keys must stay sorted: "announce" and "announce-list" go where they sort.
    for (key, _, raw) in &entries {
        if *key == b"announce" || *key == b"announce-list" {
            continue;
        }
        if !written_trackers && *key > b"announce-list".as_slice() {
            write_trackers(&mut out);
            written_trackers = true;
        }
        encode_bytes(&mut out, key);
        out.extend_from_slice(raw);
    }
    if !written_trackers {
        write_trackers(&mut out);
    }
    out.push(b'e');
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TORRENT: &[u8] = b"d8:announce13:http://a/annc13:announce-listll13:http://a/anncel14:udp://b:80/anne\
        e7:comment2:hi4:infod6:lengthi3e4:name1:x12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";

    #[test]
    fn reads_trackers_in_order_without_repeats() {
        assert_eq!(trackers(TORRENT), vec!["http://a/annc", "udp://b:80/ann"]);
        assert!(trackers(b"not bencode").is_empty());
    }

    #[test]
    fn rewriting_trackers_keeps_the_info_dictionary_byte_for_byte() {
        let rewritten = with_trackers(TORRENT, &["https://t/announce".to_string()]).unwrap();
        assert_eq!(trackers(&rewritten), vec!["https://t/announce"]);
        let info = |bytes: &[u8]| {
            let Value::Dict(entries) = parse(bytes).unwrap() else {
                panic!()
            };
            entries.iter().find(|(k, _, _)| *k == b"info").unwrap().2.to_vec()
        };
        assert_eq!(info(&rewritten), info(TORRENT));
        assert_eq!(parse(&rewritten).unwrap().get("comment").unwrap().as_str(), Some("hi"));

        let none = with_trackers(TORRENT, &[]).unwrap();
        assert!(trackers(&none).is_empty());
        assert!(parse(&none).is_some());
    }
}
