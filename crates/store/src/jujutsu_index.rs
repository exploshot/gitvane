use std::fs::{self, File};
use std::io::ErrorKind;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rustix::fs::{FlockOperation, OFlags, flock};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};

use crate::error::store_err;
use crate::secure_fs::create_private_directory;
use crate::sidecar_lock::open_private_file;

const DIRECTORY: &str = "jujutsu-index";
const LOCK_EXTENSION: &str = "lock";
const OPERATION: &str = "open_jujutsu_index";
const SUBJECT: &str = "jujutsu index";
pub const JUJUTSU_INDEXES_KEPT: usize = 32;
pub const JUJUTSU_INDEX_FILES_KEPT: usize = 2048;

pub struct JujutsuIndex {
    path: PathBuf,
    _lock: OwnedFd,
}

impl JujutsuIndex {
    pub fn lease(data_dir: &Path, repository: &Path) -> Result<Self> {
        let directory = data_dir.join(DIRECTORY);
        create_private_directory(&directory)?;
        let path = place(data_dir, repository);
        let lock = open_private_file(&lock_of(&path), OFlags::empty(), OPERATION, SUBJECT)?;
        if files_in(&path)? > JUJUTSU_INDEX_FILES_KEPT && is_free(&lock)? {
            remove_tree(&path)?;
        }
        flock(&lock, FlockOperation::LockShared).map_err(store_err(OPERATION, SUBJECT))?;
        create_private_directory(&path)?;
        File::open(&path).and_then(|held| held.set_modified(SystemTime::now())).map_err(failed)?;
        remove_oldest(&directory, &path)?;
        Ok(Self { path, _lock: lock })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn forget(data_dir: &Path, repository: &Path) -> Result<()> {
        let path = place(data_dir, repository);
        if present(path.try_exists())? { remove_unused(&path) } else { Ok(()) }
    }
}

fn place(data_dir: &Path, repository: &Path) -> PathBuf {
    let digest = Sha256::digest(repository.as_os_str().as_encoded_bytes());
    data_dir.join(DIRECTORY).join(format!("{digest:x}"))
}

fn lock_of(path: &Path) -> PathBuf {
    path.with_extension(LOCK_EXTENSION)
}

fn is_free(lock: &OwnedFd) -> Result<bool> {
    match flock(lock, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(false),
        Err(error) => Err(store_err(OPERATION, SUBJECT)(error)),
    }
}

fn files_in(path: &Path) -> Result<usize> {
    let mut files = 0;
    if present(path.try_exists())? {
        for part in fs::read_dir(path).map_err(failed)? {
            let part = part.map_err(failed)?.path();
            if part.is_dir() {
                files += fs::read_dir(part).map_err(failed)?.count();
            }
        }
    }
    Ok(files)
}

fn remove_oldest(directory: &Path, kept: &Path) -> Result<()> {
    let mut others = Vec::new();
    for entry in fs::read_dir(directory).map_err(failed)? {
        let path = entry.map_err(failed)?.path();
        if path.is_dir() && path != kept {
            match fs::symlink_metadata(&path).and_then(|held| held.modified()) {
                Ok(used) => others.push((used, path)),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(failed(error)),
            }
        }
    }
    others.sort_unstable_by(|left, right| right.cmp(left));
    others.iter().skip(JUJUTSU_INDEXES_KEPT - 1).try_for_each(|(_, path)| remove_unused(path))
}

fn remove_unused(path: &Path) -> Result<()> {
    let lock_path = lock_of(path);
    let lock = open_private_file(&lock_path, OFlags::empty(), OPERATION, SUBJECT)?;
    if is_free(&lock)? {
        remove_tree(path)?;
        present(fs::remove_file(lock_path).map(|()| true))?;
    }
    Ok(())
}

fn remove_tree(path: &Path) -> Result<()> {
    present(fs::remove_dir_all(path).map(|()| true)).map(drop)
}

fn present(outcome: std::io::Result<bool>) -> Result<bool> {
    match outcome {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        outcome => outcome.map_err(failed),
    }
}

fn failed(error: std::io::Error) -> Error {
    store_err(OPERATION, SUBJECT)(error)
}
