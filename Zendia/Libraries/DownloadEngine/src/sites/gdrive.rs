// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Google Drive: shared files (through the "can't scan for viruses" confirm page when Drive shows one), Docs,
//! Sheets and Slides as Office files, and shared folders (from Drive's embedded folder view).

use super::{ResolvedFile, ResolvedSet, get_text};
use crate::error::EngineError;
use crate::folders::plain_name;
use crate::transfer::EngineOptions;
use std::collections::{HashSet, VecDeque};
use url::Url;
use zendia_download_protocol::DownloadSpec;

/// Where Drive's pages are (a lab in tests).
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub drive: Url,
    pub usercontent: Url,
    pub docs: Url,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            drive: Url::parse("https://drive.google.com/").expect("static"),
            usercontent: Url::parse("https://drive.usercontent.google.com/").expect("static"),
            docs: Url::parse("https://docs.google.com/").expect("static"),
        }
    }
}

/// A Docs editor file and the Office format it is exported as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocKind {
    Document,
    Spreadsheet,
    Presentation,
}

impl DocKind {
    fn export_path(self, id: &str) -> String {
        match self {
            Self::Document => format!("document/d/{id}/export?format=docx"),
            Self::Spreadsheet => format!("spreadsheets/d/{id}/export?format=xlsx"),
            Self::Presentation => format!("presentation/d/{id}/export/pptx"),
        }
    }
}

/// What a Drive address points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriveItem {
    File(String),
    Doc(DocKind, String),
    Folder(String),
}

/// A Drive id: letters, digits, `-` and `_`.
pub fn valid_id(s: &str) -> bool {
    (10..=128).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Reads a Drive or Docs address.
pub fn parse_url(url: &Url) -> Option<DriveItem> {
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    let query_id = || {
        url.query_pairs()
            .find(|(k, _)| k == "id")
            .map(|(_, v)| v.into_owned())
            .filter(|v| valid_id(v))
    };
    let after = |key: &str| {
        segs.iter()
            .position(|s| *s == key)
            .and_then(|i| segs.get(i + 1))
            .map(|s| s.to_string())
    };
    match segs.as_slice() {
        ["file", "d", id, ..] if valid_id(id) => Some(DriveItem::File(id.to_string())),
        ["open"] | ["uc"] | ["download"] => query_id().map(DriveItem::File),
        ["drive", .., "folders", id] if valid_id(id) => Some(DriveItem::Folder(id.to_string())),
        ["document", "d", id, ..] if valid_id(id) => Some(DriveItem::Doc(DocKind::Document, id.to_string())),
        ["spreadsheets", "d", id, ..] if valid_id(id) => Some(DriveItem::Doc(DocKind::Spreadsheet, id.to_string())),
        ["presentation", "d", id, ..] if valid_id(id) => Some(DriveItem::Doc(DocKind::Presentation, id.to_string())),
        _ => after("folders").filter(|id| valid_id(id)).map(DriveItem::Folder),
    }
}

/// The address a file is downloaded from.
pub fn file_url(ends: &Endpoints, id: &str) -> Url {
    let mut u = ends.usercontent.join("download").expect("static path");
    u.query_pairs_mut()
        .append_pair("id", id)
        .append_pair("export", "download");
    u
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!("{name}=\"");
    let at = tag.find(&key)? + key.len();
    let end = tag[at..].find('"')?;
    Some(&tag[at..at + end])
}

/// Reads Drive's confirm page: the form's address with its hidden fields, when the action is on `allowed` (Drive's
/// own download host). Only the fields Drive uses are kept.
pub fn parse_confirm_page(html: &str, allowed: &Url) -> Option<Url> {
    let form_at = html.find("<form")?;
    let form_end = html[form_at..].find('>')? + form_at;
    let form_tag = &html[form_at..=form_end];
    let action = allowed.join(&attr(form_tag, "action")?.replace("&amp;", "&")).ok()?;
    if action.host_str() != allowed.host_str() || action.scheme() != allowed.scheme() {
        return None;
    }
    let close = html[form_end..].find("</form>").map_or(html.len(), |e| e + form_end);
    let mut url = action;
    url.set_query(None);
    let mut any = false;
    {
        let mut q = url.query_pairs_mut();
        for chunk in html[form_end..close].split("<input").skip(1) {
            let tag = &chunk[..chunk.find('>').unwrap_or(chunk.len())];
            let (Some(name), Some(value)) = (attr(tag, "name"), attr(tag, "value")) else {
                continue;
            };
            if matches!(
                name,
                "id" | "export" | "confirm" | "uuid" | "at" | "authuser" | "resourcekey"
            ) && value.len() <= 256
                && !value.contains(['<', '>'])
            {
                q.append_pair(name, value);
                any = true;
            }
        }
    }
    any.then_some(url)
}

/// Entries of an embedded folder view: id, name and whether it is a folder.
pub fn parse_folder_view(html: &str) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    for chunk in html.split("class=\"flip-entry\"").skip(1) {
        let Some(id) = attr(chunk, "id")
            .and_then(|i| i.strip_prefix("entry-"))
            .filter(|i| valid_id(i))
        else {
            continue;
        };
        let Some(t) = chunk.find("flip-entry-title\">") else {
            continue;
        };
        let rest = &chunk[t + "flip-entry-title\">".len()..];
        let raw = &rest[..rest.find('<').unwrap_or(rest.len())];
        let name = raw
            .replace("&amp;", "&")
            .replace("&#39;", "'")
            .replace("&quot;", "\"")
            .replace("&lt;", "<")
            .replace("&gt;", ">");
        let Some(name) = plain_name(name.trim()) else {
            continue;
        };
        let is_folder = chunk.contains("/drive/folders/");
        out.push((id.to_string(), name, is_folder));
    }
    out
}

/// The direct address of a file (passing Drive's confirm page when it shows one).
pub async fn resolve_file(
    spec: &DownloadSpec,
    options: &EngineOptions,
    item: &DriveItem,
    ends: &Endpoints,
) -> Result<Url, EngineError> {
    match item {
        DriveItem::Doc(kind, id) => ends
            .docs
            .join(&kind.export_path(id))
            .map_err(|e| EngineError::protocol(e.to_string())),
        DriveItem::Folder(_) => Err(EngineError::protocol("a Drive folder is not one file")),
        DriveItem::File(id) => {
            let url = file_url(ends, id);
            // A small probe tells a file from the confirm page; the file itself is not read here.
            let (head, body) = match get_text(spec, options, &url, &[("Range", "bytes=0-0")]).await {
                Ok(r) => r,
                Err(e) => return Err(e),
            };
            if head.mime_type.as_deref().is_some_and(|m| m.contains("html")) {
                parse_confirm_page(&body, &ends.usercontent).ok_or_else(|| {
                    EngineError::protocol("Google Drive did not offer the file (it may be private or over its limit)")
                })
            } else {
                Ok(url)
            }
        }
    }
}

/// The files of a shared folder, breadth first, at most `max_files` from `max_folders` folders.
pub async fn expand_folder(
    spec: &DownloadSpec,
    options: &EngineOptions,
    id: &str,
    ends: &Endpoints,
    max_folders: usize,
    max_files: usize,
) -> Result<ResolvedSet, EngineError> {
    let mut set = ResolvedSet {
        title: "Google Drive folder".into(),
        ..ResolvedSet::default()
    };
    let mut queue = VecDeque::from([(id.to_string(), String::new())]);
    let mut seen = HashSet::from([id.to_string()]);
    let mut folders = 0;
    while let Some((folder, prefix)) = queue.pop_front() {
        folders += 1;
        let mut view = ends
            .drive
            .join("embeddedfolderview")
            .map_err(|e| EngineError::protocol(e.to_string()))?;
        view.query_pairs_mut().append_pair("id", &folder);
        let (_, html) = get_text(spec, options, &view, &[]).await?;
        for (child, name, is_folder) in parse_folder_view(&html) {
            if is_folder {
                if folders + queue.len() >= max_folders {
                    set.truncated
                        .get_or_insert_with(|| format!("stopped at {max_folders} folders"));
                } else if seen.insert(child.clone()) {
                    queue.push_back((child, format!("{prefix}{name}/")));
                }
            } else if set.files.len() >= max_files {
                set.truncated
                    .get_or_insert_with(|| format!("stopped at {max_files} files"));
            } else {
                let mut url = ends
                    .drive
                    .join("uc")
                    .map_err(|e| EngineError::protocol(e.to_string()))?;
                url.query_pairs_mut()
                    .append_pair("id", &child)
                    .append_pair("export", "download");
                set.files.push(ResolvedFile {
                    url: url.to_string(),
                    path: format!("{prefix}{name}"),
                    ..ResolvedFile::default()
                });
            }
        }
    }
    Ok(set)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "1AbCdEfGhIjKlMnOpQrStUvWxYz012345";

    #[test]
    fn addresses_are_read() {
        let p = |s: &str| parse_url(&Url::parse(s).unwrap());
        assert_eq!(
            p(&format!("https://drive.google.com/file/d/{ID}/view?usp=sharing")),
            Some(DriveItem::File(ID.into()))
        );
        assert_eq!(
            p(&format!("https://drive.google.com/uc?id={ID}&export=download")),
            Some(DriveItem::File(ID.into()))
        );
        assert_eq!(
            p(&format!("https://drive.google.com/drive/u/0/folders/{ID}")),
            Some(DriveItem::Folder(ID.into()))
        );
        assert_eq!(
            p(&format!("https://docs.google.com/spreadsheets/d/{ID}/edit#gid=0")),
            Some(DriveItem::Doc(DocKind::Spreadsheet, ID.into()))
        );
        assert_eq!(p("https://drive.google.com/file/d/../view"), None);
    }

    #[test]
    fn the_confirm_page_gives_a_drive_address_only() {
        let allowed = Url::parse("https://drive.usercontent.google.com/").unwrap();
        let page = format!(
            r#"<html><p>Google Drive can't scan this file for viruses.</p>
            <form id="download-form" action="https://drive.usercontent.google.com/download" method="get">
            <input type="submit" value="Download anyway"/>
            <input type="hidden" name="id" value="{ID}"><input type="hidden" name="export" value="download">
            <input type="hidden" name="confirm" value="t"><input type="hidden" name="uuid" value="0c2d-11">
            <input type="hidden" name="evil" value="x"></form></html>"#
        );
        let u = parse_confirm_page(&page, &allowed).unwrap();
        assert_eq!(u.host_str(), Some("drive.usercontent.google.com"));
        let q: Vec<(String, String)> = u.query_pairs().map(|(k, v)| (k.into(), v.into())).collect();
        assert!(q.contains(&("confirm".into(), "t".into())));
        assert!(!q.iter().any(|(k, _)| k == "evil"));
        let elsewhere = page.replace(
            "https://drive.usercontent.google.com/download",
            "https://evil.example/steal",
        );
        assert_eq!(parse_confirm_page(&elsewhere, &allowed), None);
    }

    #[test]
    fn folder_views_list_files_and_folders() {
        let html = format!(
            r#"<div class="flip-entry" id="entry-{ID}" tabindex="0"><a href="https://drive.google.com/file/d/{ID}/view?usp=drive_web"><div class="flip-entry-title">Report &amp; data.pdf</div></a></div>
            <div class="flip-entry" id="entry-2AbCdEfGhIjKlMnOpQrSt" tabindex="0"><a href="https://drive.google.com/drive/folders/2AbCdEfGhIjKlMnOpQrSt"><div class="flip-entry-title">Photos</div></a></div>
            <div class="flip-entry" id="entry-3AbCdEfGhIjKlMnOpQrSt"><a href="x"><div class="flip-entry-title">..</div></a></div>"#
        );
        assert_eq!(
            parse_folder_view(&html),
            vec![
                (ID.to_string(), "Report & data.pdf".to_string(), false),
                ("2AbCdEfGhIjKlMnOpQrSt".to_string(), "Photos".to_string(), true)
            ]
        );
    }
}
