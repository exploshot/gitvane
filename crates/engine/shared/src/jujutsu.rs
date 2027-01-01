use std::collections::HashSet;
use std::ffi::OsString;
use std::io::{ErrorKind, Read as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};

use shared_errors::{Error, JujutsuRefusal};

use crate::foreign_repository::JUJUTSU_DIRECTORY;

const JUJUTSU_STORE: &str = "repo";
const GIT_DIRECTORY: &str = ".git";
const OBJECT_STORE: &str = "store";
const GIT_POINTER: &str = "git_target";
const MAX_POINTER_BYTES: u64 = 4096;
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

pub fn hidden_git_directory(folder: &Path) -> Result<Option<PathBuf>, Error> {
    let control = folder.join(JUJUTSU_DIRECTORY);
    let mut repository = control.join(JUJUTSU_STORE);
    if !exists(&repository)? || exists(&folder.join(GIT_DIRECTORY))? {
        return Ok(None);
    }
    if repository.is_file() {
        repository = control.join(pointer(&repository)?);
    }
    let repository = canonical(&repository)?;
    let store = repository.join(OBJECT_STORE);
    let target = store.join(GIT_POINTER);
    if !exists(&target)? {
        return Ok(None);
    }
    let git = canonical(&store.join(pointer(&target)?))?;
    let main = repository.parent().and_then(Path::parent).map(|root| root.join(GIT_DIRECTORY));
    if git.parent() != Some(&store) && Some(&git) != main.as_ref() {
        return Err(Error::Jujutsu {
            refusal: JujutsuRefusal::UnsupportedStore,
            detail: git.display().to_string(),
        });
    }
    Ok(Some(git))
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
    if !exists(&store)? {
        return Ok(false);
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

fn exists(path: &Path) -> Result<bool, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(false)
        }
        Err(error) => Err(unreadable(path, &error)),
    }
}

fn pointer(path: &Path) -> Result<PathBuf, Error> {
    let mut target = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_POINTER_BYTES).read_to_end(&mut target))
        .map_err(|error| unreadable(path, &error))?;
    Ok(OsString::from_vec(target).into())
}

fn canonical(path: &Path) -> Result<PathBuf, Error> {
    path.canonicalize().map_err(|error| unreadable(path, &error))
}

fn unreadable(path: &Path, error: &std::io::Error) -> Error {
    Error::Repo {
        operation: DETECT_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    }
}
