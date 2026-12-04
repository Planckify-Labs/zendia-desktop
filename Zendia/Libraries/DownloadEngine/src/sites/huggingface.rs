// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Hugging Face models, datasets and spaces: a repository, or a folder of one, at a revision. The revision is
//! resolved to a commit first, so that every file comes from the same commit; the tree API is paged through its
//! `Link` header; file addresses are built from the repository, the commit and the validated path. The access token
//! (a site login for huggingface.co) goes only to Hugging Face's own hosts.

use super::{ResolvedFile, ResolvedSet, encode_path, get_json, next_link, safe_path, sha256_hex};
use crate::error::EngineError;
use crate::transfer::EngineOptions;
use url::Url;
use zendia_download_protocol::{DownloadErrorKind, DownloadSpec};

/// Hosts that may receive the access token.
pub fn is_token_host(url: &str) -> bool {
    Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|h| {
            h == "huggingface.co" || h.ends_with(".huggingface.co") || h == "hf.co" || h.ends_with(".hf.co")
        })
        && url.starts_with("https://")
}

/// The kind of repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoKind {
    Model,
    Dataset,
    Space,
}

impl RepoKind {
    fn api(self) -> &'static str {
        match self {
            Self::Model => "models",
            Self::Dataset => "datasets",
            Self::Space => "spaces",
        }
    }

    /// The prefix of the repository in web and file addresses.
    fn web_prefix(self) -> &'static str {
        match self {
            Self::Model => "",
            Self::Dataset => "datasets/",
            Self::Space => "spaces/",
        }
    }
}

/// What an address points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HfTarget {
    pub kind: RepoKind,
    /// `owner/name`.
    pub repo: String,
    pub revision: String,
    /// A folder or file inside the repository; empty for all of it.
    pub path: String,
    /// The address is one file (`/blob/` or `/resolve/`).
    pub single_file: bool,
}

fn plain_repo_part(s: &str) -> bool {
    !s.is_empty() && s.len() <= 96 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) && s != ".."
}

/// Reads an address on huggingface.co.
pub fn parse_url(url: &Url) -> Option<HfTarget> {
    let segs: Vec<String> = url
        .path_segments()?
        .filter(|s| !s.is_empty())
        .map(|s| percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned())
        .collect();
    let (kind, rest) = match segs.first().map(String::as_str) {
        Some("datasets") => (RepoKind::Dataset, &segs[1..]),
        Some("spaces") => (RepoKind::Space, &segs[1..]),
        Some("api" | "docs" | "blog" | "models" | "settings" | "login") => return None,
        Some(_) => (RepoKind::Model, &segs[..]),
        None => return None,
    };
    if rest.len() < 2 || !plain_repo_part(&rest[0]) || !plain_repo_part(&rest[1]) {
        return None;
    }
    let repo = format!("{}/{}", rest[0], rest[1]);
    let (revision, path, single_file) = match rest.get(2).map(String::as_str) {
        None => ("main".to_string(), String::new(), false),
        Some(mode @ ("tree" | "blob" | "resolve")) => {
            let rev = rest.get(3)?.clone();
            if rev.is_empty() || rev.contains(['\\', '\0']) {
                return None;
            }
            let path = rest[4..].join("/");
            let path = if path.is_empty() { path } else { safe_path(&path)? };
            (rev, path, mode != "tree")
        }
        Some(_) => return None,
    };
    Some(HfTarget {
        kind,
        repo,
        revision,
        path,
        single_file,
    })
}

/// Reads the commit out of a revision answer.
pub fn parse_revision(json: &serde_json::Value) -> Option<String> {
    let sha = json.get("sha")?.as_str()?;
    (sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())).then(|| sha.to_ascii_lowercase())
}

/// A file of a tree answer: its path, size and published SHA-256.
pub type TreeFile = (String, Option<u64>, Option<String>);

/// One file of a tree answer: its path, size and published SHA-256 (from LFS; small files have none).
pub fn parse_tree(json: &serde_json::Value) -> Result<Vec<TreeFile>, EngineError> {
    let items = json
        .as_array()
        .ok_or_else(|| EngineError::protocol("Hugging Face answered the file list with something else"))?;
    let mut out = Vec::new();
    for item in items {
        if item.get("type").and_then(|t| t.as_str()) != Some("file") {
            continue;
        }
        let Some(path) = item.get("path").and_then(|p| p.as_str()).and_then(safe_path) else {
            continue;
        };
        let lfs = item.get("lfs");
        let size = lfs
            .and_then(|l| l.get("size"))
            .or_else(|| item.get("size"))
            .and_then(|s| s.as_u64());
        let sha = lfs
            .and_then(|l| l.get("oid").or_else(|| l.get("sha256")))
            .and_then(|o| o.as_str())
            .and_then(sha256_hex);
        out.push((path, size, sha));
    }
    Ok(out)
}

fn gated(e: EngineError, repo: &str) -> EngineError {
    if matches!(e.kind, DownloadErrorKind::AuthRequired | DownloadErrorKind::Forbidden) {
        EngineError::new(
            DownloadErrorKind::AuthRequired,
            format!(
                "{repo} is gated or private: accept its terms on huggingface.co, then add a site login for \
                 huggingface.co with an access token as the password"
            ),
            false,
        )
    } else {
        e
    }
}

/// The files of a repository or folder at `url` (on huggingface.co, or a lab standing in for it).
pub async fn expand(spec: &DownloadSpec, options: &EngineOptions, url: &Url) -> Result<ResolvedSet, EngineError> {
    let target = parse_url(url).ok_or_else(|| EngineError::protocol("not a Hugging Face repository address"))?;
    let origin = url.join("/").map_err(|e| EngineError::protocol(e.to_string()))?;
    let api = |p: &str| origin.join(p).map_err(|e| EngineError::protocol(e.to_string()));
    let kind = target.kind.api();
    let rev = encode_path(&target.revision);
    let (_, rev_json) = get_json(
        spec,
        options,
        &api(&format!("api/{kind}/{}/revision/{rev}", target.repo))?,
        &[],
    )
    .await
    .map_err(|e| gated(e, &target.repo))?;
    let sha = parse_revision(&rev_json)
        .ok_or_else(|| EngineError::protocol("Hugging Face did not say which commit the revision is"))?;
    let file_url = |path: &str| -> Result<String, EngineError> {
        Ok(api(&format!(
            "{}{}/resolve/{sha}/{}",
            target.kind.web_prefix(),
            target.repo,
            encode_path(path)
        ))?
        .to_string())
    };
    let title = format!("{}@{}", target.repo, &sha[..7]);
    if target.single_file {
        let name = target.path.rsplit('/').next().unwrap_or(&target.path).to_string();
        return Ok(ResolvedSet {
            title,
            files: vec![ResolvedFile {
                url: file_url(&target.path)?,
                path: name,
                size: None,
                sha256: None,
                cookie: None,
            }],
            truncated: None,
        });
    }
    let mut page = api(&format!(
        "api/{kind}/{}/tree/{sha}/{}",
        target.repo,
        encode_path(&target.path)
    ))?;
    page.set_query(Some("recursive=true&expand=true"));
    let mut files = Vec::new();
    let mut truncated = None;
    for n in 0.. {
        if n >= super::MAX_PAGES {
            truncated = Some(format!("stopped after {} pages of files", super::MAX_PAGES));
            break;
        }
        let (head, json) = get_json(spec, options, &page, &[])
            .await
            .map_err(|e| gated(e, &target.repo))?;
        for (path, size, sha256) in parse_tree(&json)? {
            let rel = if target.path.is_empty() {
                path.clone()
            } else if let Some(r) = path.strip_prefix(&format!("{}/", target.path)) {
                r.to_string()
            } else {
                continue;
            };
            files.push(ResolvedFile {
                url: file_url(&path)?,
                path: rel,
                size,
                sha256,
                cookie: None,
            });
        }
        match next_link(&head, &origin) {
            Some(next) => page = next,
            None => break,
        }
    }
    Ok(ResolvedSet {
        title,
        files,
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read() {
        let p = |s: &str| parse_url(&Url::parse(s).unwrap());
        assert_eq!(
            p("https://huggingface.co/org/model").unwrap(),
            HfTarget {
                kind: RepoKind::Model,
                repo: "org/model".into(),
                revision: "main".into(),
                path: String::new(),
                single_file: false
            }
        );
        let d = p("https://huggingface.co/datasets/o/d/tree/v1.0/data/train").unwrap();
        assert_eq!(
            (d.kind, d.revision.as_str(), d.path.as_str()),
            (RepoKind::Dataset, "v1.0", "data/train")
        );
        assert!(
            p("https://huggingface.co/o/m/blob/main/config.json")
                .unwrap()
                .single_file
        );
        assert_eq!(p("https://huggingface.co/o/m/tree/main/../../etc"), None);
        assert_eq!(p("https://huggingface.co/docs/hub"), None);
        assert_eq!(p("https://huggingface.co/o"), None);
    }

    #[test]
    fn tree_answers_keep_safe_files_with_their_digests() {
        let oid = "a".repeat(64);
        let json = serde_json::json!([
            {"type": "directory", "path": "data"},
            {"type": "file", "path": "config.json", "size": 120, "oid": "0123456789012345678901234567890123456789"},
            {"type": "file", "path": "model.safetensors", "size": 133, "lfs": {"oid": oid, "size": 5_000_000_000u64}},
            {"type": "file", "path": "../../evil.sh", "size": 1},
            {"type": "file", "path": "/abs", "size": 1}
        ]);
        let files = parse_tree(&json).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0], ("config.json".into(), Some(120), None));
        assert_eq!(files[1], ("model.safetensors".into(), Some(5_000_000_000), Some(oid)));
        assert_eq!(
            parse_revision(&serde_json::json!({"sha": "ABCDEF0123456789ABCDEF0123456789ABCDEF01"})).as_deref(),
            Some("abcdef0123456789abcdef0123456789abcdef01")
        );
        assert!(parse_revision(&serde_json::json!({"sha": "../main"})).is_none());
    }

    #[test]
    fn the_token_goes_only_to_hugging_face() {
        assert!(is_token_host("https://huggingface.co/o/m/resolve/x/a"));
        assert!(is_token_host("https://cdn-lfs.hf.co/x"));
        assert!(!is_token_host("https://cas-bridge.xethub.example/x"));
        assert!(!is_token_host("http://huggingface.co/x"));
        assert!(!is_token_host("https://huggingface.co.evil.example/x"));
    }
}
