// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Many addresses at once: batch patterns (`https://x/img[001-120].jpg`), link lists pulled out of any text, and the
//! list formats other download managers export.

/// The most addresses one pattern may produce, so a typo cannot make millions.
pub const MAX_BATCH: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    /// Numbers from `from` to `to` (either direction) by `step`, zero-padded to `width`.
    Numbers {
        from: i64,
        to: i64,
        step: i64,
        width: usize,
    },
    /// Letters from `from` to `to`.
    Letters {
        from: char,
        to: char,
        step: i64,
    },
}

/// Why a pattern was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BatchError {
    Unclosed,
    BadRange(String),
    TooMany(usize),
}

impl std::fmt::Display for BatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unclosed => write!(f, "A [ has no matching ]"),
            Self::BadRange(r) => write!(f, "[{r}] is not a range like [1-10], [001-120], [a-z] or [0-100:5]"),
            Self::TooMany(n) => write!(f, "The pattern makes {n} addresses; at most {MAX_BATCH} are allowed"),
        }
    }
}

fn parse_range(inner: &str) -> Result<Part, BatchError> {
    let bad = || BatchError::BadRange(inner.to_string());
    let (range, step) = match inner.split_once(':') {
        Some((r, s)) => (r, s.trim().parse::<i64>().map_err(|_| bad())?),
        None => (inner, 1),
    };
    if step <= 0 {
        return Err(bad());
    }
    let (from, to) = range.split_once('-').ok_or_else(bad)?;
    let (from, to) = (from.trim(), to.trim());
    let letter = |s: &str| {
        let mut chars = s.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii_alphabetic() => Some(c),
            _ => None,
        }
    };
    if let (Some(a), Some(b)) = (letter(from), letter(to)) {
        if a.is_ascii_lowercase() != b.is_ascii_lowercase() {
            return Err(bad());
        }
        return Ok(Part::Letters { from: a, to: b, step });
    }
    let a: i64 = from.parse().map_err(|_| bad())?;
    let b: i64 = to.parse().map_err(|_| bad())?;
    // Padding comes from a leading zero on either end: [001-120] makes 001, 002 … 120.
    let padded = |s: &str| s.len() > 1 && s.starts_with('0');
    let width = if padded(from) || padded(to) {
        from.len().max(to.len())
    } else {
        0
    };
    Ok(Part::Numbers {
        from: a,
        to: b,
        step,
        width,
    })
}

fn values(part: &Part) -> Vec<String> {
    match part {
        Part::Text(t) => vec![t.clone()],
        Part::Numbers { from, to, step, width } => {
            let dir = if to >= from { 1 } else { -1 };
            let count = ((to - from).abs() / step) + 1;
            (0..count)
                .map(|i| from + dir * i * step)
                .map(|n| {
                    if n < 0 {
                        format!("-{:0width$}", -n, width = width.saturating_sub(1))
                    } else {
                        format!("{n:0width$}")
                    }
                })
                .collect()
        }
        Part::Letters { from, to, step } => {
            let (a, b) = (*from as i64, *to as i64);
            let dir = if b >= a { 1 } else { -1 };
            let count = ((b - a).abs() / step) + 1;
            (0..count)
                .filter_map(|i| char::from_u32((a + dir * i * step) as u32))
                .map(String::from)
                .collect()
        }
    }
}

fn parse(pattern: &str) -> Result<Vec<Part>, BatchError> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut rest = pattern;
    while let Some(open) = rest.find('[') {
        // `[[` is a literal bracket.
        if rest[open + 1..].starts_with('[') {
            text.push_str(&rest[..open + 1]);
            rest = &rest[open + 2..];
            continue;
        }
        text.push_str(&rest[..open]);
        let close = rest[open..].find(']').ok_or(BatchError::Unclosed)? + open;
        let inner = &rest[open + 1..close];
        // IPv6 hosts and other brackets that are not ranges stay as they are.
        match parse_range(inner) {
            Ok(range) => {
                if !text.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut text)));
                }
                parts.push(range);
            }
            Err(_) if inner.contains(':') && !inner.contains('-') => {
                text.push_str(&rest[open..=close]);
            }
            Err(e) => return Err(e),
        }
        rest = &rest[close + 1..];
    }
    text.push_str(rest);
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    Ok(parts)
}

/// How many addresses `pattern` makes, without making them.
pub fn batch_count(pattern: &str) -> Result<usize, BatchError> {
    let parts = parse(pattern)?;
    Ok(parts
        .iter()
        .map(|p| values(p).len())
        .fold(1usize, |acc, n| acc.saturating_mul(n)))
}

/// Every address of a batch pattern, in order (the leftmost range changes slowest).
pub fn expand_batch(pattern: &str) -> Result<Vec<String>, BatchError> {
    let count = batch_count(pattern)?;
    if count > MAX_BATCH {
        return Err(BatchError::TooMany(count));
    }
    let mut out = vec![String::new()];
    for part in parse(pattern)? {
        let vals = values(&part);
        out = out
            .iter()
            .flat_map(|prefix| vals.iter().map(move |v| format!("{prefix}{v}")))
            .collect();
    }
    Ok(out)
}

/// Whether `text` has a range a batch would expand.
pub fn is_batch_pattern(text: &str) -> bool {
    parse(text).is_ok_and(|parts| parts.iter().any(|p| !matches!(p, Part::Text(_))))
}

const SCHEMES: [&str; 6] = ["https://", "http://", "ftp://", "ftps://", "ftpes://", "magnet:?"];

/// Every address in a piece of text (a pasted page, a chat, a file of links), in order and without repeats.
pub fn extract_links(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let lower = text.to_ascii_lowercase();
    let mut i = 0;
    while i < text.len() {
        let next = SCHEMES.iter().filter_map(|s| lower[i..].find(s).map(|at| i + at)).min();
        let Some(start) = next else {
            break;
        };
        let end = text[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`'))
            .map(|e| start + e)
            .unwrap_or(text.len());
        let mut link = text[start..end].to_string();
        // Sentence punctuation and a closing bracket the link did not open are not part of it.
        while let Some(last) = link.chars().last() {
            let unmatched_paren = last == ')' && link.matches('(').count() < link.matches(')').count();
            if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | ']' | '}') || unmatched_paren {
                link.pop();
            } else {
                break;
            }
        }
        if link.len() > 10 && !out.contains(&link) {
            out.push(link);
        }
        i = end.max(start + 1);
    }
    out
}

/// Addresses from an exported list: one per line, or IDM's `.ef2` (`<`, address, header lines, `>`).
pub fn parse_link_list(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut lines = text.lines().map(str::trim);
    while let Some(line) = lines.next() {
        if line == "<" {
            if let Some(address) = lines.next()
                && !out.iter().any(|a| a == address)
            {
                out.push(address.to_string());
            }
            for rest in lines.by_ref() {
                if rest == ">" {
                    break;
                }
            }
            continue;
        }
        for link in extract_links(line) {
            if !out.contains(&link) {
                out.push(link);
            }
        }
    }
    out
}

/// A plain list for export, one address per line.
pub fn export_link_list(addresses: &[String]) -> String {
    let mut out = addresses.join("\n");
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_letters_steps_and_padding() {
        assert_eq!(
            expand_batch("https://x/img[1-3].jpg").unwrap(),
            vec!["https://x/img1.jpg", "https://x/img2.jpg", "https://x/img3.jpg"]
        );
        let padded = expand_batch("https://x/[001-120].png").unwrap();
        assert_eq!(padded.len(), 120);
        assert_eq!(padded[0], "https://x/001.png");
        assert_eq!(padded[119], "https://x/120.png");
        assert_eq!(expand_batch("p[0-10:5]").unwrap(), vec!["p0", "p5", "p10"]);
        assert_eq!(expand_batch("p[3-1]").unwrap(), vec!["p3", "p2", "p1"]);
        assert_eq!(expand_batch("[a-c]").unwrap(), vec!["a", "b", "c"]);
        assert_eq!(expand_batch("[A-E:2]").unwrap(), vec!["A", "C", "E"]);
    }

    #[test]
    fn several_ranges_multiply_left_to_right() {
        let all = expand_batch("https://x/s[1-2]/e[01-03].mkv").unwrap();
        assert_eq!(all.len(), 6);
        assert_eq!(all[0], "https://x/s1/e01.mkv");
        assert_eq!(all[2], "https://x/s1/e03.mkv");
        assert_eq!(all[3], "https://x/s2/e01.mkv");
        assert_eq!(batch_count("[1-100][a-z]").unwrap(), 2600);
    }

    #[test]
    fn mistakes_are_explained() {
        assert_eq!(expand_batch("x[1-3"), Err(BatchError::Unclosed));
        assert!(matches!(expand_batch("x[1-z]"), Err(BatchError::BadRange(_))));
        assert!(matches!(expand_batch("x[1-10:0]"), Err(BatchError::BadRange(_))));
        assert!(matches!(
            expand_batch("[1-1000][1-1000]"),
            Err(BatchError::TooMany(1_000_000))
        ));
        // An IPv6 host is not a range; `[[` is a literal bracket.
        assert_eq!(
            expand_batch("http://[::1]:8080/a").unwrap(),
            vec!["http://[::1]:8080/a"]
        );
        assert!(!is_batch_pattern("http://[::1]/a"));
        assert!(is_batch_pattern("http://h/[1-2]"));
        assert_eq!(expand_batch("a[[b").unwrap(), vec!["a[b"]);
    }

    #[test]
    fn links_are_found_in_prose_and_lists() {
        let text = "Get it at https://example.org/a.zip, or (mirror: http://m.example.net/a.zip). \
                    Also <a href=\"ftp://ftp.example.com/pub/x.iso\">ftp</a> and https://example.org/a.zip again, \
                    plus https://en.wikipedia.org/wiki/Rust_(language) and magnet:?xt=urn:btih:abcdef0123.";
        assert_eq!(
            extract_links(text),
            vec![
                "https://example.org/a.zip",
                "http://m.example.net/a.zip",
                "ftp://ftp.example.com/pub/x.iso",
                "https://en.wikipedia.org/wiki/Rust_(language)",
                "magnet:?xt=urn:btih:abcdef0123",
            ]
        );
    }

    #[test]
    fn exported_lists_round_trip_and_ef2_is_read() {
        let ef2 = "<\r\nhttps://files.example.org/one.zip\r\nreferer: https://example.org/\r\n>\r\n<\r\nhttps://files.example.org/two.zip\r\nUser-Agent: X\r\n>\r\n";
        assert_eq!(
            parse_link_list(ef2),
            vec!["https://files.example.org/one.zip", "https://files.example.org/two.zip"]
        );
        let list = vec!["https://a.example/1".to_string(), "https://a.example/2".to_string()];
        assert_eq!(parse_link_list(&export_link_list(&list)), list);
    }
}
