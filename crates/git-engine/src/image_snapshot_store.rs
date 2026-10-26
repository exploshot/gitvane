use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use git2::Oid;
use shared_errors::Error;

type SnapshotKey = (PathBuf, Oid);
type SnapshotPath = (PathBuf, Vec<u8>);
const MAX_IMAGE_SNAPSHOT_BYTES: usize = 256 * 1024 * 1024;

struct SnapshotEntry {
    file: File,
    size: usize,
    paths: HashSet<Vec<u8>>,
}

pub(crate) struct ImageSnapshots {
    entries: HashMap<SnapshotKey, SnapshotEntry>,
    paths: HashMap<SnapshotPath, Oid>,
    total_bytes: usize,
    byte_limit: usize,
}

impl Default for ImageSnapshots {
    fn default() -> Self {
        Self::new(MAX_IMAGE_SNAPSHOT_BYTES)
    }
}

impl ImageSnapshots {
    pub(crate) fn new(byte_limit: usize) -> Self {
        Self { entries: HashMap::new(), paths: HashMap::new(), total_bytes: 0, byte_limit }
    }

    pub(crate) fn insert(
        &mut self,
        repository: &Path,
        path: &[u8],
        oid: Oid,
        bytes: &[u8],
    ) -> Result<(), Error> {
        let repository = repository.to_path_buf();
        let path = path.to_vec();
        let key = (repository.clone(), oid);
        let path_key = (repository.clone(), path.clone());
        if self.paths.get(&path_key) == Some(&oid) {
            return Ok(());
        }
        if !self.entries.contains_key(&key) {
            let reclaimed = self
                .paths
                .get(&path_key)
                .and_then(|old_oid| self.entries.get(&(repository.clone(), *old_oid)))
                .filter(|entry| entry.paths.len() == 1)
                .map_or(0, |entry| entry.size);
            let projected = self
                .total_bytes
                .checked_sub(reclaimed)
                .and_then(|total| total.checked_add(bytes.len()))
                .ok_or_else(cache_error)?;
            if projected > self.byte_limit {
                return Err(Error::Validation {
                    reason: "image snapshot budget exceeded".to_string(),
                });
            }
        }
        let file = if self.entries.contains_key(&key) {
            None
        } else {
            let mut file = tempfile::tempfile()
                .map_err(|error| snapshot_io_error("image_snapshot_create", error))?;
            file.write_all(bytes)
                .map_err(|error| snapshot_io_error("image_snapshot_write", error))?;
            Some(file)
        };
        self.remove_path(&path_key)?;
        if let Some(file) = file {
            self.total_bytes = self.total_bytes.checked_add(bytes.len()).ok_or_else(cache_error)?;
            self.entries.insert(
                key.clone(),
                SnapshotEntry { file, size: bytes.len(), paths: HashSet::new() },
            );
        }
        let entry = self.entries.get_mut(&key).ok_or_else(cache_error)?;
        entry.paths.insert(path.clone());
        self.paths.insert(path_key, oid);
        Ok(())
    }

    pub(crate) fn read(&mut self, repository: &Path, oid: Oid) -> Result<Option<Vec<u8>>, Error> {
        let Some(entry) = self.entries.get_mut(&(repository.to_path_buf(), oid)) else {
            return Ok(None);
        };
        entry
            .file
            .seek(SeekFrom::Start(0))
            .map_err(|error| snapshot_io_error("image_snapshot_seek", error))?;
        let mut bytes = vec![0; entry.size];
        entry
            .file
            .read_exact(&mut bytes)
            .map_err(|error| snapshot_io_error("image_snapshot_read", error))?;
        Ok(Some(bytes))
    }

    pub(crate) fn retain_paths(
        &mut self,
        repository: &Path,
        paths: &HashSet<Vec<u8>>,
    ) -> Result<(), Error> {
        let stale = self
            .paths
            .keys()
            .filter(|(owner, path)| owner.as_path() == repository && !paths.contains(path))
            .cloned()
            .collect::<Vec<_>>();
        for path in stale {
            self.remove_path(&path)?;
        }
        Ok(())
    }

    pub(crate) fn path_count(&self, repository: &Path) -> usize {
        self.paths.keys().filter(|(owner, _)| owner.as_path() == repository).count()
    }

    fn remove_path(&mut self, path: &SnapshotPath) -> Result<(), Error> {
        let Some(oid) = self.paths.remove(path) else {
            return Ok(());
        };
        let key = (path.0.clone(), oid);
        let entry = self.entries.get_mut(&key).ok_or_else(cache_error)?;
        entry.paths.remove(&path.1);
        if entry.paths.is_empty() {
            let removed = self.entries.remove(&key).ok_or_else(cache_error)?;
            self.total_bytes =
                self.total_bytes.checked_sub(removed.size).ok_or_else(cache_error)?;
        }
        Ok(())
    }
}

fn cache_error() -> Error {
    Error::Git {
        operation: "image_snapshot_cache",
        detail: "image snapshot cache is unavailable".to_string(),
    }
}

fn snapshot_io_error(operation: &'static str, error: std::io::Error) -> Error {
    Error::Git { operation, detail: error.to_string() }
}
