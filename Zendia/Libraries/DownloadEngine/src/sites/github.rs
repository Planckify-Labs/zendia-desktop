// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! GitHub releases, tags and folders. Release assets keep the SHA-256 GitHub publishes; folders are read at a
//! commit (the branch or tag is resolved first) through the tree API. Addresses are built from the owner, the
//! repository, the tag or commit and the validated name or path.

use super::{ResolvedFile, ResolvedSet, encode_path, get_json, next_link, safe_path, sha256_hex};
use crate::error::EngineError;
use crate::folders::plain_name;
use crate::transfer::EngineOptions;
use url::Url;
use zendia_download_protocol::DownloadSpec;

/// Where GitHub's web pages, API and raw files are (a lab in tests).
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub web: Url,
    pub api: Url,
    pub raw: Url,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            web: Url::parse("https://github.com/").expect("static"),
            api: Url::parse("https://api.github.com/").expect("static"),
            raw: Url::parse("https://raw.githubusercontent.com/").expect("static"),
        }
    }
}

/// What a GitHub address points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GhTarget {
    /// A release by tag, or the latest one (`tag` is `None`).
    Release {
        owner: String,
        repo: String,
        tag: Option<String>,
    },
    /// Every tag, as source archives.
    Tags { owner: String, repo: String },
    /// A folder (or the whole repository) at a branch, tag or commit; `reference` `None` is the default branch.
    Tree {
        owner: String,
        repo: String,
        reference: Option<String>,
        path: String,
    },
}

fn plain_part(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && s != "."
        && s != ".."
}

/// Reads a github.com address.
pub fn parse_url(url: &Url) -> Option<GhTarget> {
    let segs: Vec<String> = url
        .path_segments()?
        .filter(|s| !s.is_empty())
        .map(|s| percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned())
        .collect();
    if segs.len() < 2 || !plain_part(&segs[0]) || !plain_part(&segs[1]) {
        return None;
    }
    let (owner, repo) = (segs[0].clone(), segs[1].trim_end_matches(".git").to_string());
    match segs.get(2).map(String::as_str) {
        None => Some(GhTarget::Tree {
            owner,
            repo,
            reference: None,
            path: String::new(),
        }),
        Some("releases") => match (segs.get(3).map(String::as_str), segs.get(4)) {
            (None | Some("latest"), _) => Some(GhTarget::Release { owner, repo, tag: None }),
            (Some("tag"), Some(tag)) if !tag.is_empty() => Some(GhTarget::Release {
                owner,
                repo,
                tag: Some(tag.clone()),
            }),
            _ => None,
        },
        Some("tags") => Some(GhTarget::Tags { owner, repo }),
        Some("tree") => {
            let reference = segs.get(3)?.clone();
            let path = segs[4..].join("/");
            let path = if path.is_empty() { path } else { safe_path(&path)? };
            Some(GhTarget::Tree {
                owner,
                repo,
                reference: Some(reference),
                path,
            })
        }
        _ => None,
    }
}

/// A release asset: name, size and published SHA-256.
pub type Asset = (String, Option<u64>, Option<String>);
/// A file of a tree: its path below the folder, its full path and its size.
pub type TreeFile = (String, String, Option<u64>);

/// Assets of a release answer: name, size and published SHA-256.
pub fn parse_release(json: &serde_json::Value) -> Option<(String, Vec<Asset>)> {
    let tag = json.get("tag_name")?.as_str()?.to_string();
    let assets = json
        .get("assets")?
        .as_array()?
        .iter()
        .filter_map(|a| {
            let name = plain_name(a.get("name")?.as_str()?)?;
            let size = a.get("size").and_then(|s| s.as_u64());
            let sha = a.get("digest").and_then(|d| d.as_str()).and_then(sha256_hex);
            Some((name, size, sha))
        })
        .collect();
    Some((tag, assets))
}

/// Files of a tree answer under `prefix`: path below the prefix, full path and size; and whether GitHub cut the
/// list short.
pub fn parse_tree(json: &serde_json::Value, prefix: &str) -> Option<(Vec<TreeFile>, bool)> {
    let truncated = json.get("truncated").and_then(|t| t.as_bool()).unwrap_or(false);
    let items = json.get("tree")?.as_array()?;
    let files = items
        .iter()
        .filter(|i| i.get("type").and_then(|t| t.as_str()) == Some("blob"))
        .filter_map(|i| {
            let path = safe_path(i.get("path")?.as_str()?)?;
            let rel = if prefix.is_empty() {
                path.clone()
            } else {
                path.strip_prefix(&format!("{prefix}/"))?.to_string()
            };
            Some((rel, path, i.get("size").and_then(|s| s.as_u64())))
        })
        .collect();
    Some((files, truncated))
}

const ACCEPT: (&str, &str) = ("Accept", "application/vnd.github+json");

fn commit_of(json: &serde_json::Value) -> Option<String> {
    let sha = json.get("sha")?.as_str()?;
    (sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())).then(|| sha.to_ascii_lowercase())
}

/// The files a GitHub address stands for.
pub async fn expand(
    spec: &DownloadSpec,
    options: &EngineOptions,
    url: &Url,
    ends: &Endpoints,
) -> Result<ResolvedSet, EngineError> {
    let target = parse_url(url).ok_or_else(|| EngineError::protocol("not a GitHub release, tag or folder address"))?;
    let join = |base: &Url, p: &str| base.join(p).map_err(|e| EngineError::protocol(e.to_string()));
    match target {
        GhTarget::Release { owner, repo, tag } => {
            let api = match &tag {
                Some(t) => join(
                    &ends.api,
                    &format!("repos/{owner}/{repo}/releases/tags/{}", encode_path(t)),
                )?,
                None => join(&ends.api, &format!("repos/{owner}/{repo}/releases/latest"))?,
            };
            let (_, json) = get_json(spec, options, &api, &[ACCEPT]).await?;
            let (tag, assets) = parse_release(&json)
                .ok_or_else(|| EngineError::protocol("GitHub's release answer has no assets list"))?;
            let files = assets
                .into_iter()
                .map(|(name, size, sha256)| {
                    Ok(ResolvedFile {
                        url: join(
                            &ends.web,
                            &format!(
                                "{owner}/{repo}/releases/download/{}/{}",
                                encode_path(&tag),
                                encode_path(&name)
                            ),
                        )?
                        .to_string(),
                        path: name,
                        size,
                        sha256,
                        cookie: None,
                    })
                })
                .collect::<Result<_, EngineError>>()?;
            Ok(ResolvedSet {
                title: format!("{owner}/{repo} {tag}"),
                files,
                truncated: None,
            })
        }
        GhTarget::Tags { owner, repo } => {
            let mut page = join(&ends.api, &format!("repos/{owner}/{repo}/tags"))?;
            page.set_query(Some("per_page=100"));
            let mut files = Vec::new();
            for _ in 0..super::MAX_PAGES {
                let (head, json) = get_json(spec, options, &page, &[ACCEPT]).await?;
                for t in json.as_array().into_iter().flatten() {
                    let Some(name) = t.get("name").and_then(|n| n.as_str()) else {
                        continue;
                    };
                    if name.is_empty() || name.contains(['\0', '\\']) || name.split('/').any(|p| p == "..") {
                        continue;
                    }
                    let file = format!("{repo}-{}.tar.gz", name.replace('/', "-"));
                    files.push(ResolvedFile {
                        url: join(
                            &ends.web,
                            &format!("{owner}/{repo}/archive/refs/tags/{}.tar.gz", encode_path(name)),
                        )?
                        .to_string(),
                        path: file,
                        size: None,
                        sha256: None,
                        cookie: None,
                    });
                }
                match next_link(&head, &ends.api) {
                    Some(next) => page = next,
                    None => break,
                }
            }
            Ok(ResolvedSet {
                title: format!("{owner}/{repo} tags"),
                files,
                truncated: None,
            })
        }
        GhTarget::Tree {
            owner,
            repo,
            reference,
            path,
        } => {
            let reference = match reference {
                Some(r) => r,
                None => {
                    let (_, info) = get_json(
                        spec,
                        options,
                        &join(&ends.api, &format!("repos/{owner}/{repo}"))?,
                        &[ACCEPT],
                    )
                    .await?;
                    info.get("default_branch")
                        .and_then(|b| b.as_str())
                        .map(str::to_string)
                        .ok_or_else(|| EngineError::protocol("GitHub did not say the default branch"))?
                }
            };
            let (_, commit) = get_json(
                spec,
                options,
                &join(
                    &ends.api,
                    &format!("repos/{owner}/{repo}/commits/{}", encode_path(&reference)),
                )?,
                &[ACCEPT],
            )
            .await?;
            let sha = commit_of(&commit).ok_or_else(|| EngineError::protocol("GitHub did not say the commit"))?;
            let mut tree_url = join(&ends.api, &format!("repos/{owner}/{repo}/git/trees/{sha}"))?;
            tree_url.set_query(Some("recursive=1"));
            let (_, tree) = get_json(spec, options, &tree_url, &[ACCEPT]).await?;
            let (entries, cut) =
                parse_tree(&tree, &path).ok_or_else(|| EngineError::protocol("GitHub's tree answer is not a tree"))?;
            let files = entries
                .into_iter()
                .map(|(rel, full, size)| {
                    Ok(ResolvedFile {
                        url: join(&ends.raw, &format!("{owner}/{repo}/{sha}/{}", encode_path(&full)))?.to_string(),
                        path: rel,
                        size,
                        sha256: None,
                        cookie: None,
                    })
                })
                .collect::<Result<_, EngineError>>()?;
            Ok(ResolvedSet {
                title: format!("{owner}/{repo}@{}", &sha[..7]),
                files,
                truncated: cut.then(|| "GitHub cut the file list short (the repository is very large)".to_string()),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read() {
        let p = |s: &str| parse_url(&Url::parse(s).unwrap());
        assert_eq!(
            p("https://github.com/o/r/releases/tag/v1.2").unwrap(),
            GhTarget::Release {
                owner: "o".into(),
                repo: "r".into(),
                tag: Some("v1.2".into())
            }
        );
        assert!(matches!(
            p("https://github.com/o/r/releases/latest"),
            Some(GhTarget::Release { tag: None, .. })
        ));
        assert!(matches!(
            p("https://github.com/o/r.git"),
            Some(GhTarget::Tree { reference: None, .. })
        ));
        assert!(matches!(
            p("https://github.com/o/r/tree/main/docs/img"),
            Some(GhTarget::Tree { ref path, .. }) if path == "docs/img"
        ));
        // The address parser already folds `/../`; an encoded one inside a part is what remains to refuse.
        assert_eq!(p("https://github.com/o/r/tree/main/docs/..%2F..%2Fx"), None);
        assert_eq!(p("https://github.com/o/r/pulls"), None);
    }

    #[test]
    fn release_and_tree_answers_drop_hostile_names() {
        let sha = "c".repeat(64);
        let release = serde_json::json!({"tag_name": "v1", "assets": [
            {"name": "tool.tar.gz", "size": 10, "digest": format!("sha256:{sha}")},
            {"name": "../../evil", "size": 1},
            {"name": "a/b", "size": 1}
        ]});
        let (tag, assets) = parse_release(&release).unwrap();
        assert_eq!(tag, "v1");
        assert_eq!(assets, vec![("tool.tar.gz".to_string(), Some(10), Some(sha))]);
        let tree = serde_json::json!({"truncated": true, "tree": [
            {"type": "tree", "path": "docs"},
            {"type": "blob", "path": "docs/a.md", "size": 3},
            {"type": "blob", "path": "docs/../../x", "size": 3},
            {"type": "blob", "path": "README.md", "size": 5}
        ]});
        let (files, cut) = parse_tree(&tree, "docs").unwrap();
        assert!(cut);
        assert_eq!(files, vec![("a.md".to_string(), "docs/a.md".to_string(), Some(3))]);
    }
}
