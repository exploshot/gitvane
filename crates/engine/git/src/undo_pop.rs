use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use git2::{Index, Oid, Repository};
use sha2::{Digest, Sha256};
use shared_errors::{Error, UndoRejection};

use super::git_error;

const ABSENT: u8 = 0;
const DIRECTORY: u8 = 1;
const REGULAR_FILE: u8 = 2;
const SYMLINK: u8 = 3;
const BUFFER_BYTES: usize = 64 * 1024;
const HEAD_PARENT: usize = 0;
const INDEX_PARENT: usize = 1;
const UNTRACKED_PARENT: usize = 2;
const TRACKED_PARENTS: usize = 2;
const NON_UTF8_PATH: &str = "stash pop contains a path that is not UTF-8";
const SPECIAL_PATH: &str = "stash pop contains a special file or nested repository";

fn unsupported(effect: &str) -> Error {
    Error::Undo { reason: UndoRejection::UnsupportedEffect { effect: effect.to_owned() } }
}

fn io_error(path: &Path, error: std::io::Error) -> Error {
    crate::ref_ledger::io_error(super::OPERATION, path, error)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PopSnapshot {
    pub(super) digest: String,
    pub(super) paths: Vec<String>,
}

pub(super) fn fingerprint(repo: &Repository, stash: Oid) -> Result<PopSnapshot, Error> {
    let stash = repo.find_commit(stash).map_err(git_error)?;
    let base = stash.parent(HEAD_PARENT).and_then(|commit| commit.tree()).map_err(git_error)?;
    let staged = stash.parent(INDEX_PARENT).and_then(|commit| commit.tree()).map_err(git_error)?;
    let workdir = stash.tree().map_err(git_error)?;
    let mut paths = BTreeSet::new();
    for tree in [&staged, &workdir] {
        for delta in
            repo.diff_tree_to_tree(Some(&base), Some(tree), None).map_err(git_error)?.deltas()
        {
            for file in [delta.old_file(), delta.new_file()] {
                if let Some(path) = file.path_bytes() {
                    paths.insert(path.to_vec());
                }
            }
        }
    }
    if stash.parent_count() > TRACKED_PARENTS {
        let tree =
            stash.parent(UNTRACKED_PARENT).and_then(|commit| commit.tree()).map_err(git_error)?;
        let mut index = Index::new_ext(repo.object_format()).map_err(git_error)?;
        index.read_tree(&tree).map_err(git_error)?;
        paths.extend(index.iter().map(|entry| entry.path));
    }
    let mut entries = paths.clone();
    for path in &paths {
        entries.extend(crate::discard::standing(repo, path)?);
    }
    let mut hash = Sha256::new();
    let mut index = repo.index().map_err(git_error)?;
    hash.update(index.write_tree().map_err(git_error)?.as_bytes());
    hash.update((entries.len() as u64).to_le_bytes());
    let mut recorded_paths = Vec::new();
    for path in entries {
        hash.update((path.len() as u64).to_le_bytes());
        hash.update(&path);
        let relative = std::str::from_utf8(&path).map_err(|_| unsupported(NON_UTF8_PATH))?;
        recorded_paths.push(relative.to_owned());
        let absolute = crate::checkout_filters::recovery_path(repo, relative)?;
        let metadata = match fs::symlink_metadata(&absolute) {
            Ok(metadata) => metadata,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                hash.update([ABSENT]);
                continue;
            }
            Err(error) => return Err(io_error(&absolute, error)),
        };
        let kind = if metadata.is_symlink() {
            SYMLINK
        } else if metadata.is_dir() {
            DIRECTORY
        } else if metadata.is_file() {
            REGULAR_FILE
        } else {
            return Err(unsupported(SPECIAL_PATH));
        };
        hash.update([kind]);
        hash.update(metadata.permissions().mode().to_le_bytes());
        if metadata.is_symlink() {
            let target = fs::read_link(&absolute).map_err(|error| io_error(&absolute, error))?;
            let bytes = target.as_os_str().as_bytes();
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        } else if metadata.is_file() {
            hash.update(metadata.len().to_le_bytes());
            let mut file = File::open(&absolute).map_err(|error| io_error(&absolute, error))?;
            let mut buffer = [0; BUFFER_BYTES];
            let mut read = 0u64;
            loop {
                let size = file.read(&mut buffer).map_err(|error| io_error(&absolute, error))?;
                if size == 0 {
                    break;
                }
                read += size as u64;
                hash.update(&buffer[..size]);
            }
            if read != metadata.len() {
                return Err(Error::Undo { reason: UndoRejection::EntryChanged });
            }
        }
    }
    Ok(PopSnapshot { digest: format!("{:x}", hash.finalize()), paths: recorded_paths })
}
