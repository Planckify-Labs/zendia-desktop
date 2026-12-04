// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! tar (plain, gzip, xz) and single gzip or xz files.

use crate::names::safe_relative;
use crate::writer::SafeWriter;
use crate::{ExtractError, ExtractReport, Progress};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// How a stream is compressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    None,
    Gzip,
    Xz,
}

/// A reader of `path`'s decompressed bytes. xz is decoded on a thread of its own into a pipe, so that tar can read
/// it as a stream.
pub fn decompressed(path: &Path, compression: Compression) -> Result<Box<dyn Read + Send>, ExtractError> {
    let file = File::open(path).map_err(|e| ExtractError::io("open the archive", e))?;
    Ok(match compression {
        Compression::None => Box::new(BufReader::new(file)),
        Compression::Gzip => Box::new(flate2::read::MultiGzDecoder::new(BufReader::new(file))),
        Compression::Xz => {
            let (reader, mut writer) = std::io::pipe().map_err(|e| ExtractError::io("start the xz decoder", e))?;
            std::thread::Builder::new()
                .name("zendia-xz".into())
                .spawn(move || {
                    let mut input = BufReader::new(file);
                    // An error closes the pipe early; the reader then sees the stream end short.
                    let _ = lzma_rs::xz_decompress(&mut input, &mut writer);
                })
                .map_err(|e| ExtractError::io("start the xz decoder", e))?;
            Box::new(reader)
        }
    })
}

/// Extracts a tar stream through `writer`. Links are skipped; device files and the like are ignored.
pub fn extract_tar(
    path: &Path,
    compression: Compression,
    writer: &mut SafeWriter,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<ExtractReport, ExtractError> {
    let stream = decompressed(path, compression)?;
    let mut archive = tar::Archive::new(stream);
    let mut files = 0u64;
    let mut done = 0u64;
    for entry in archive.entries().map_err(ExtractError::from_read)? {
        let mut entry = entry.map_err(ExtractError::from_read)?;
        let raw = entry.path_bytes().into_owned();
        let name = String::from_utf8_lossy(&raw).into_owned();
        let rel = safe_relative(&name)?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        match entry.header().entry_type() {
            tar::EntryType::Directory => writer.create_dir(&rel)?,
            tar::EntryType::Regular | tar::EntryType::Continuous | tar::EntryType::GNUSparse => {
                let label = name.clone();
                writer.write_file(&rel, &mut entry, cancel, &mut |n| {
                    done += n;
                    progress(Progress {
                        done_bytes: done,
                        total_bytes: None,
                        current: label.clone(),
                    });
                })?;
                files += 1;
            }
            tar::EntryType::Symlink | tar::EntryType::Link => writer.skip_link(&name),
            _ => {}
        }
    }
    Ok(ExtractReport {
        files,
        bytes: done,
        ..ExtractReport::default()
    })
}

/// Decompresses a single `.gz` or `.xz` file into `name` without its extension.
pub fn extract_single(
    path: &Path,
    compression: Compression,
    writer: &mut SafeWriter,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<ExtractReport, ExtractError> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let out_name = match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_string(),
        _ => format!("{name}.out"),
    };
    let rel = PathBuf::from(safe_relative(&out_name)?.file_name().unwrap_or_default());
    let mut stream = decompressed(path, compression)?;
    let mut done = 0u64;
    let bytes = writer.write_file(&rel, &mut stream, cancel, &mut |n| {
        done += n;
        progress(Progress {
            done_bytes: done,
            total_bytes: None,
            current: out_name.clone(),
        });
    })?;
    Ok(ExtractReport {
        files: 1,
        bytes,
        ..ExtractReport::default()
    })
}

/// Reads a whole stream to check it decodes (and, for tar, that its headers hold together).
pub fn test(path: &Path, compression: Compression, is_tar: bool) -> Result<(), ExtractError> {
    let stream = decompressed(path, compression)?;
    if is_tar {
        let mut archive = tar::Archive::new(stream);
        for entry in archive.entries().map_err(ExtractError::from_read)? {
            let mut entry = entry.map_err(ExtractError::from_read)?;
            std::io::copy(&mut entry, &mut std::io::sink()).map_err(ExtractError::from_read)?;
        }
    } else {
        let mut stream = stream;
        std::io::copy(&mut stream, &mut std::io::sink()).map_err(ExtractError::from_read)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;
    use std::io::Write;

    fn tar_bytes(entries: &[(&str, &[u8])], link: Option<(&str, &str)>) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for (name, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, name, *data).unwrap();
        }
        if let Some((name, target)) = link {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            b.append_link(&mut h, name, target).unwrap();
        }
        b.into_inner().unwrap()
    }

    #[test]
    fn tar_gz_and_tar_xz_extract_and_skip_links() {
        let dir = TestDir::new("tar");
        let cancel = AtomicBool::new(false);
        let plain = tar_bytes(
            &[("pkg/a.txt", b"alpha"), ("pkg/b.txt", b"beta")],
            Some(("pkg/evil", "/etc/passwd")),
        );
        let gz = {
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(&plain).unwrap();
            e.finish().unwrap()
        };
        let xz = {
            let mut out = Vec::new();
            lzma_rs::xz_compress(&mut &plain[..], &mut out).unwrap();
            out
        };
        for (file, data, c) in [("x.tar.gz", gz, Compression::Gzip), ("x.tar.xz", xz, Compression::Xz)] {
            let path = dir.path().join(file);
            std::fs::write(&path, data).unwrap();
            let out = dir.path().join(format!("out-{file}"));
            let mut w = SafeWriter::new(&out, u64::MAX, 10).unwrap();
            let report = extract_tar(&path, c, &mut w, &cancel, &mut |_| {}).unwrap();
            assert_eq!(report.files, 2);
            assert_eq!(w.skipped_links(), ["pkg/evil"]);
            w.finish().unwrap();
            assert_eq!(std::fs::read(out.join("pkg/b.txt")).unwrap(), b"beta");
            assert!(!out.join("pkg/evil").exists());
            test(&path, c, true).unwrap();
        }
    }

    #[test]
    fn a_tar_that_climbs_out_is_refused() {
        let dir = TestDir::new("tar-slip");
        let cancel = AtomicBool::new(false);
        // tar::Builder refuses `..`, so write the name into the header by hand.
        let mut h = tar::Header::new_old();
        h.as_old_mut().name[..13].copy_from_slice(b"../../escaped");
        h.set_size(1);
        h.set_cksum();
        let mut b = tar::Builder::new(Vec::new());
        b.append(&h, &b"x"[..]).unwrap();
        let path = dir.path().join("slip.tar");
        std::fs::write(&path, b.into_inner().unwrap()).unwrap();
        let mut w = SafeWriter::new(&dir.path().join("out"), u64::MAX, 10).unwrap();
        assert!(matches!(
            extract_tar(&path, Compression::None, &mut w, &cancel, &mut |_| {}),
            Err(ExtractError::UnsafeEntry { .. })
        ));
    }

    #[test]
    fn a_single_gz_file_loses_its_extension() {
        let dir = TestDir::new("gz");
        let cancel = AtomicBool::new(false);
        let path = dir.path().join("notes.txt.gz");
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(b"notes").unwrap();
        std::fs::write(&path, e.finish().unwrap()).unwrap();
        let out = dir.path().join("out");
        let mut w = SafeWriter::new(&out, u64::MAX, 10).unwrap();
        extract_single(&path, Compression::Gzip, &mut w, &cancel, &mut |_| {}).unwrap();
        w.finish().unwrap();
        assert_eq!(std::fs::read(out.join("notes.txt")).unwrap(), b"notes");
        std::fs::write(&path, b"not gzip").unwrap();
        assert!(test(&path, Compression::Gzip, false).is_err());
    }
}
