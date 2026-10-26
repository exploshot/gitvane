use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;

type SnapshotKey = (PathBuf, Oid);
type SnapshotPath = (PathBuf, Vec<u8>);
struct SnapshotEntry {
    file: File,
    size: usize,
    paths: HashSet<Vec<u8>>,
}

#[derive(Default)]
pub(crate) struct ImageSnapshots {
    entries: HashMap<SnapshotKey, SnapshotEntry>,
    paths: HashMap<SnapshotPath, Oid>,
}

impl ImageSnapshots {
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

    pub(crate) fn retain_scope(
        &mut self,
        repository: &Path,
        scope: &Path,
        directory: bool,
        paths: &HashSet<Vec<u8>>,
    ) -> Result<(), Error> {
        let stale = self
            .paths
            .keys()
            .filter(|(owner, path)| {
                owner.as_path() == repository
                    && (path.as_slice() == scope.as_os_str().as_bytes()
                        || directory
                            && Path::new(std::ffi::OsStr::from_bytes(path)).starts_with(scope))
                    && !paths.contains(path)
            })
            .cloned()
            .collect::<Vec<_>>();
        for path in stale {
            self.remove_path(&path)?;
        }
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

    pub(crate) fn retain_paths_or_current(
        &mut self,
        repo: &Repository,
        paths: &HashSet<Vec<u8>>,
    ) -> Result<(), Error> {
        let root = repo.workdir().ok_or_else(cache_error)?;
        let stale = self
            .paths
            .iter()
            .filter(|((owner, path), _)| owner.as_path() == repo.path() && !paths.contains(path))
            .map(|(path, oid)| (path.clone(), *oid))
            .collect::<Vec<_>>();
        let mut retained = paths.clone();
        for (path, oid) in stale {
            let entry = self.entries.get(&(path.0.clone(), oid)).ok_or_else(cache_error)?;
            if current_workdir_oid(root, &path.1, entry.size)? == Some(oid) {
                retained.insert(path.1);
            }
        }
        self.retain_paths(repo.path(), &retained)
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
            self.entries.remove(&key).ok_or_else(cache_error)?;
        }
        Ok(())
    }
}

fn current_workdir_oid(root: &Path, path: &[u8], size: usize) -> Result<Option<Oid>, Error> {
    let relative = Path::new(std::ffi::OsStr::from_bytes(path));
    if !relative.components().all(|component| matches!(component, Component::Normal(_))) {
        return Err(Error::Validation { reason: "image snapshot path is invalid".to_string() });
    }
    let absolute = root.join(relative);
    let metadata = match fs::symlink_metadata(&absolute) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(snapshot_io_error("image_snapshot_metadata", error)),
    };
    if !metadata.is_file() || metadata.len() != size as u64 {
        return Ok(None);
    }
    let file = match File::open(&absolute) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(snapshot_io_error("image_snapshot_open", error)),
    };
    let mut bytes = Vec::with_capacity(size);
    file.take(size as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| snapshot_io_error("image_snapshot_current_read", error))?;
    if bytes.len() != size {
        return Ok(None);
    }
    let oid = Oid::hash_object(ObjectType::Blob, &bytes).map_err(|error| Error::Git {
        operation: "image_snapshot_current_hash",
        detail: error.to_string(),
    })?;
    Ok(Some(oid))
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
