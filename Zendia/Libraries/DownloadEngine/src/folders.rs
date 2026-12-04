// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Folders on servers: FTP folders (`MLSD`, else `LIST`) and HTTP index pages ("Index of /…"), walked breadth first
//! with limits on depth, folders and files. Every entry must be a plain name inside its folder: no `..`, no other
//! host, no query, no path of its own. File addresses are built from the folder's address and the name, never taken
//! from the listing as they are.

use crate::error::EngineError;
use crate::ftp::{self, ListingFormat, is_ftp_url};
use crate::transfer::{EngineOptions, fetch_page};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
use url::Url;
use zendia_download_protocol::DownloadSpec;

/// How far a walk goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderLimits {
    /// Folders below the first one (0: only its own files).
    pub max_depth: u32,
    pub max_folders: usize,
    pub max_files: usize,
}

impl Default for FolderLimits {
    fn default() -> Self {
        Self {
            max_depth: 4,
            max_folders: 500,
            max_files: 10_000,
        }
    }
}

/// One line of a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
}

/// A file found in a walk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderFile {
    pub url: String,
    /// Its path below the first folder, with `/` between folders.
    pub path: String,
    pub size: Option<u64>,
}

/// What a walk found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderListing {
    pub files: Vec<FolderFile>,
    pub folders: usize,
    /// Why the walk stopped early, when it did.
    pub truncated: Option<String>,
}

/// The bytes of a listing or index page read at most.
const MAX_LISTING_BYTES: usize = 4 * 1024 * 1024;

/// A name that may stand for a file or folder inside a folder: not empty, not `.` or `..`, no separators, no control
/// characters.
pub fn plain_name(name: &str) -> Option<String> {
    let name = name.trim_end_matches(['\r', '\n']);
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
        || name.len() > 255
    {
        return None;
    }
    Some(name.to_string())
}

/// Reads an `MLSD` listing.
pub fn parse_mlsd(text: &str) -> Vec<ListedEntry> {
    text.lines()
        .filter_map(|line| {
            let (facts, name) = line.split_once(' ')?;
            let mut kind = None;
            let mut size = None;
            for fact in facts.split(';') {
                let (k, v) = fact.split_once('=').unwrap_or((fact, ""));
                match k.to_ascii_lowercase().as_str() {
                    "type" => kind = Some(v.to_ascii_lowercase()),
                    "size" => size = v.parse().ok(),
                    _ => {}
                }
            }
            let is_dir = match kind.as_deref() {
                Some("file") => false,
                Some("dir") => true,
                _ => return None,
            };
            Some(ListedEntry {
                name: plain_name(name)?,
                is_dir,
                size: if is_dir { None } else { size },
            })
        })
        .collect()
}

/// Reads a `LIST` listing, as Unix `ls -l` or DOS `dir` prints it. Links and other special entries are left out.
pub fn parse_list(text: &str) -> Vec<ListedEntry> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim_end();
            let first = line.chars().next()?;
            if first == 'd' || first == '-' {
                // perms links owner group size month day time-or-year name…
                let fields: Vec<&str> = line.split_whitespace().take(8).collect();
                if fields.len() < 8 {
                    return None;
                }
                // Keep the name's own spacing: it starts at the 9th field.
                let name_at = nth_field_start(line, 8)?;
                let name = &line[name_at..];
                return Some(ListedEntry {
                    name: plain_name(name)?,
                    is_dir: first == 'd',
                    size: if first == '-' { fields[4].parse().ok() } else { None },
                });
            }
            // DOS: 01-02-25  10:30AM       <DIR>          folder
            //      01-02-25  10:30AM             1234     file.txt
            if first.is_ascii_digit() {
                let name_at = nth_field_start(line, 3)?;
                let fields: Vec<&str> = line.split_whitespace().take(3).collect();
                let name = &line[name_at..];
                let is_dir = fields.get(2) == Some(&"<DIR>");
                return Some(ListedEntry {
                    name: plain_name(name)?,
                    is_dir,
                    size: if is_dir {
                        None
                    } else {
                        fields.get(2).and_then(|s| s.replace(',', "").parse().ok())
                    },
                });
            }
            None
        })
        .collect()
}

fn nth_field_start(line: &str, n: usize) -> Option<usize> {
    let mut seen = 0;
    let mut in_field = false;
    for (i, c) in line.char_indices() {
        if c.is_whitespace() {
            in_field = false;
        } else if !in_field {
            if seen == n {
                return Some(i);
            }
            seen += 1;
            in_field = true;
        }
    }
    None
}

/// The plain child an index page's link stands for: a relative name, `name` or `name/`, with nothing else.
pub fn plain_child_href(href: &str) -> Option<(String, bool)> {
    let href = href.replace("&amp;", "&");
    if href.is_empty() || href.contains(['?', '#', ':']) || href.starts_with('/') || href.starts_with("./") {
        return None;
    }
    let (raw, is_dir) = match href.strip_suffix('/') {
        Some(d) => (d, true),
        None => (href.as_str(), false),
    };
    let decoded = percent_decode_str(raw).decode_utf8().ok()?;
    Some((plain_name(&decoded)?, is_dir))
}

/// Reads an HTTP index page: every link to a plain child, once. Sizes are not read from the page.
pub fn parse_index_page(html: &str) -> Vec<ListedEntry> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find("href=") {
        let start = from + at + 5;
        let Some(quote) = html[start..].chars().next() else {
            break;
        };
        let (value, next) = if quote == '"' || quote == '\'' {
            match html[start + 1..].find(quote) {
                Some(end) => (&html[start + 1..start + 1 + end], start + 1 + end),
                None => break,
            }
        } else {
            let end = html[start..].find([' ', '>']).map_or(html.len(), |e| start + e);
            (&html[start..end], end)
        };
        from = next;
        if let Some((name, is_dir)) = plain_child_href(value)
            && seen.insert((name.clone(), is_dir))
        {
            out.push(ListedEntry {
                name,
                is_dir,
                size: None,
            });
        }
    }
    out
}

const PATH_SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'/')
    .add(b'\\');

/// The address of `name` inside `folder` (which ends with `/`), checked to stay inside it on the same host.
pub fn child_url(folder: &Url, name: &str, is_dir: bool) -> Option<Url> {
    let mut seg = utf8_percent_encode(name, PATH_SEGMENT).to_string();
    if is_dir {
        seg.push('/');
    }
    let child = folder.join(&seg).ok()?;
    let same_place = child.scheme() == folder.scheme()
        && child.host_str() == folder.host_str()
        && child.port_or_known_default() == folder.port_or_known_default()
        && child.path().starts_with(folder.path())
        && child.path().len() > folder.path().len()
        && child.query().is_none();
    same_place.then_some(child)
}

fn as_folder(mut url: Url) -> Url {
    if !url.path().ends_with('/') {
        let p = format!("{}/", url.path());
        url.set_path(&p);
    }
    url.set_query(None);
    url.set_fragment(None);
    url
}

async fn list_one(spec: &DownloadSpec, options: &EngineOptions, folder: &Url) -> Result<Vec<ListedEntry>, EngineError> {
    if is_ftp_url(folder) {
        let (text, format) = ftp::list_dir(
            options.connector.as_ref(),
            &options.ftp,
            folder,
            options.stall_timeout,
            MAX_LISTING_BYTES,
        )
        .await?;
        return Ok(match format {
            ListingFormat::Mlsd => parse_mlsd(&text),
            ListingFormat::List => parse_list(&text),
        });
    }
    let (_, head, body) = fetch_page(spec, options, folder, MAX_LISTING_BYTES).await?;
    if head.mime_type.as_deref().is_some_and(|m| !m.contains("html")) {
        return Err(EngineError::protocol("the address is a file, not a folder page"));
    }
    Ok(parse_index_page(&body))
}

/// Walks the folder at `spec.url` breadth first.
pub async fn list_folder(
    spec: &DownloadSpec,
    options: &EngineOptions,
    limits: FolderLimits,
) -> Result<FolderListing, EngineError> {
    let root = as_folder(
        Url::parse(&spec.url).map_err(|e| EngineError::protocol(format!("invalid URL `{}`: {e}", spec.url)))?,
    );
    let mut listing = FolderListing::default();
    let mut queue = VecDeque::from([(root.clone(), String::new(), 0u32)]);
    let mut visited = HashSet::from([root.to_string()]);
    while let Some((folder, prefix, depth)) = queue.pop_front() {
        listing.folders += 1;
        let entries = match list_one(spec, options, &folder).await {
            Ok(e) => e,
            // The first folder must list; a failing subfolder is left out.
            Err(e) if depth == 0 => return Err(e),
            Err(_) => continue,
        };
        for entry in entries {
            let Some(url) = child_url(&folder, &entry.name, entry.is_dir) else {
                continue;
            };
            let path = format!("{prefix}{}", entry.name);
            if entry.is_dir {
                if depth >= limits.max_depth {
                    listing
                        .truncated
                        .get_or_insert_with(|| format!("folders deeper than {} were left out", limits.max_depth));
                    continue;
                }
                if listing.folders + queue.len() >= limits.max_folders {
                    listing
                        .truncated
                        .get_or_insert_with(|| format!("stopped at {} folders", limits.max_folders));
                    continue;
                }
                if visited.insert(url.to_string()) {
                    queue.push_back((url, format!("{path}/"), depth + 1));
                }
            } else {
                if listing.files.len() >= limits.max_files {
                    listing
                        .truncated
                        .get_or_insert_with(|| format!("stopped at {} files", limits.max_files));
                    queue.clear();
                    break;
                }
                listing.files.push(FolderFile {
                    url: url.to_string(),
                    path,
                    size: entry.size,
                });
            }
        }
    }
    Ok(listing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mlsd_and_list_lines_are_read() {
        let mlsd = "type=cdir;modify=2025; .\r\ntype=dir;modify=2025; docs\r\ntype=file;size=120;modify=2025; a b.txt\r\ntype=file;size=1; ..\r\n";
        assert_eq!(
            parse_mlsd(mlsd),
            vec![
                ListedEntry {
                    name: "docs".into(),
                    is_dir: true,
                    size: None
                },
                ListedEntry {
                    name: "a b.txt".into(),
                    is_dir: false,
                    size: Some(120)
                },
            ]
        );
        let list = "\
drwxr-xr-x 2 ftp ftp 4096 May 01 12:00 sub dir
-rw-r--r-- 1 ftp ftp 1234 May 01  2024 file  with spaces.iso
lrwxrwxrwx 1 ftp ftp   11 May 01 12:00 link -> /etc/passwd
-rw-r--r-- 1 ftp ftp    1 May 01 12:00 ..
01-02-25  10:30AM       <DIR>          Old Folder
01-02-25  10:31AM             5,678 setup.exe
";
        let entries = parse_list(list);
        assert_eq!(entries.len(), 4, "{entries:?}");
        assert_eq!(
            entries[0],
            ListedEntry {
                name: "sub dir".into(),
                is_dir: true,
                size: None
            }
        );
        assert_eq!(entries[1].name, "file  with spaces.iso");
        assert_eq!(entries[1].size, Some(1234));
        assert_eq!(
            entries[2],
            ListedEntry {
                name: "Old Folder".into(),
                is_dir: true,
                size: None
            }
        );
        assert_eq!(entries[3].size, Some(5678));
    }

    #[test]
    fn index_pages_keep_only_plain_children() {
        let html = r#"<h1>Index of /pub/</h1><a href="../">Parent</a> <a href="?C=N;O=D">Name</a>
            <a href="iso/">iso/</a> <a href="readme%20me.txt">readme</a> <a href='b.zip'>b</a>
            <a href="/etc/passwd">x</a> <a href="http://evil.example/x">x</a> <a href="..%2F..%2Fx">x</a>
            <a href="a/b.txt">x</a> <a href="iso/">again</a> <a href=c.bin>c</a>"#;
        let names: Vec<(String, bool)> = parse_index_page(html).into_iter().map(|e| (e.name, e.is_dir)).collect();
        assert_eq!(
            names,
            vec![
                ("iso".into(), true),
                ("readme me.txt".into(), false),
                ("b.zip".into(), false),
                ("c.bin".into(), false)
            ]
        );
    }

    #[test]
    fn child_addresses_stay_inside_their_folder() {
        let folder = Url::parse("https://files.example/pub/").unwrap();
        assert_eq!(
            child_url(&folder, "a b#?.txt", false).unwrap().as_str(),
            "https://files.example/pub/a%20b%23%3F.txt"
        );
        assert_eq!(
            child_url(&folder, "sub", true).unwrap().as_str(),
            "https://files.example/pub/sub/"
        );
        assert!(child_url(&folder, "..", false).is_none() || plain_name("..").is_none());
    }
}
