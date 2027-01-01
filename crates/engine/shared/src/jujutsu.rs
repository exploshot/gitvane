use std::collections::HashSet;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use shared_errors::Error;

use crate::foreign_repository::JUJUTSU_DIRECTORY;

const JUJUTSU_STORE: &str = "repo";
const GIT_DIRECTORY: &str = ".git";
const DETECT_OPERATION: &str = "detect_jujutsu";

pub type TrackedPaths = fn(&Path) -> Result<HashSet<Vec<u8>>, Error>;

pub fn jujutsu_manages(
    worktree: &Path,
    common: &Path,
    tracked: TrackedPaths,
) -> Result<bool, Error> {
    if holds_jujutsu(worktree, tracked)? {
        return Ok(true);
    }
    match common.parent().filter(|_| common.ends_with(GIT_DIRECTORY)) {
        Some(main_worktree) => holds_jujutsu(main_worktree, tracked),
        None => Ok(false),
    }
}

pub fn require_without_jujutsu(
    worktree: &Path,
    common: &Path,
    tracked: TrackedPaths,
) -> Result<(), Error> {
    if jujutsu_manages(worktree, common, tracked)? {
        return Err(Error::JujutsuRepository);
    }
    Ok(())
}

fn holds_jujutsu(directory: &Path, tracked: TrackedPaths) -> Result<bool, Error> {
    let control = directory.join(JUJUTSU_DIRECTORY);
    let store = control.join(JUJUTSU_STORE);
    match std::fs::symlink_metadata(&store) {
        Ok(_) => {}
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(false);
        }
        Err(error) => return Err(unreadable(&store, &error)),
    }
    let tracked = tracked(directory)?;
    if tracked.is_empty() {
        return Ok(true);
    }
    let start = if control.is_symlink() { control } else { store };
    holds_untracked_file(directory, start, &tracked)
}

fn holds_untracked_file(
    directory: &Path,
    start: PathBuf,
    tracked: &HashSet<Vec<u8>>,
) -> Result<bool, Error> {
    let mut pending = vec![start];
    while let Some(path) = pending.pop() {
        let known = path.strip_prefix(directory).is_ok_and(|relative| {
            tracked.contains(&relative.as_os_str().as_bytes().to_ascii_lowercase())
        });
        let metadata =
            std::fs::symlink_metadata(&path).map_err(|error| unreadable(&path, &error))?;
        if !metadata.is_dir() {
            if !known {
                return Ok(true);
            }
            continue;
        }
        if known && path.join(GIT_DIRECTORY).exists() {
            continue;
        }
        for entry in std::fs::read_dir(&path).map_err(|error| unreadable(&path, &error))? {
            pending.push(entry.map_err(|error| unreadable(&path, &error))?.path());
        }
    }
    Ok(false)
}

fn unreadable(path: &Path, error: &std::io::Error) -> Error {
    Error::Repo {
        operation: DETECT_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    }
}
