// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Video streams through Zendia's engine: HLS and DASH fragments fetched in parallel with retries, AES-128 HLS
//! decrypted, written in order into one file. Other protocols are left to yt-dlp.

pub mod dash;
pub mod hls;

use crate::error::EngineError;
use crate::transfer::{EngineOptions, fetch_bytes};
use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::AsyncWriteExt;
use url::Url;
use zendia_download_protocol::{DownloadErrorKind, DownloadSpec};

/// The largest fragment kept in memory.
pub const MAX_FRAGMENT: usize = 128 * 1024 * 1024;

/// One fragment to fetch.
#[derive(Clone, Debug, PartialEq)]
pub struct Fragment {
    pub uri: Url,
    /// (length, offset) inside the file.
    pub range: Option<(u64, u64)>,
    /// AES-128: the key's address and the IV.
    pub aes: Option<(Url, [u8; 16])>,
}

/// How a fragment fetch goes.
#[derive(Clone, Copy, Debug)]
pub struct FetchPlan {
    pub concurrency: usize,
    pub retries: u32,
    /// Leave out a fragment that keeps failing instead of stopping.
    pub skip_unavailable: bool,
}

impl Default for FetchPlan {
    fn default() -> Self {
        Self {
            concurrency: 4,
            retries: 3,
            skip_unavailable: false,
        }
    }
}

/// What a fragment fetch did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FetchReport {
    pub bytes: u64,
    pub fragments: usize,
    /// Fragments left out (by index), when allowed.
    pub skipped: Vec<usize>,
}

fn decrypt(data: &mut Vec<u8>, key: &[u8; 16], iv: &[u8; 16]) -> Result<(), EngineError> {
    let len = cbc::Decryptor::<aes::Aes128>::new(key.into(), iv.into())
        .decrypt_padded_mut::<Pkcs7>(data)
        .map_err(|_| {
            EngineError::new(
                DownloadErrorKind::Damaged,
                "a fragment does not decrypt with its key",
                false,
            )
        })?
        .len();
    data.truncate(len);
    Ok(())
}

async fn fetch_with_retries(
    spec: &DownloadSpec,
    options: &EngineOptions,
    uri: &Url,
    range: Option<(u64, u64)>,
    retries: u32,
) -> Result<Vec<u8>, EngineError> {
    let mut attempt = 0;
    loop {
        match fetch_bytes(spec, options, uri, range, MAX_FRAGMENT).await {
            Ok(b) => return Ok(b),
            Err(e)
                if attempt < retries
                    && (e.retryable
                        || matches!(
                            e.kind,
                            DownloadErrorKind::Network | DownloadErrorKind::Timeout | DownloadErrorKind::ServerError
                        )) =>
            {
                attempt += 1;
                tokio::time::sleep(std::time::Duration::from_millis(200 * (1 << attempt.min(5)))).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Fetches `fragments` into `out` in order, a few at a time.
pub async fn fetch_fragments(
    spec: &DownloadSpec,
    options: &EngineOptions,
    fragments: Vec<Fragment>,
    out: &Path,
    plan: FetchPlan,
    cancel: Arc<AtomicBool>,
    mut progress: impl FnMut(usize, usize, u64) + Send,
) -> Result<FetchReport, EngineError> {
    let total = fragments.len();
    let mut keys: HashMap<Url, [u8; 16]> = HashMap::new();
    for f in &fragments {
        if let Some((key_uri, _)) = &f.aes
            && !keys.contains_key(key_uri)
        {
            let key = fetch_with_retries(spec, options, key_uri, None, plan.retries).await?;
            let key: [u8; 16] = key
                .try_into()
                .map_err(|_| EngineError::protocol("an HLS key is not 16 bytes"))?;
            keys.insert(key_uri.clone(), key);
        }
    }
    let keys = Arc::new(keys);
    let mut file = tokio::fs::File::create(out)
        .await
        .map_err(|e| EngineError::new(DownloadErrorKind::Other, format!("cannot create the file: {e}"), false))?;
    let mut report = FetchReport::default();
    let mut ready: BTreeMap<usize, Option<Vec<u8>>> = BTreeMap::new();
    let mut next_to_write = 0usize;
    let mut set = tokio::task::JoinSet::new();
    let mut queued = 0usize;
    let spec = Arc::new(spec.clone());
    let options = Arc::new(options.clone());
    while next_to_write < total {
        if cancel.load(Ordering::Relaxed) {
            set.abort_all();
            return Err(EngineError::new(DownloadErrorKind::Cancelled, "cancelled", false));
        }
        // Keep `concurrency` fetches running, and no more than a window ahead of what is written.
        while queued < total
            && set.len() < plan.concurrency.max(1)
            && queued < next_to_write + plan.concurrency.max(1) * 4
        {
            let f = fragments[queued].clone();
            let (spec, options, keys) = (Arc::clone(&spec), Arc::clone(&options), Arc::clone(&keys));
            let index = queued;
            let retries = plan.retries;
            set.spawn(async move {
                let result = async {
                    let mut data = fetch_with_retries(&spec, &options, &f.uri, f.range, retries).await?;
                    if let Some((key_uri, iv)) = &f.aes {
                        decrypt(&mut data, &keys[key_uri], iv)?;
                    }
                    Ok::<_, EngineError>(data)
                }
                .await;
                (index, result)
            });
            queued += 1;
        }
        let Some(joined) = set.join_next().await else {
            break;
        };
        let (index, result) = joined.map_err(|e| EngineError::new(DownloadErrorKind::Other, e.to_string(), false))?;
        match result {
            Ok(data) => {
                ready.insert(index, Some(data));
            }
            Err(e) if plan.skip_unavailable => {
                let _ = e;
                report.skipped.push(index);
                ready.insert(index, None);
            }
            Err(e) => {
                set.abort_all();
                return Err(EngineError::new(
                    e.kind,
                    format!("fragment {} of {total}: {}", index + 1, e.message),
                    e.retryable,
                ));
            }
        }
        while let Some(entry) = ready.remove(&next_to_write) {
            if let Some(data) = entry {
                file.write_all(&data)
                    .await
                    .map_err(|e| EngineError::new(DownloadErrorKind::Other, e.to_string(), false))?;
                report.bytes += data.len() as u64;
            }
            next_to_write += 1;
            report.fragments = next_to_write;
            progress(next_to_write, total, report.bytes);
        }
    }
    file.flush()
        .await
        .map_err(|e| EngineError::new(DownloadErrorKind::Other, e.to_string(), false))?;
    report.skipped.sort_unstable();
    Ok(report)
}

/// The fragments of an HLS media playlist (its init sections included).
pub fn hls_fragments(playlist: &hls::MediaPlaylist) -> Result<Vec<Fragment>, EngineError> {
    let mut out = Vec::new();
    for s in &playlist.segments {
        let aes = match &s.key {
            hls::Key::None => None,
            hls::Key::Aes128 { uri, .. } => Some((uri.clone(), hls::segment_iv(s))),
            hls::Key::Unsupported(m) => {
                return Err(EngineError::protocol(format!("{m} encryption is left to yt-dlp")));
            }
        };
        if let Some((uri, range)) = &s.map {
            out.push(Fragment {
                uri: uri.clone(),
                range: *range,
                aes: None,
            });
        }
        out.push(Fragment {
            uri: s.uri.clone(),
            range: s.byte_range,
            aes,
        });
    }
    Ok(out)
}

/// The fragments of a DASH representation.
pub fn dash_fragments(rep: &dash::Representation) -> Vec<Fragment> {
    rep.init
        .iter()
        .chain(rep.segments.iter())
        .map(|u| Fragment {
            uri: u.clone(),
            range: None,
            aes: None,
        })
        .collect()
}

/// Fetches an HLS stream (a media playlist, or the best variant of a master playlist) into `out`.
pub async fn download_hls(
    spec: &DownloadSpec,
    options: &EngineOptions,
    playlist: &Url,
    out: &Path,
    plan: FetchPlan,
    cancel: Arc<AtomicBool>,
    progress: impl FnMut(usize, usize, u64) + Send,
) -> Result<FetchReport, EngineError> {
    let text = String::from_utf8_lossy(&fetch_bytes(spec, options, playlist, None, 8 << 20).await?).into_owned();
    let media = match hls::parse(&text, playlist).map_err(EngineError::protocol)? {
        hls::Playlist::Media(m) => m,
        hls::Playlist::Master { variants, .. } => {
            let best = variants
                .iter()
                .max_by_key(|v| v.bandwidth)
                .ok_or_else(|| EngineError::protocol("the playlist has no variants"))?;
            let text =
                String::from_utf8_lossy(&fetch_bytes(spec, options, &best.uri, None, 8 << 20).await?).into_owned();
            match hls::parse(&text, &best.uri).map_err(EngineError::protocol)? {
                hls::Playlist::Media(m) => m,
                hls::Playlist::Master { .. } => {
                    return Err(EngineError::protocol("a variant points to another master playlist"));
                }
            }
        }
    };
    if media.live {
        return Err(EngineError::protocol("a live HLS stream; yt-dlp records it"));
    }
    fetch_fragments(spec, options, hls_fragments(&media)?, out, plan, cancel, progress).await
}
