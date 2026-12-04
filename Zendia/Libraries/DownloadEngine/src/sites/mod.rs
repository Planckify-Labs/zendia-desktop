// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Site modules: addresses that stand for a set of files (a Hugging Face repository, a GitHub release, a shared
//! Google Drive folder) or for a page in front of one file (MediaFire, Google Drive's confirm page). Each module
//! keeps its parsing in pure functions, tested on sample pages, and builds file addresses itself from validated
//! names, never taking them from an answer as they are.

pub mod filehosts;
pub mod gdrive;
pub mod github;
pub mod huggingface;

use crate::error::EngineError;
use crate::http1::ResponseHead;
use crate::transfer::{EngineOptions, fetch_page};
use serde::{Deserialize, Serialize};
use url::Url;
use zendia_download_protocol::DownloadSpec;

/// One file a site address stands for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedFile {
    pub url: String,
    /// Where it goes below the package folder, with `/` between folders.
    pub path: String,
    pub size: Option<u64>,
    /// The SHA-256 the site publishes, lowercase hex; it becomes the download's checksum.
    pub sha256: Option<String>,
    /// A cookie the site wants with the download (gofile's guest account), sent only to that host.
    #[serde(default)]
    pub cookie: Option<String>,
}

/// The files a site address stands for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedSet {
    /// A name for the package (`org/model`, `owner/repo v1.2`).
    pub title: String,
    pub files: Vec<ResolvedFile>,
    /// Why the list is incomplete, when it is.
    pub truncated: Option<String>,
}

/// The sites Zendia knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Site {
    HuggingFace,
    GitHub,
    GoogleDrive,
    MediaFire,
    Rapidgator,
    LuluStream,
    Gofile,
    ArchiveOrg,
}

fn host_is(host: &str, domain: &str) -> bool {
    host == domain || host.ends_with(&format!(".{domain}"))
}

/// The site an address belongs to.
pub fn site_of(url: &Url) -> Option<Site> {
    let host = url.host_str()?.to_ascii_lowercase();
    let h = host.as_str();
    Some(if host_is(h, "huggingface.co") || host_is(h, "hf.co") {
        Site::HuggingFace
    } else if h == "github.com" || h == "www.github.com" {
        Site::GitHub
    } else if h == "drive.google.com" || h == "drive.usercontent.google.com" || h == "docs.google.com" {
        Site::GoogleDrive
    } else if host_is(h, "mediafire.com") {
        Site::MediaFire
    } else if host_is(h, "rapidgator.net") || host_is(h, "rg.to") {
        Site::Rapidgator
    } else if host_is(h, "lulustream.com") || host_is(h, "luluvdo.com") {
        Site::LuluStream
    } else if host_is(h, "gofile.io") {
        Site::Gofile
    } else if h == "archive.org" || h == "www.archive.org" {
        Site::ArchiveOrg
    } else {
        return None;
    })
}

/// A relative path made only of plain names (no `..`, no empty parts, no backslashes, no control characters), or
/// `None`.
pub fn safe_path(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.is_empty() || parts.len() > 64 {
        return None;
    }
    for p in &parts {
        crate::folders::plain_name(p)?;
    }
    Some(parts.join("/"))
}

/// Percent-encodes each part of a relative path for an address.
pub fn encode_path(path: &str) -> String {
    const SEGMENT: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    path.split('/')
        .map(|p| percent_encoding::utf8_percent_encode(p, SEGMENT).to_string())
        .collect::<Vec<_>>()
        .join("/")
}

/// The most JSON or HTML read from a site answer.
pub const MAX_ANSWER_BYTES: usize = 32 * 1024 * 1024;

/// Fetches `url` with `spec`'s cookies and login (and `extra` headers) and returns the head and body.
pub async fn get_text(
    spec: &DownloadSpec,
    options: &EngineOptions,
    url: &Url,
    extra: &[(&str, &str)],
) -> Result<(ResponseHead, String), EngineError> {
    let mut s = spec.clone();
    s.url = url.to_string();
    s.extra_headers
        .extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let (_, head, body) = fetch_page(&s, options, url, MAX_ANSWER_BYTES).await?;
    Ok((head, body))
}

/// Fetches and parses a JSON answer.
pub async fn get_json(
    spec: &DownloadSpec,
    options: &EngineOptions,
    url: &Url,
    extra: &[(&str, &str)],
) -> Result<(ResponseHead, serde_json::Value), EngineError> {
    let (head, body) = get_text(spec, options, url, extra).await?;
    let value = serde_json::from_str(&body)
        .map_err(|e| EngineError::protocol(format!("the site answered with something other than JSON: {e}")))?;
    Ok((head, value))
}

/// The `rel="next"` address of a `Link` header, when it stays on `origin`'s scheme, host and port.
pub fn next_link(head: &ResponseHead, origin: &Url) -> Option<Url> {
    let link = head
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("link"))
        .map(|(_, v)| v.as_str())?;
    for part in link.split(',') {
        let mut pieces = part.split(';');
        let target = pieces.next()?.trim().trim_start_matches('<').trim_end_matches('>');
        if pieces.any(|p| p.trim().eq_ignore_ascii_case("rel=\"next\"") || p.trim().eq_ignore_ascii_case("rel=next")) {
            let url = origin.join(target).ok()?;
            if url.scheme() == origin.scheme()
                && url.host_str() == origin.host_str()
                && url.port_or_known_default() == origin.port_or_known_default()
            {
                return Some(url);
            }
        }
    }
    None
}

/// Lowercase 64-digit hex, or `None`.
pub fn sha256_hex(s: &str) -> Option<String> {
    let s = s.trim().trim_start_matches("sha256:");
    (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
}

/// A page in front of one file, and how to get past it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageKind {
    Drive(gdrive::DriveItem),
    MediaFire,
    Rapidgator(String),
    LuluStream,
}

/// Whether `url` is a page in front of a file (rather than the file).
pub fn page_kind(url: &str) -> Option<(Url, PageKind)> {
    let u = Url::parse(url).ok()?;
    let kind = match site_of(&u)? {
        Site::GoogleDrive => match gdrive::parse_url(&u)? {
            item @ (gdrive::DriveItem::File(_) | gdrive::DriveItem::Doc(..)) => {
                // Drive's own download address is already the file (or its confirm page).
                if u.host_str() == Some("drive.usercontent.google.com") && u.query_pairs().any(|(k, _)| k == "confirm")
                {
                    return None;
                }
                PageKind::Drive(item)
            }
            gdrive::DriveItem::Folder(_) => return None,
        },
        Site::MediaFire => match filehosts::mediafire_key(&u)? {
            (false, _) => PageKind::MediaFire,
            (true, _) => return None,
        },
        Site::Rapidgator => PageKind::Rapidgator(filehosts::rapidgator_file_id(&u)?),
        Site::LuluStream => {
            let segs: Vec<&str> = u.path_segments()?.filter(|s| !s.is_empty()).collect();
            let id = match segs.as_slice() {
                [id] | ["d" | "e" | "f", id] => *id,
                _ => return None,
            };
            if !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return None;
            }
            PageKind::LuluStream
        }
        _ => return None,
    };
    Some((u, kind))
}

/// The file's address behind a page.
pub async fn resolve_page(
    spec: &DownloadSpec,
    options: &EngineOptions,
    page: &Url,
    kind: &PageKind,
) -> Result<Url, EngineError> {
    match kind {
        PageKind::Drive(item) => gdrive::resolve_file(spec, options, item, &gdrive::Endpoints::default()).await,
        PageKind::MediaFire => filehosts::mediafire_resolve(spec, options, page).await,
        PageKind::Rapidgator(id) => {
            let api = Url::parse("https://rapidgator.net/").expect("static");
            filehosts::rapidgator_resolve(spec, options, &api, id).await
        }
        PageKind::LuluStream => filehosts::lulu_resolve(spec, options, page).await,
    }
}

/// The files an address stands for, when it is a set on a site Zendia knows: a Hugging Face repository or folder,
/// a GitHub release, tags or folder, a shared Drive folder, a MediaFire folder, a gofile folder or an archive.org
/// item. `None` for any other address.
pub async fn expand(
    spec: &DownloadSpec,
    options: &EngineOptions,
    url: &Url,
) -> Option<Result<ResolvedSet, EngineError>> {
    let origin = url.join("/").ok()?;
    Some(match site_of(url)? {
        Site::HuggingFace => {
            huggingface::parse_url(url)?;
            huggingface::expand(spec, options, url).await
        }
        Site::GitHub => {
            github::parse_url(url)?;
            github::expand(spec, options, url, &github::Endpoints::default()).await
        }
        Site::GoogleDrive => match gdrive::parse_url(url)? {
            gdrive::DriveItem::Folder(id) => {
                gdrive::expand_folder(spec, options, &id, &gdrive::Endpoints::default(), 500, 10_000).await
            }
            _ => return None,
        },
        Site::MediaFire => match filehosts::mediafire_key(url)? {
            (true, key) => filehosts::mediafire_expand(spec, options, &origin, &key, 500).await,
            (false, _) => return None,
        },
        Site::Gofile => {
            let id = filehosts::gofile_id(url)?;
            let api = Url::parse("https://api.gofile.io/").expect("static");
            filehosts::gofile_expand(spec, options, &api, &origin, &id, 200).await
        }
        Site::ArchiveOrg => {
            let item = filehosts::archive_item(url)?;
            filehosts::archive_expand(spec, options, &origin, &item).await
        }
        Site::Rapidgator | Site::LuluStream => return None,
    })
}

/// How many pages of a paged listing are read at most.
pub const MAX_PAGES: usize = 200;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_paths_and_links() {
        let u = |s: &str| Url::parse(s).unwrap();
        assert_eq!(site_of(&u("https://huggingface.co/a/b")), Some(Site::HuggingFace));
        assert_eq!(site_of(&u("https://github.com/a/b/releases")), Some(Site::GitHub));
        assert_eq!(site_of(&u("https://evilhuggingface.co/a")), None);
        assert_eq!(safe_path("a/b c/d.txt").as_deref(), Some("a/b c/d.txt"));
        for bad in ["../x", "a//b", "/abs", "a/./b", "a\\b", ""] {
            assert_eq!(safe_path(bad), None, "{bad}");
        }
        assert_eq!(encode_path("dir/a b#.txt"), "dir/a%20b%23.txt");
        let head = ResponseHead {
            headers: vec![(
                "Link".into(),
                r#"<https://api.example/x?page=1>; rel="prev", <https://api.example/x?page=3>; rel="next""#.into(),
            )],
            ..ResponseHead::default()
        };
        assert_eq!(
            next_link(&head, &u("https://api.example/x")).unwrap().as_str(),
            "https://api.example/x?page=3"
        );
        assert_eq!(next_link(&head, &u("https://other.example/x")), None);
        assert_eq!(
            sha256_hex(&format!("sha256:{}", "AB".repeat(32))),
            Some("ab".repeat(32))
        );
    }
}
