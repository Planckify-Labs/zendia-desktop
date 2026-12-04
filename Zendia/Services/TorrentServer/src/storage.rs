// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! File storage that saves some of a torrent's files under other names: the plain filesystem storage, given a copy
//! of the metadata with those files' paths changed. Pieces still map to files by index, so hashing and seeding work
//! as before.

use librqbit::storage::filesystem::FilesystemStorageFactory;
use librqbit::storage::{BoxStorageFactory, StorageFactory, StorageFactoryExt, TorrentStorage};
use librqbit::{ManagedTorrentShared, TorrentMetadata};
use std::collections::HashMap;
use std::io::IoSlice;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Factory for [`RenamedStorage`]. `renames` maps file index to its new path inside the torrent's folder.
#[derive(Clone)]
pub struct RenamingStorageFactory {
    renames: Arc<HashMap<usize, PathBuf>>,
}

impl RenamingStorageFactory {
    pub fn new(renames: HashMap<usize, PathBuf>) -> Self {
        Self {
            renames: Arc::new(renames),
        }
    }

    fn renamed(&self, metadata: &TorrentMetadata) -> TorrentMetadata {
        let file_infos = metadata
            .file_infos
            .iter()
            .enumerate()
            .map(|(index, info)| {
                let mut info = info.clone();
                if let Some(path) = self.renames.get(&index) {
                    info.relative_filename = path.clone();
                }
                info
            })
            .collect();
        TorrentMetadata {
            info: metadata.info.clone(),
            torrent_bytes: metadata.torrent_bytes.clone(),
            info_bytes: metadata.info_bytes.clone(),
            file_infos,
        }
    }
}

impl StorageFactory for RenamingStorageFactory {
    type Storage = RenamedStorage;

    fn create(&self, shared: &ManagedTorrentShared, metadata: &TorrentMetadata) -> anyhow::Result<RenamedStorage> {
        let renamed = Arc::new(self.renamed(metadata));
        let inner = FilesystemStorageFactory::default().create(shared, &renamed)?;
        Ok(RenamedStorage {
            inner: Box::new(inner),
            renamed,
        })
    }

    fn is_type_id(&self, type_id: std::any::TypeId) -> bool {
        // Session persistence treats a filesystem-backed torrent specially (it can find its files again); this one is
        // filesystem-backed too.
        type_id == std::any::TypeId::of::<FilesystemStorageFactory>() || type_id == std::any::TypeId::of::<Self>()
    }

    fn clone_box(&self) -> BoxStorageFactory {
        self.clone().boxed()
    }
}

/// The filesystem storage, initialised with the renamed paths whatever metadata it is handed.
pub struct RenamedStorage {
    inner: Box<dyn TorrentStorage>,
    renamed: Arc<TorrentMetadata>,
}

impl TorrentStorage for RenamedStorage {
    fn init(&mut self, shared: &ManagedTorrentShared, _metadata: &TorrentMetadata) -> anyhow::Result<()> {
        self.inner.init(shared, &self.renamed)
    }

    fn pread_exact(&self, file_id: usize, offset: u64, buf: &mut [u8]) -> anyhow::Result<()> {
        self.inner.pread_exact(file_id, offset, buf)
    }

    fn pwrite_all(&self, file_id: usize, offset: u64, buf: &[u8]) -> anyhow::Result<()> {
        self.inner.pwrite_all(file_id, offset, buf)
    }

    fn pwrite_all_vectored(&self, file_id: usize, offset: u64, bufs: [IoSlice<'_>; 2]) -> anyhow::Result<usize> {
        self.inner.pwrite_all_vectored(file_id, offset, bufs)
    }

    fn remove_file(&self, file_id: usize, filename: &Path) -> anyhow::Result<()> {
        let path = self
            .renamed
            .file_infos
            .get(file_id)
            .map(|f| f.relative_filename.clone())
            .unwrap_or_else(|| filename.to_path_buf());
        self.inner.remove_file(file_id, &path)
    }

    fn remove_directory_if_empty(&self, path: &Path) -> anyhow::Result<()> {
        self.inner.remove_directory_if_empty(path)
    }

    fn ensure_file_length(&self, file_id: usize, length: u64) -> anyhow::Result<()> {
        self.inner.ensure_file_length(file_id, length)
    }

    fn take(&self) -> anyhow::Result<Box<dyn TorrentStorage>> {
        Ok(Box::new(RenamedStorage {
            inner: self.inner.take()?,
            renamed: Arc::clone(&self.renamed),
        }))
    }
}
