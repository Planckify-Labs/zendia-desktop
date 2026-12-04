// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! A ZIP on a server, read without downloading all of it: the end and the central directory come from ranged
//! requests, then each chosen entry from one more (its local header and data, up to the next entry). The entries'
//! bytes are written at their own offsets into a sparse file, from which the extractor reads, checks and writes them.

use crate::error::EngineError;
use crate::transfer::{EngineOptions, MAX_RANGE_IN_MEMORY, fetch_range, probe_download, repair_ranges};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use zendia_download_extract::zip::{
    self as zipfmt, Entry, Limits, TAIL_LEN, ZIP64_END_LEN, ZipFile, apply_zip64_end, entry_ranges, find_end,
    parse_directory,
};
use zendia_download_extract::{ExtractError, ExtractReport, Progress, writer::SafeWriter};
use zendia_download_protocol::{DownloadErrorKind, DownloadSpec, ServerToCore};

/// A ZIP's directory, read from its server.
#[derive(Clone, Debug)]
pub struct RemoteZip {
    pub entries: Vec<Entry>,
    pub directory_offset: u64,
    pub total_len: u64,
    /// The ETag or Last-Modified it was read with; later requests use it so that a changed file is refused.
    pub validator: Option<String>,
}

fn zip_error(e: zipfmt::ZipError) -> EngineError {
    EngineError::new(DownloadErrorKind::Damaged, e.to_string(), false)
}

fn extract_error(e: ExtractError) -> EngineError {
    let kind = match e {
        ExtractError::Cancelled => DownloadErrorKind::Cancelled,
        ExtractError::Damaged(_) => DownloadErrorKind::Damaged,
        _ => DownloadErrorKind::Other,
    };
    EngineError::new(kind, e.to_string(), false)
}

/// Reads the directory of the ZIP at `spec.url`.
pub async fn list_remote_zip(spec: &DownloadSpec, options: &EngineOptions) -> Result<RemoteZip, EngineError> {
    let ServerToCore::Probed {
        total_bytes,
        accepts_ranges,
        etag,
        last_modified,
        ..
    } = probe_download(0, spec, options).await?
    else {
        return Err(EngineError::protocol("unexpected probe answer"));
    };
    let total_len =
        total_bytes.ok_or_else(|| EngineError::protocol("the server does not say how large the file is"))?;
    if !accepts_ranges {
        return Err(EngineError::new(
            DownloadErrorKind::RangeRejected,
            "the server does not send parts of files, so the ZIP cannot be looked into",
            false,
        ));
    }
    let validator = etag.or(last_modified);
    let v = validator.as_deref();
    let tail_start = total_len.saturating_sub(TAIL_LEN);
    let (tail, _) = fetch_range(spec, options, tail_start, total_len, v).await?;
    let mut end = find_end(&tail, total_len).map_err(zip_error)?;
    if let Some(at) = end.zip64_end_offset {
        let (rec, _) = fetch_range(spec, options, at, at + ZIP64_END_LEN, v).await?;
        apply_zip64_end(&mut end, &rec).map_err(zip_error)?;
    }
    let limits = Limits {
        max_directory_bytes: MAX_RANGE_IN_MEMORY,
        ..Limits::default()
    };
    if end.directory_size > limits.max_directory_bytes {
        return Err(EngineError::protocol("the ZIP's directory is too large to read"));
    }
    if end.directory_offset.saturating_add(end.directory_size) > total_len {
        return Err(zip_error(zipfmt::ZipError::Truncated("central directory")));
    }
    let directory = if end.directory_size == 0 {
        Vec::new()
    } else {
        // The directory often sits inside the tail already.
        if end.directory_offset >= tail_start {
            let from = (end.directory_offset - tail_start) as usize;
            tail[from..from + end.directory_size as usize].to_vec()
        } else {
            fetch_range(
                spec,
                options,
                end.directory_offset,
                end.directory_offset + end.directory_size,
                v,
            )
            .await?
            .0
        }
    };
    let entries = parse_directory(&directory, &end, &limits).map_err(zip_error)?;
    Ok(RemoteZip {
        entries,
        directory_offset: end.directory_offset,
        total_len,
        validator,
    })
}

/// Downloads the entries at `indexes` and extracts them into `dest`.
#[allow(clippy::too_many_arguments)]
pub async fn fetch_remote_entries(
    spec: &DownloadSpec,
    options: &EngineOptions,
    zip: &RemoteZip,
    indexes: &[usize],
    dest: &Path,
    passwords: Vec<String>,
    max_bytes: u64,
    cancel: Arc<AtomicBool>,
    mut progress: impl FnMut(Progress) + Send + 'static,
) -> Result<ExtractReport, EngineError> {
    let ranges: Vec<(u64, u64)> = entry_ranges(&zip.entries, zip.directory_offset)
        .into_iter()
        .filter(|(i, r)| indexes.contains(i) && !zip.entries[*i].is_dir && r.end > r.start)
        .map(|(_, r)| (r.start, r.end))
        .collect();
    tokio::fs::create_dir_all(dest).await.map_err(|e| {
        EngineError::new(
            DownloadErrorKind::Other,
            format!("cannot create the folder: {e}"),
            false,
        )
    })?;
    let part: PathBuf = dest.join(format!(".zendia-remote-zip-{}.part", std::process::id()));
    let result = async {
        let file = tokio::fs::File::create(&part)
            .await
            .map_err(|e| EngineError::new(DownloadErrorKind::Other, e.to_string(), false))?;
        // Sparse: only the chosen entries' bytes take room on disk.
        file.set_len(zip.total_len)
            .await
            .map_err(|e| EngineError::new(DownloadErrorKind::Other, e.to_string(), false))?;
        drop(file);
        repair_ranges(spec, options, &part, &ranges, zip.validator.as_deref(), &cancel).await?;
        let (entries, directory_offset, part2, dest2, indexes2) = (
            zip.entries.clone(),
            zip.directory_offset,
            part.clone(),
            dest.to_path_buf(),
            indexes.to_vec(),
        );
        tokio::task::spawn_blocking(move || -> Result<ExtractReport, ExtractError> {
            let file = std::fs::File::open(&part2).map_err(|e| ExtractError::Io {
                what: "open the downloaded parts".into(),
                message: e.to_string(),
            })?;
            let mut zip = ZipFile::from_parts(file, entries, directory_offset);
            let mut writer = SafeWriter::new(&dest2, max_bytes, 1_000_000)?;
            let mut report =
                zipfmt::extract_entries(&mut zip, &indexes2, &mut writer, &passwords, &cancel, &mut progress)?;
            report.skipped_links = writer.skipped_links().to_vec();
            report.placed = writer.finish()?;
            Ok(report)
        })
        .await
        .map_err(|e| EngineError::new(DownloadErrorKind::Other, e.to_string(), false))?
        .map_err(extract_error)
    }
    .await;
    let _ = tokio::fs::remove_file(&part).await;
    result
}
