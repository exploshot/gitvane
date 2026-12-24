use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use git2::{Oid, Reference, Repository, Tree, TreeWalkMode, TreeWalkResult};
use shared_errors::Error;

use crate::atomic_write::sync_file;
use crate::path_identity::encode;
use crate::repository::git_err;
use crate::validation::is_absent;

pub(crate) const DISCARD_REF_PREFIX: &str = "refs/ngg/discard/";
pub(crate) const UNDO_REF_PREFIX: &str = "refs/ngg/undo/";
pub(crate) const UNDO_TAG_REF_PREFIX: &str = "refs/ngg/undo-tag/";
pub(crate) const RECOVERY_REF_PREFIXES: [&str; 3] =
    [DISCARD_REF_PREFIX, UNDO_REF_PREFIX, UNDO_TAG_REF_PREFIX];
pub(crate) const RECOVERY_MARKER_ROOT: &str = "gitvane";
const OBJECTS_DIRECTORY: &str = "objects";
const OBJECT_FOLDER_LENGTH: usize = 2;
const MAIN_WORKTREE: &str = "main";

// NGG-4364: discard/undo refs only protect objects from gc, never reachable.
pub(crate) fn is_recovery_ref(name: &str) -> bool {
    is_recovery_ref_bytes(name.as_bytes())
}

pub(crate) fn is_recovery_ref_bytes(name: &[u8]) -> bool {
    RECOVERY_REF_PREFIXES.iter().any(|prefix| name.starts_with(prefix.as_bytes()))
}

pub(crate) fn unix_now() -> Result<i64, Error> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

pub(crate) fn unix_now_ms() -> Result<i64, Error> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

pub(crate) fn io_error(operation: &'static str, path: &Path, error: io::Error) -> Error {
    Error::Repo { operation, path: Some(path.to_path_buf()), detail: error.kind().to_string() }
}

pub(crate) fn worktree_identity(repo: &Repository) -> String {
    match repo.path().file_name().filter(|_| repo.is_worktree()) {
        Some(name) => format!("worktrees/{}", encode(name.as_bytes())),
        None => MAIN_WORKTREE.to_owned(),
    }
}

pub(crate) fn marker_path(repo: &Repository, family: &str, id: &str) -> PathBuf {
    repo.commondir().join(RECOVERY_MARKER_ROOT).join(family).join(id)
}

pub(crate) fn mark(
    operation: &'static str,
    repo: &Repository,
    family: &str,
    id: &str,
) -> Result<(), Error> {
    let directory = repo.commondir().join(RECOVERY_MARKER_ROOT).join(family);
    fs::create_dir_all(&directory).map_err(|error| io_error(operation, &directory, error))?;
    let marker = marker_path(repo, family, id);
    fs::write(&marker, b"").map_err(|error| io_error(operation, &marker, error))
}

pub(crate) fn marker_exists(
    operation: &'static str,
    repo: &Repository,
    family: &str,
    id: &str,
) -> Result<bool, Error> {
    let marker = marker_path(repo, family, id);
    marker.try_exists().map_err(|error| io_error(operation, &marker, error))
}

pub(crate) fn remove_marker(
    operation: &'static str,
    repo: &Repository,
    family: &str,
    id: &str,
) -> Result<(), Error> {
    let marker = marker_path(repo, family, id);
    match fs::remove_file(&marker) {
        Err(error) if !is_absent(&error) => Err(io_error(operation, &marker, error)),
        _ => Ok(()),
    }
}

fn sync(operation: &'static str, path: &Path) -> Result<(), Error> {
    match File::open(path).and_then(|file| sync_file(&file)) {
        Err(error) if !is_absent(&error) => Err(io_error(operation, path, error)),
        _ => Ok(()),
    }
}

pub(crate) fn sync_with_parents(
    operation: &'static str,
    repo: &Repository,
    paths: &[&Path],
) -> Result<(), Error> {
    let mut visited = BTreeSet::new();
    for path in paths {
        for ancestor in path.ancestors().take_while(|path| path.starts_with(repo.commondir())) {
            if visited.insert(ancestor.to_path_buf()) {
                sync(operation, ancestor)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn sync_objects(
    operation: &'static str,
    repo: &Repository,
    commit: Oid,
    tree: &Tree<'_>,
) -> Result<(), Error> {
    let mut objects = BTreeSet::from([commit, tree.id()]);
    tree.walk(TreeWalkMode::PreOrder, |_, entry| {
        objects.insert(entry.id());
        TreeWalkResult::Ok
    })
    .map_err(|error| git_err(operation, error))?;
    let store = repo.commondir().join(OBJECTS_DIRECTORY);
    let mut folders = BTreeSet::new();
    for object in objects {
        let name = object.to_string();
        let (folder, file) = name.split_at(OBJECT_FOLDER_LENGTH);
        let folder = store.join(folder);
        sync(operation, &folder.join(file))?;
        folders.insert(folder);
    }
    folders.iter().try_for_each(|folder| sync(operation, folder))?;
    sync(operation, &store)
}

pub(crate) fn refs_glob<'repo>(
    operation: &'static str,
    repo: &'repo Repository,
    prefix: &str,
) -> Result<Vec<Reference<'repo>>, Error> {
    let glob = format!("{prefix}*");
    repo.references_glob(&glob)
        .map_err(|error| git_err(operation, error))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| git_err(operation, error))
}

pub(crate) fn recency_order<T>(
    entries: &mut [(i64, T)],
    identity: impl Fn(&T) -> &str,
    kept_always: &BTreeSet<String>,
) {
    entries.sort_by(|left, right| {
        let left_kept = kept_always.contains(identity(&left.1));
        let right_kept = kept_always.contains(identity(&right.1));
        right_kept.cmp(&left_kept).then(right.0.cmp(&left.0))
    });
}

// NGG-4364: returns what a step/day budgeted ledger evicts, oldest first;
// kept_always ids are never evicted regardless of age or count.
pub(crate) fn recency_budget<T>(
    mut entries: Vec<(i64, T)>,
    retention_seconds: i64,
    max_entries: usize,
    now: i64,
    identity: impl Fn(&T) -> &str,
    kept_always: &BTreeSet<String>,
) -> Vec<T> {
    recency_order(&mut entries, &identity, kept_always);
    let mut evicted = Vec::new();
    for (index, (created_at, entry)) in entries.into_iter().enumerate() {
        let kept = kept_always.contains(identity(&entry));
        let expired = now.saturating_sub(created_at) > retention_seconds;
        if !kept && (index >= max_entries || expired) {
            evicted.push(entry);
        }
    }
    evicted
}
