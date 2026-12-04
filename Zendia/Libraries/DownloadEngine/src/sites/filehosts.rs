// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! File hosts: MediaFire (file pages and folders), Rapidgator (through its API, with the account from site logins),
//! LuluStream (its free-download forms, with a growing pause between them and a cap), gofile (a guest account and
//! its contents API) and archive.org (item metadata and its storage nodes).
//!
//! Every function that reads a page or answer is pure and tested on sample text; the async ones only fetch.

use super::{ResolvedFile, ResolvedSet, encode_path, get_json, get_text, safe_path, sha256_hex};
use crate::error::EngineError;
use crate::folders::plain_name;
use crate::transfer::{EngineOptions, post_form, post_json};
use std::time::Duration;
use url::Url;
use zendia_download_protocol::{DownloadErrorKind, DownloadSpec};

fn https_on(url: &str, domain: &str) -> Option<Url> {
    let u = Url::parse(url).ok()?;
    let host = u.host_str()?.to_ascii_lowercase();
    (u.scheme() == "https" && (host == domain || host.ends_with(&format!(".{domain}")))).then_some(u)
}

fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&").replace("&#x2F;", "/").replace("&#47;", "/")
}

/// A MediaFire file: quick key, name, size, SHA-256.
pub type MediaFireFile = (String, String, Option<u64>, Option<String>);
/// A MediaFire folder answer: files, subfolders (key, name), and whether more chunks follow.
pub type MediaFireFolder = (Vec<MediaFireFile>, Vec<(String, String)>, bool);
/// A gofile folder: files (name, link, size) and subfolders (id, name).
pub type GofileChildren = (Vec<(String, Url, Option<u64>)>, Vec<(String, String)>);

// ----- MediaFire -----

/// The direct address on a MediaFire file page: the download button's link (plain or base64 "scrambled").
pub fn mediafire_direct_link(html: &str, domain: &str) -> Option<Url> {
    let at = html.find("id=\"downloadButton\"")?;
    let start = html[..at].rfind('<')?;
    let end = html[at..].find('>')? + at;
    let tag = &html[start..=end];
    let pick = |name: &str| -> Option<String> {
        let key = format!("{name}=\"");
        let s = tag.find(&key)? + key.len();
        let e = tag[s..].find('"')?;
        Some(decode_entities(&tag[s..s + e]))
    };
    if let Some(scrambled) = pick("data-scrambled-url") {
        use base64::Engine;
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(scrambled.trim())
            && let Some(u) = String::from_utf8(bytes).ok().and_then(|s| https_on(&s, domain))
        {
            return Some(u);
        }
    }
    pick("href").and_then(|h| https_on(&h, domain))
}

/// The files and subfolders of a MediaFire folder answer (`get_content.php`), and whether more chunks follow.
pub fn mediafire_folder(json: &serde_json::Value) -> Option<MediaFireFolder> {
    let content = json.get("response")?.get("folder_content")?;
    let files = content
        .get("files")
        .and_then(|f| f.as_array())
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let key = f.get("quickkey")?.as_str()?;
            if !key.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return None;
            }
            let name = plain_name(f.get("filename")?.as_str()?)?;
            let size = f
                .get("size")
                .and_then(|s| s.as_str().and_then(|s| s.parse().ok()).or(s.as_u64()));
            let hash = f.get("hash").and_then(|h| h.as_str()).and_then(sha256_hex);
            Some((key.to_string(), name, size, hash))
        })
        .collect();
    let folders = content
        .get("folders")
        .and_then(|f| f.as_array())
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let key = f.get("folderkey")?.as_str()?;
            key.bytes().all(|b| b.is_ascii_alphanumeric()).then_some(())?;
            Some((key.to_string(), plain_name(f.get("name")?.as_str()?)?))
        })
        .collect();
    let more = content.get("more_chunks").and_then(|m| m.as_str()) == Some("yes");
    Some((files, folders, more))
}

/// The key of a MediaFire file or folder address.
pub fn mediafire_key(url: &Url) -> Option<(bool, String)> {
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    match segs.as_slice() {
        ["file", key, ..] | ["file_premium", key, ..] if key.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            Some((false, key.to_string()))
        }
        ["folder", key, ..] if key.bytes().all(|b| b.is_ascii_alphanumeric()) => Some((true, key.to_string())),
        _ => None,
    }
}

/// The direct address behind a MediaFire file page.
pub async fn mediafire_resolve(spec: &DownloadSpec, options: &EngineOptions, page: &Url) -> Result<Url, EngineError> {
    let (_, html) = get_text(spec, options, page, &[]).await?;
    let domain = if page.host_str().is_some_and(|h| h.ends_with("mediafire.com")) {
        "mediafire.com".to_string()
    } else {
        page.host_str().unwrap_or_default().to_string()
    };
    mediafire_direct_link(&html, &domain).ok_or_else(|| {
        EngineError::new(
            DownloadErrorKind::NotFound,
            "MediaFire shows no download for this file (removed, or private)",
            false,
        )
    })
}

/// The files of a MediaFire folder and its subfolders (at most `max_folders` folders).
pub async fn mediafire_expand(
    spec: &DownloadSpec,
    options: &EngineOptions,
    web: &Url,
    folder_key: &str,
    max_folders: usize,
) -> Result<ResolvedSet, EngineError> {
    let mut set = ResolvedSet {
        title: "MediaFire folder".into(),
        ..ResolvedSet::default()
    };
    let mut queue = std::collections::VecDeque::from([(folder_key.to_string(), String::new())]);
    let mut done = 0;
    while let Some((key, prefix)) = queue.pop_front() {
        done += 1;
        for content_type in ["files", "folders"] {
            for chunk in 1..=super::MAX_PAGES {
                let mut api = web
                    .join("api/1.5/folder/get_content.php")
                    .map_err(|e| EngineError::protocol(e.to_string()))?;
                api.query_pairs_mut()
                    .append_pair("folder_key", &key)
                    .append_pair("content_type", content_type)
                    .append_pair("chunk", &chunk.to_string())
                    .append_pair("response_format", "json");
                let (_, json) = get_json(spec, options, &api, &[]).await?;
                let (files, folders, more) = mediafire_folder(&json)
                    .ok_or_else(|| EngineError::protocol("MediaFire's folder answer is not one"))?;
                for (quickkey, name, size, sha256) in files {
                    set.files.push(ResolvedFile {
                        url: web
                            .join(&format!("file/{quickkey}/{}/file", encode_path(&name)))
                            .map_err(|e| EngineError::protocol(e.to_string()))?
                            .to_string(),
                        path: format!("{prefix}{name}"),
                        size,
                        sha256,
                        cookie: None,
                    });
                }
                for (sub, name) in folders {
                    if done + queue.len() < max_folders {
                        queue.push_back((sub, format!("{prefix}{name}/")));
                    } else {
                        set.truncated
                            .get_or_insert_with(|| format!("stopped at {max_folders} folders"));
                    }
                }
                if !more {
                    break;
                }
            }
        }
    }
    Ok(set)
}

// ----- Rapidgator -----

/// The file id of a Rapidgator address.
pub fn rapidgator_file_id(url: &Url) -> Option<String> {
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    match segs.as_slice() {
        ["file", id, ..] if (16..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            Some(id.to_string())
        }
        _ => None,
    }
}

/// The token of a login answer, or why it failed.
pub fn rapidgator_token(json: &serde_json::Value) -> Result<String, String> {
    if json.get("status").and_then(|s| s.as_u64()) != Some(200) {
        return Err(json
            .get("details")
            .and_then(|d| d.as_str())
            .unwrap_or("the login was refused")
            .to_string());
    }
    json.get("response")
        .and_then(|r| r.get("token"))
        .and_then(|t| t.as_str())
        .filter(|t| !t.is_empty() && t.len() < 256)
        .map(str::to_string)
        .ok_or_else(|| "the login answer has no token".to_string())
}

/// The direct address of a download answer, when it is on Rapidgator.
pub fn rapidgator_download(json: &serde_json::Value, domain: &str) -> Option<Url> {
    let u = json.get("response")?.get("download_url")?.as_str()?;
    https_on(u, domain).or_else(|| https_on(u, "rg.to"))
}

/// A fresh direct address for a Rapidgator file, through its API with the account from site logins. Called again
/// when a direct address expires.
pub async fn rapidgator_resolve(
    spec: &DownloadSpec,
    options: &EngineOptions,
    api: &Url,
    file_id: &str,
) -> Result<Url, EngineError> {
    let auth = spec.auth.as_ref().filter(|a| !a.username.is_empty()).ok_or_else(|| {
        EngineError::new(
            DownloadErrorKind::AuthRequired,
            "Rapidgator needs an account: add a site login for rapidgator.net",
            false,
        )
    })?;
    // The API takes the login in the address; keep it out of the Authorization header too.
    let mut plain = spec.clone();
    plain.auth = None;
    let mut login = api
        .join("api/v2/user/login")
        .map_err(|e| EngineError::protocol(e.to_string()))?;
    login
        .query_pairs_mut()
        .append_pair("login", &auth.username)
        .append_pair("password", &auth.password);
    let (_, json) = get_json(&plain, options, &login, &[]).await?;
    let token = rapidgator_token(&json)
        .map_err(|why| EngineError::new(DownloadErrorKind::AuthRequired, format!("Rapidgator: {why}"), false))?;
    let mut dl = api
        .join("api/v2/file/download")
        .map_err(|e| EngineError::protocol(e.to_string()))?;
    dl.query_pairs_mut()
        .append_pair("file_id", file_id)
        .append_pair("token", &token);
    let (_, json) = get_json(&plain, options, &dl, &[]).await?;
    let domain = api
        .host_str()
        .map(|h| h.trim_start_matches("api.").to_string())
        .unwrap_or_default();
    rapidgator_download(
        &json,
        if domain.ends_with("rapidgator.net") {
            "rapidgator.net"
        } else {
            &domain
        },
    )
    .ok_or_else(|| EngineError::protocol("Rapidgator did not give a download address"))
}

// ----- LuluStream (free-download forms) -----

/// What a LuluStream page asks for next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LuluStep {
    /// Post these fields after waiting this many seconds.
    Post {
        fields: Vec<(String, String)>,
        wait_secs: u64,
    },
    /// The video's address.
    Direct(Url),
}

/// Reads a LuluStream page: the direct address when it shows one, else its next form.
pub fn lulu_step(html: &str, domain: &str) -> Option<LuluStep> {
    for marker in ["file:\"", "file: \"", "href=\""] {
        let mut from = 0;
        while let Some(at) = html[from..].find(marker) {
            let s = from + at + marker.len();
            let Some(e) = html[s..].find('"') else {
                break;
            };
            let candidate = decode_entities(&html[s..s + e]);
            from = s + e;
            let lower = candidate.to_ascii_lowercase();
            let media = [".mp4", ".m3u8", ".mkv", ".webm"]
                .iter()
                .any(|x| lower.split('?').next().unwrap_or("").ends_with(x));
            if media && let Some(u) = https_on(&candidate, domain) {
                return Some(LuluStep::Direct(u));
            }
        }
    }
    let form = html.find("name=\"op\"")?;
    let start = html[..form].rfind("<form")?;
    let end = html[start..].find("</form>").map_or(html.len(), |e| start + e);
    let mut fields = Vec::new();
    for chunk in html[start..end].split("<input").skip(1) {
        let tag = &chunk[..chunk.find('>').unwrap_or(chunk.len())];
        if !tag.contains("type=\"hidden\"") && !tag.contains("name=\"op\"") {
            continue;
        }
        let get = |k: &str| {
            let key = format!("{k}=\"");
            let s = tag.find(&key)? + key.len();
            let e = tag[s..].find('"')?;
            Some(tag[s..s + e].to_string())
        };
        if let (Some(n), Some(v)) = (get("name"), get("value"))
            && n.len() <= 64
            && v.len() <= 512
        {
            fields.push((n, v));
        }
    }
    let wait_secs = html
        .find("id=\"countdown\"")
        .and_then(|at| {
            let s = html[at..].find('>')? + at + 1;
            let digits: String = html[s..]
                .chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().ok()
        })
        .unwrap_or(0);
    (!fields.is_empty()).then_some(LuluStep::Post { fields, wait_secs })
}

/// The most forms posted, and the longest pause between them.
pub const LULU_MAX_POSTS: u32 = 4;
pub const LULU_MAX_PAUSE_SECS: u64 = 30;

/// The pause before post `n` (from 1): what the page asks, at least a growing minimum, at most the cap.
pub fn lulu_pause(n: u32, asked: u64) -> Duration {
    Duration::from_secs(asked.max(2u64 << n.min(4)).min(LULU_MAX_PAUSE_SECS))
}

/// The video address behind a LuluStream page, posting its forms in turn.
pub async fn lulu_resolve(spec: &DownloadSpec, options: &EngineOptions, page: &Url) -> Result<Url, EngineError> {
    let domain = page
        .host_str()
        .unwrap_or_default()
        .trim_start_matches("www.")
        .to_string();
    let (_, mut html) = get_text(spec, options, page, &[]).await?;
    for n in 1..=LULU_MAX_POSTS {
        match lulu_step(&html, &domain) {
            Some(LuluStep::Direct(u)) => return Ok(u),
            Some(LuluStep::Post { fields, wait_secs }) => {
                tokio::time::sleep(lulu_pause(n, wait_secs)).await;
                let mut s = spec.clone();
                s.referrer = Some(page.to_string());
                html = post_form(&s, options, page, &fields, super::MAX_ANSWER_BYTES).await?.2;
            }
            None => break,
        }
    }
    Err(EngineError::new(
        DownloadErrorKind::Other,
        "LuluStream did not give a video address (the page changed, or it wants a browser)",
        false,
    ))
}

// ----- gofile -----

/// The content id of a gofile address.
pub fn gofile_id(url: &Url) -> Option<String> {
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    match segs.as_slice() {
        ["d", id] if (4..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            Some(id.to_string())
        }
        _ => None,
    }
}

/// The website token in gofile's script (`wt: "…"`), when it is there.
pub fn gofile_website_token(js: &str) -> Option<String> {
    for key in ["wt:", "wt =", "wt=", "\"wt\":"] {
        if let Some(at) = js.find(key) {
            let rest = &js[at + key.len()..];
            let s = rest.find('"')? + 1;
            let e = rest[s..].find('"')? + s;
            let t = &rest[s..e];
            if !t.is_empty() && t.len() <= 64 && t.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Some(t.to_string());
            }
        }
    }
    None
}

/// The files and subfolders of a gofile contents answer: (name, link, size) and folder ids with names.
pub fn gofile_children(json: &serde_json::Value, domain: &str) -> Option<GofileChildren> {
    if json.get("status").and_then(|s| s.as_str()) != Some("ok") {
        return None;
    }
    let children = json.get("data")?.get("children")?.as_object()?;
    let mut files = Vec::new();
    let mut folders = Vec::new();
    for (id, c) in children {
        let Some(name) = c.get("name").and_then(|n| n.as_str()).and_then(plain_name) else {
            continue;
        };
        match c.get("type").and_then(|t| t.as_str()) {
            Some("file") => {
                if let Some(link) = c.get("link").and_then(|l| l.as_str()).and_then(|l| https_on(l, domain)) {
                    files.push((name, link, c.get("size").and_then(|s| s.as_u64())));
                }
            }
            Some("folder") if id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') => {
                folders.push((id.clone(), name));
            }
            _ => {}
        }
    }
    Some((files, folders))
}

/// The files of a gofile folder, with a guest account.
pub async fn gofile_expand(
    spec: &DownloadSpec,
    options: &EngineOptions,
    api: &Url,
    web: &Url,
    id: &str,
    max_folders: usize,
) -> Result<ResolvedSet, EngineError> {
    let (_, _, body) = post_json(
        spec,
        options,
        &api.join("accounts").map_err(|e| EngineError::protocol(e.to_string()))?,
        None,
        1 << 20,
    )
    .await?;
    let account: serde_json::Value =
        serde_json::from_str(&body).map_err(|_| EngineError::protocol("gofile did not make a guest account"))?;
    let token = account
        .get("data")
        .and_then(|d| d.get("token"))
        .and_then(|t| t.as_str())
        .filter(|t| t.bytes().all(|b| b.is_ascii_alphanumeric()))
        .ok_or_else(|| EngineError::protocol("gofile did not make a guest account"))?
        .to_string();
    let wt = match get_text(
        spec,
        options,
        &web.join("dist/js/global.js")
            .map_err(|e| EngineError::protocol(e.to_string()))?,
        &[],
    )
    .await
    {
        Ok((_, js)) => gofile_website_token(&js),
        Err(_) => None,
    }
    .unwrap_or_else(|| "4fd6sg89d7s6".to_string());
    let domain = web
        .host_str()
        .unwrap_or("gofile.io")
        .trim_start_matches("www.")
        .to_string();
    let bearer = format!("Bearer {token}");
    let cookie = format!("accountToken={token}");
    let mut set = ResolvedSet {
        title: format!("gofile {id}"),
        ..ResolvedSet::default()
    };
    let mut queue = std::collections::VecDeque::from([(id.to_string(), String::new())]);
    let mut done = 0;
    while let Some((folder, prefix)) = queue.pop_front() {
        done += 1;
        let mut url = api
            .join(&format!("contents/{folder}"))
            .map_err(|e| EngineError::protocol(e.to_string()))?;
        url.query_pairs_mut().append_pair("wt", &wt);
        let (_, json) = get_json(spec, options, &url, &[("Authorization", &bearer)]).await?;
        let (files, folders) = gofile_children(&json, &domain).ok_or_else(|| {
            EngineError::new(
                DownloadErrorKind::NotFound,
                "gofile says the folder is gone or private",
                false,
            )
        })?;
        for (name, link, size) in files {
            set.files.push(ResolvedFile {
                url: link.to_string(),
                path: format!("{prefix}{name}"),
                size,
                sha256: None,
                cookie: Some(cookie.clone()),
            });
        }
        for (sub, name) in folders {
            if done + queue.len() < max_folders {
                queue.push_back((sub, format!("{prefix}{name}/")));
            } else {
                set.truncated
                    .get_or_insert_with(|| format!("stopped at {max_folders} folders"));
            }
        }
    }
    Ok(set)
}

// ----- archive.org -----

/// The item of an archive.org address.
pub fn archive_item(url: &Url) -> Option<String> {
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    match segs.as_slice() {
        ["details" | "download", id, ..]
            if !id.is_empty()
                && id.len() <= 100
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                && *id != ".." =>
        {
            Some(id.to_string())
        }
        _ => None,
    }
}

/// The files of an item's metadata, addressed on its storage node when the node is archive.org's.
pub fn archive_files(json: &serde_json::Value, item: &str, web: &Url, node_domain: &str) -> Option<Vec<ResolvedFile>> {
    let node = json
        .get("d1")
        .or_else(|| json.get("server"))
        .and_then(|s| s.as_str())
        .filter(|s| s.ends_with(node_domain) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b)));
    let dir = json
        .get("dir")
        .and_then(|d| d.as_str())
        .filter(|d| d.starts_with('/') && !d.contains("..") && !d.contains(['?', '#', '\\']));
    let files = json.get("files")?.as_array()?;
    Some(
        files
            .iter()
            .filter_map(|f| {
                let name = safe_path(f.get("name")?.as_str()?)?;
                let url = match (node, dir) {
                    (Some(n), Some(d)) => format!("https://{n}{d}/{}", encode_path(&name)),
                    _ => web
                        .join(&format!("download/{item}/{}", encode_path(&name)))
                        .ok()?
                        .to_string(),
                };
                let size = f
                    .get("size")
                    .and_then(|s| s.as_str().and_then(|s| s.parse().ok()).or(s.as_u64()));
                Some(ResolvedFile {
                    url,
                    path: name,
                    size,
                    sha256: None,
                    cookie: None,
                })
            })
            .collect(),
    )
}

/// The files of an archive.org item.
pub async fn archive_expand(
    spec: &DownloadSpec,
    options: &EngineOptions,
    web: &Url,
    item: &str,
) -> Result<ResolvedSet, EngineError> {
    let meta = web
        .join(&format!("metadata/{item}"))
        .map_err(|e| EngineError::protocol(e.to_string()))?;
    let (_, json) = get_json(spec, options, &meta, &[]).await?;
    let node_domain = if web.host_str().is_some_and(|h| h.ends_with("archive.org")) {
        ".archive.org".to_string()
    } else {
        web.host_str().unwrap_or_default().to_string()
    };
    let files = archive_files(&json, item, web, &node_domain)
        .ok_or_else(|| EngineError::new(DownloadErrorKind::NotFound, "archive.org has no such item", false))?;
    Ok(ResolvedSet {
        title: format!("archive.org {item}"),
        files,
        truncated: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mediafire_pages_and_folders() {
        let page = r#"<a class="input popsok" aria-label="Download file" href="https://download1234.mediafire.com/abc/key/file.zip" id="downloadButton" rel="nofollow">Download (12MB)</a>"#;
        assert_eq!(
            mediafire_direct_link(page, "mediafire.com").unwrap().as_str(),
            "https://download1234.mediafire.com/abc/key/file.zip"
        );
        let scrambled = format!(
            r#"<a href="javascript:void(0)" data-scrambled-url="{}" id="downloadButton">"#,
            {
                use base64::Engine;
                base64::engine::general_purpose::STANDARD.encode("https://download9.mediafire.com/x/y.bin")
            }
        );
        assert!(mediafire_direct_link(&scrambled, "mediafire.com").is_some());
        let evil = page.replace("download1234.mediafire.com", "evil.example");
        assert_eq!(mediafire_direct_link(&evil, "mediafire.com"), None);
        let json = serde_json::json!({"response": {"folder_content": {"more_chunks": "no",
            "files": [{"quickkey": "abc123", "filename": "a.zip", "size": "42", "hash": "f".repeat(64)},
                      {"quickkey": "zz", "filename": "../evil", "size": "1"}],
            "folders": [{"folderkey": "fold1", "name": "Sub"}]}}});
        let (files, folders, more) = mediafire_folder(&json).unwrap();
        assert_eq!(
            files,
            vec![("abc123".into(), "a.zip".into(), Some(42), Some("f".repeat(64)))]
        );
        assert_eq!(folders, vec![("fold1".into(), "Sub".into())]);
        assert!(!more);
    }

    #[test]
    fn rapidgator_answers() {
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            rapidgator_file_id(&Url::parse(&format!("https://rapidgator.net/file/{id}/movie.mkv.html")).unwrap())
                .as_deref(),
            Some(id)
        );
        assert_eq!(
            rapidgator_token(&serde_json::json!({"status": 200, "response": {"token": "tok"}})).unwrap(),
            "tok"
        );
        assert!(rapidgator_token(&serde_json::json!({"status": 401, "details": "Wrong password"})).is_err());
        let ok = serde_json::json!({"response": {"download_url": "https://pr123.rapidgator.net/download/x"}});
        assert!(rapidgator_download(&ok, "rapidgator.net").is_some());
        let bad = serde_json::json!({"response": {"download_url": "https://evil.example/x"}});
        assert!(rapidgator_download(&bad, "rapidgator.net").is_none());
    }

    #[test]
    fn lulustream_forms_then_the_video() {
        let first = r#"<form method="POST" action=""><input type="hidden" name="op" value="download1">
            <input type="hidden" name="id" value="abc123"><input type="hidden" name="rand" value="">
            <input type="submit" name="method_free" value="Free Download"></form><span id="countdown">5</span>"#;
        assert_eq!(
            lulu_step(first, "lulustream.com"),
            Some(LuluStep::Post {
                fields: vec![
                    ("op".into(), "download1".into()),
                    ("id".into(), "abc123".into()),
                    ("rand".into(), "".into())
                ],
                wait_secs: 5
            })
        );
        let last = r#"<script>jwplayer().setup({sources: [{file:"https://cdn3.lulustream.com/hls/abc/master.m3u8?t=1"}]});</script>"#;
        assert!(matches!(lulu_step(last, "lulustream.com"), Some(LuluStep::Direct(_))));
        let elsewhere = last.replace("cdn3.lulustream.com", "evil.example");
        assert_eq!(lulu_step(&elsewhere, "lulustream.com"), None);
        assert_eq!(lulu_pause(1, 0), Duration::from_secs(4));
        assert_eq!(lulu_pause(3, 5), Duration::from_secs(16));
        assert_eq!(lulu_pause(4, 600), Duration::from_secs(LULU_MAX_PAUSE_SECS));
    }

    #[test]
    fn gofile_answers() {
        assert_eq!(
            gofile_id(&Url::parse("https://gofile.io/d/AbC123").unwrap()).as_deref(),
            Some("AbC123")
        );
        assert_eq!(
            gofile_website_token(r#"appdata.wt = "4fd6sg89d7s6";"#).as_deref(),
            Some("4fd6sg89d7s6")
        );
        let json = serde_json::json!({"status": "ok", "data": {"children": {
            "f1": {"type": "file", "name": "video.mp4", "size": 99, "link": "https://store3.gofile.io/download/web/f1/video.mp4"},
            "f2": {"type": "file", "name": "x", "link": "https://evil.example/x"},
            "d1": {"type": "folder", "name": "Extras"}}}});
        let (files, folders) = gofile_children(&json, "gofile.io").unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, "video.mp4");
        assert_eq!(folders, vec![("d1".into(), "Extras".into())]);
        assert!(gofile_children(&serde_json::json!({"status": "error-notFound"}), "gofile.io").is_none());
    }

    #[test]
    fn archive_items_use_their_storage_node() {
        let web = Url::parse("https://archive.org/").unwrap();
        assert_eq!(
            archive_item(&Url::parse("https://archive.org/details/some_item-1").unwrap()).as_deref(),
            Some("some_item-1")
        );
        let json = serde_json::json!({"d1": "ia800300.us.archive.org", "dir": "/12/items/some_item",
            "files": [{"name": "disc 1/track 01.flac", "size": "1000"}, {"name": "../x", "size": "1"}]});
        let files = archive_files(&json, "some_item", &web, ".archive.org").unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].url,
            "https://ia800300.us.archive.org/12/items/some_item/disc%201/track%2001.flac"
        );
        assert_eq!(files[0].size, Some(1000));
        let rogue = serde_json::json!({"d1": "evil.example", "dir": "/x", "files": [{"name": "a"}]});
        assert_eq!(
            archive_files(&rogue, "some_item", &web, ".archive.org").unwrap()[0].url,
            "https://archive.org/download/some_item/a"
        );
    }
}
