use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Read as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};

use shared_errors::{Error, JujutsuRefusal};

use crate::foreign_repository::JUJUTSU_DIRECTORY;

const JUJUTSU_STORE: &str = "repo";
const GIT_DIRECTORY: &str = ".git";
const OBJECT_STORE: &str = "store";
const GIT_POINTER: &str = "git_target";
const WORKSPACE_INDEX: &str = "workspace_store/index";
const WORKSPACES_FIELD: u64 = 1;
const PATH_FIELD: u64 = 2;
const WIRE_TYPE_BITS: u32 = 3;
const WIRE_TYPE_MASK: u64 = 0b111;
const LENGTH_DELIMITED: u64 = 2;
const VARINT_BITS: usize = 7;
const VARINT_CONTINUES: u8 = 0x80;
const MAX_POINTER_BYTES: u64 = 4096;
const MAX_WORKSPACE_INDEX_BYTES: u64 = 1024 * 1024;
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
    let shared = repository.is_file();
    if shared {
        repository = control.join(pointer(&repository)?);
    }
    let repository = canonical(&repository)?;
    if shared && !lists_workspace(&repository, folder)? {
        return Err(unsupported(&repository));
    }
    let store = repository.join(OBJECT_STORE);
    let target = store.join(GIT_POINTER);
    if !exists(&target)? {
        return Ok(None);
    }
    let git = canonical(&store.join(pointer(&target)?))?;
    let main = repository.parent().and_then(Path::parent).map(|root| root.join(GIT_DIRECTORY));
    if git.parent() != Some(&store) && Some(&git) != main.as_ref() {
        return Err(unsupported(&git));
    }
    Ok(Some(git))
}

fn unsupported(path: &Path) -> Error {
    Error::Jujutsu { refusal: JujutsuRefusal::UnsupportedStore, detail: path.display().to_string() }
}

fn lists_workspace(repository: &Path, folder: &Path) -> Result<bool, Error> {
    let index = repository.join(WORKSPACE_INDEX);
    if !exists(&index)? {
        return Ok(false);
    }
    let folder = canonical(folder)?;
    let listed = bytes_of(&index, MAX_WORKSPACE_INDEX_BYTES)?;
    let places = fields(&listed, WORKSPACES_FIELD).and_then(|workspaces| {
        let places = workspaces.into_iter().map(|workspace| fields(workspace, PATH_FIELD));
        places.collect::<Option<Vec<_>>>()
    });
    Ok(places.is_some_and(|places| {
        places.into_iter().flatten().any(|place| {
            let place = repository.join(OsStr::from_bytes(place));
            place.canonicalize().is_ok_and(|place| place == folder)
        })
    }))
}

fn fields(mut message: &[u8], wanted: u64) -> Option<Vec<&[u8]>> {
    let mut found = Vec::new();
    while !message.is_empty() {
        let key = varint(&mut message)?;
        if key & WIRE_TYPE_MASK != LENGTH_DELIMITED {
            return None;
        }
        let length = usize::try_from(varint(&mut message)?).ok()?;
        let (value, rest) = message.split_at_checked(length)?;
        message = rest;
        if key >> WIRE_TYPE_BITS == wanted {
            found.push(value);
        }
    }
    Some(found)
}

fn varint(message: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..u64::BITS).step_by(VARINT_BITS) {
        let (byte, rest) = message.split_first()?;
        *message = rest;
        value |= u64::from(byte & !VARINT_CONTINUES) << shift;
        if byte & VARINT_CONTINUES == 0 {
            return Some(value);
        }
    }
    None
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
    Ok(OsString::from_vec(bytes_of(path, MAX_POINTER_BYTES)?).into())
}

fn bytes_of(path: &Path, limit: u64) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(limit).read_to_end(&mut bytes))
        .map_err(|error| unreadable(path, &error))?;
    Ok(bytes)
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
