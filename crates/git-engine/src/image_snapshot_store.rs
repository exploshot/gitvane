use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use git2::Oid;
use shared_errors::Error;

const MAX_IMAGE_SNAPSHOT_TOTAL_BYTES: usize = 64 * 1024 * 1024;
const MAX_IMAGE_SNAPSHOT_ENTRIES: usize = 256;

type SnapshotKey = (PathBuf, Oid);
type SnapshotPath = (PathBuf, Vec<u8>);

#[derive(Clone, Copy)]
pub(crate) struct SnapshotBudget {
    max_bytes: usize,
    max_entries: usize,
}

impl SnapshotBudget {
    pub(crate) const fn new(max_bytes: usize, max_entries: usize) -> Self {
        Self { max_bytes, max_entries }
    }
}

struct SnapshotEntry {
    file: File,
    size: usize,
    paths: HashSet<Vec<u8>>,
}

pub(crate) struct ImageSnapshots {
    budget: SnapshotBudget,
    entries: HashMap<SnapshotKey, SnapshotEntry>,
    paths: HashMap<SnapshotPath, Oid>,
    order: VecDeque<SnapshotKey>,
    total_bytes: usize,
}

impl Default for ImageSnapshots {
    fn default() -> Self {
        Self::new(SnapshotBudget::new(MAX_IMAGE_SNAPSHOT_TOTAL_BYTES, MAX_IMAGE_SNAPSHOT_ENTRIES))
    }
}

impl ImageSnapshots {
    pub(crate) fn new(budget: SnapshotBudget) -> Self {
        Self {
            budget,
            entries: HashMap::new(),
            paths: HashMap::new(),
            order: VecDeque::new(),
            total_bytes: 0,
        }
    }

    pub(crate) fn insert(
        &mut self,
        repository: &Path,
        path: &[u8],
        oid: Oid,
        bytes: &[u8],
    ) -> Result<(usize, usize), Error> {
        if bytes.len() > self.budget.max_bytes || self.budget.max_entries == 0 {
            return Err(Error::Validation {
                reason: "image snapshot exceeds cache budget".to_string(),
            });
        }
        let repository = repository.to_path_buf();
        let path = path.to_vec();
        let key = (repository.clone(), oid);
        let path_key = (repository.clone(), path.clone());
        if self.paths.get(&path_key) == Some(&oid) {
            return Ok((self.total_bytes, self.entries.len()));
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
            while self.entries.len() >= self.budget.max_entries
                || self
                    .total_bytes
                    .checked_add(bytes.len())
                    .is_none_or(|total| total > self.budget.max_bytes)
            {
                self.evict_oldest()?;
            }
            self.total_bytes = self.total_bytes.checked_add(bytes.len()).ok_or_else(cache_error)?;
            self.order.push_back(key.clone());
            self.entries.insert(
                key.clone(),
                SnapshotEntry { file, size: bytes.len(), paths: HashSet::new() },
            );
        }
        let entry = self.entries.get_mut(&key).ok_or_else(cache_error)?;
        entry.paths.insert(path.clone());
        self.paths.insert(path_key, oid);
        Ok((self.total_bytes, self.entries.len()))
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

    fn remove_path(&mut self, path: &SnapshotPath) -> Result<(), Error> {
        let Some(oid) = self.paths.remove(path) else {
            return Ok(());
        };
        let key = (path.0.clone(), oid);
        let entry = self.entries.get_mut(&key).ok_or_else(cache_error)?;
        entry.paths.remove(&path.1);
        if entry.paths.is_empty() {
            self.remove_entry(&key)?;
        }
        Ok(())
    }

    fn evict_oldest(&mut self) -> Result<(), Error> {
        let key = self.order.front().cloned().ok_or_else(cache_error)?;
        self.remove_entry(&key)
    }

    fn remove_entry(&mut self, key: &SnapshotKey) -> Result<(), Error> {
        let entry = self.entries.remove(key).ok_or_else(cache_error)?;
        self.total_bytes = self.total_bytes.checked_sub(entry.size).ok_or_else(cache_error)?;
        self.order.retain(|candidate| candidate != key);
        for path in entry.paths {
            self.paths.remove(&(key.0.clone(), path));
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
