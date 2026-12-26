use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use git2::{
    Delta, Diff, Index, IndexEntry, IndexEntryExtendedFlag, IndexEntryFlag, IndexTime, Oid,
    Repository, Tree,
};
use shared_errors::Error;

use crate::GitEnvironmentPolicy;
use crate::checkout::CHECKOUT_REFUSED;
use crate::checkout_filters::{
    move_aside, recovery_path, replace_entry, restoring_on_failure, write_filtered,
};
use crate::discard::{GITLINK_MODE, LINK_MODE, index_entry};
use crate::external_filter::{FilterUse, commit_index, with_filter_session};
use crate::git_environment::optional_config;
use crate::lfs_fetch::{LfsFetches, MissingObject};
use crate::open_change::IndexLock;
use crate::path_identity::encode;
use crate::promisor::{attach, prepare_checkout};
use crate::repository::git_err;
use crate::status::{SparsePatterns, edited_paths};
use crate::tree_switch::require_valid_paths;
use crate::validation::is_absent;

const OPERATION: &str = "worktree_update";
const ATTRIBUTES_FILE: &str = ".gitattributes";
const GIT_ENTRY: &str = ".git";
const IGNORE_CASE_KEY: &str = "core.ignoreCase";
const NO_WORKTREE: &str = "the checkout has no working directory";
const STAGED: &str = "the path is staged differently";
const EDITED: &str = "the path has changes that are not staged";
const UNTRACKED: &str = "an untracked path is in the way";
const INDEX_STAGES: [i32; 4] = [0, 1, 2, 3];
const CONFLICT_STAGES: [i32; 3] = [1, 2, 3];
const OCCUPANT_KEPT_PREFIX: &str = "gitvane-occupant-";

pub(crate) type Version = (Oid, u32);

#[derive(Clone, Copy)]
pub(crate) struct Change {
    pub(crate) old: Option<Version>,
    pub(crate) new: Option<Version>,
}

pub(crate) type Changes = BTreeMap<Vec<u8>, Change>;

impl Change {
    fn is_written(&self, path: &[u8], sparse: &SparsePatterns) -> bool {
        self.new.is_none() || !sparse.is_configured() || sparse.contains(path)
    }
}

pub(crate) fn update_worktree(
    repo: &Repository,
    previous: Option<&Tree<'_>>,
    tree: &Tree<'_>,
    environment: GitEnvironmentPolicy,
    conflicts: &[crate::tree_merge::ConflictStages],
    occupants: &BTreeSet<Vec<u8>>,
) -> Result<(), Error> {
    prepare_checkout(repo, environment, tree)?;
    let diff = repo.diff_tree_to_tree(previous, Some(tree), None).map_err(failed)?;
    let fetches = fetch_before_lock(repo, &diff, tree, environment, conflicts, occupants)?;
    let (mut index, lock) = IndexLock::take(repo, OPERATION)?;
    let mut changes = changes(&diff)?;
    require_valid_paths(repo, changes.keys())?;
    retain_unapplied(&index, &mut changes)?;
    let sparse = SparsePatterns::read(repo, &index)?;
    refuse_lost_work(repo, &changes, &sparse, occupants)?;
    let forced: BTreeSet<Vec<u8>> = conflicts
        .iter()
        .map(|conflict| conflict.path.clone())
        .chain(crate::tree_switch::conflicted_index_paths(&index))
        .collect();
    let update = Update { repo, previous, tree, changes: &changes, sparse: &sparse };
    // An ignored occupant is removed only after refuse_lost_work passes,
    // under the lock, directly before the write, and put back if the
    // write itself then fails. NGG-4248 (F4b).
    with_occupants_removed(repo, occupants, || {
        restoring_on_failure(repo, &changes, environment, &[], || {
            update.apply(&mut index, environment, fetches, &forced, conflicts)?;
            commit_index(repo, environment, lock)
        })
    })
    .map(|(value, _)| value)
}

pub(crate) fn with_occupants_removed<T>(
    repo: &Repository,
    occupants: &BTreeSet<Vec<u8>>,
    write: impl FnOnce() -> Result<T, Error>,
) -> Result<(T, SetAside), Error> {
    let mut aside = SetAside { saved: Vec::new(), backup: None };
    let Some(workdir) = repo.workdir().map(Path::to_path_buf) else {
        return write().map(|value| (value, aside));
    };
    if occupants.is_empty() {
        return write().map(|value| (value, aside));
    }
    let backup =
        tempfile::Builder::new().prefix(OCCUPANT_KEPT_PREFIX).tempdir_in(repo.path()).map_err(
            |error| Error::Repo { operation: OPERATION, path: None, detail: error.to_string() },
        )?;
    let result = set_occupants_aside(&workdir, occupants, backup.path(), &mut aside.saved)
        .and_then(|()| write());
    aside.backup = Some(backup);
    match result {
        Ok(value) => Ok((value, aside)),
        Err(error) => Err(crate::worktrees::with_rollback(error, aside.put_back())),
    }
}

fn set_occupants_aside(
    workdir: &Path,
    occupants: &BTreeSet<Vec<u8>>,
    backup: &Path,
    saved: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<(), Error> {
    for (position, path) in occupants.iter().enumerate() {
        let native = workdir.join(OsStr::from_bytes(path));
        let kept = backup.join(position.to_string());
        match move_aside(&native, &kept) {
            Ok(()) => saved.push((native.clone(), kept)),
            Err(error) if is_absent(&error) => continue,
            Err(error) => return Err(file_failed(&native, &error)),
        }
        match fs::remove_file(&native) {
            Err(error) if !is_absent(&error) => return Err(file_failed(&native, &error)),
            _ => {}
        }
    }
    Ok(())
}

// The files moved out of the way. They are deleted when this is dropped.
pub(crate) struct SetAside {
    saved: Vec<(PathBuf, PathBuf)>,
    backup: Option<tempfile::TempDir>,
}

impl SetAside {
    pub(crate) fn put_back(self) -> Result<(), Error> {
        let mut failure: Option<Error> = None;
        for (native, kept) in self.saved {
            if let Err(cause) = replace_entry(&kept, &native) {
                let cause = file_failed(&kept, &cause);
                failure = Some(match failure {
                    Some(error) => error.with_cleanup(cause),
                    None => cause,
                });
            }
        }
        match failure {
            Some(error) => {
                if let Some(backup) = self.backup {
                    let _ = backup.keep();
                }
                Err(error)
            }
            None => Ok(()),
        }
    }
}

fn fetch_targets(
    repo: &Repository,
    tree: &Tree<'_>,
    targets: &[(PathBuf, Oid)],
    environment: GitEnvironmentPolicy,
    revalidate: impl FnOnce() -> Result<(), Error>,
) -> Result<LfsFetches, Error> {
    let (fetches, missing) =
        with_filter_session(repo, environment, FilterUse::Checkout, &|| Ok(()), |session| {
            session.missing_ahead(tree, targets)
        })
        .map_err(filter_failure)?;
    if missing.is_empty() {
        return Ok(fetches);
    }
    revalidate()?;
    with_filter_session(repo, environment, FilterUse::Checkout, &|| Ok(()), |session| {
        session.resume(fetches);
        session.fetch_all(missing)
    })
    .map_err(filter_failure)
}

fn fetch_before_lock(
    repo: &Repository,
    diff: &Diff<'_>,
    tree: &Tree<'_>,
    environment: GitEnvironmentPolicy,
    conflicts: &[crate::tree_merge::ConflictStages],
    occupants: &BTreeSet<Vec<u8>>,
) -> Result<LfsFetches, Error> {
    let mut index = repo.index().map_err(failed)?;
    index.read(false).map_err(failed)?;
    let mut changes = changes(diff)?;
    let sparse = SparsePatterns::read(repo, &index)?;
    let forced: BTreeSet<Vec<u8>> = conflicts
        .iter()
        .map(|conflict| conflict.path.clone())
        .chain(crate::tree_switch::conflicted_index_paths(&index))
        .collect();
    let targets = filtered_files(written(&changes, &sparse, &forced).iter());
    fetch_targets(repo, tree, &targets, environment, || {
        retain_unapplied(&index, &mut changes)?;
        refuse_lost_work(repo, &changes, &sparse, occupants)
    })
}

// Forced the filtered way a plain switch writes, overwrite not refuse.
// The caller supplies forced: each one needs a different set outside the
// cone, and computing it here would force the wrong one. NGG-4248 (F1).
pub(crate) fn force_write_paths(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    tree: &Tree<'_>,
    index: &mut Index,
    touched: &BTreeSet<Vec<u8>>,
    forced: &BTreeSet<Vec<u8>>,
    fetches: LfsFetches,
) -> Result<bool, Error> {
    let changes = changes_for_touched(repo, tree, touched)?;
    require_valid_paths(repo, changes.keys())?;
    let sparse = SparsePatterns::read(repo, index)?;
    let update = Update { repo, previous: None, tree, changes: &changes, sparse: &sparse };
    restoring_on_failure(repo, &changes, environment, &[], || {
        update.apply(index, environment, fetches, forced, &[])
    })?;
    remove_stray_sparse_files(repo, &changes, &sparse, forced)?;
    Ok(sparse.is_configured()
        && changes.iter().any(|(path, change)| {
            change.new.is_some() && !sparse.contains(path) && !forced.contains(path)
        }))
}

fn changes_for_touched(
    repo: &Repository,
    tree: &Tree<'_>,
    touched: &BTreeSet<Vec<u8>>,
) -> Result<Changes, Error> {
    let index = repo.index().map_err(failed)?;
    let mut changes = Changes::new();
    for path in touched {
        let native = bytes_path(path);
        let old = index.get_path(native, 0).map(|entry| (entry.id, entry.mode));
        let new = crate::tree_switch::optional_tree_entry(tree, native)?
            .map(|entry| (entry.id(), entry.filemode() as u32));
        changes.insert(path.clone(), Change { old, new });
    }
    Ok(changes)
}

fn remove_stray_sparse_files(
    repo: &Repository,
    changes: &Changes,
    sparse: &SparsePatterns,
    forced: &BTreeSet<Vec<u8>>,
) -> Result<(), Error> {
    if !sparse.is_configured() {
        return Ok(());
    }
    let root = worktree(repo)?;
    for (path, change) in changes {
        if change.old.is_none()
            || change.new.is_none()
            || sparse.contains(path)
            || forced.contains(path)
        {
            continue;
        }
        let relative = bytes_path(path);
        if crate::tree_switch::is_below_symlink(root, relative)? {
            continue;
        }
        let target = root.join(relative);
        match fs::symlink_metadata(&target) {
            Ok(metadata) if !metadata.is_dir() => match fs::remove_file(&target) {
                Ok(()) => {}
                Err(error) if is_absent(&error) => {}
                Err(error) => return Err(file_failed(&target, &error)),
            },
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn fetch_missing_lfs_objects(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    trees: &[&Tree<'_>],
) -> Result<LfsFetches, Error> {
    let mut index = repo.index().map_err(failed)?;
    index.read(false).map_err(failed)?;
    let sparse = SparsePatterns::read(repo, &index)?;
    with_filter_session(repo, environment, FilterUse::Checkout, &|| Ok(()), |session| {
        let mut missing: BTreeMap<String, MissingObject> = BTreeMap::new();
        for &tree in trees {
            let diff = repo.diff_tree_to_index(Some(tree), Some(&index), None).map_err(failed)?;
            let mut targets = Vec::new();
            for delta in diff.deltas().filter(|delta| delta.status() != Delta::Added) {
                let file = delta.old_file();
                let path = file
                    .path_bytes()
                    .ok_or_else(|| Error::Diff { detail: OPERATION.to_owned() })?;
                if !matches!(u32::from(file.mode()), LINK_MODE | GITLINK_MODE)
                    && (!sparse.is_configured() || sparse.contains(path))
                {
                    targets.push((bytes_path(path).to_path_buf(), file.id()));
                }
            }
            let (fetches, absent) = session.missing_ahead(tree, &targets)?;
            session.resume(fetches);
            for absent in absent {
                missing
                    .entry(absent.object.oid().to_owned())
                    .and_modify(|known| known.paths = known.paths.max(absent.paths))
                    .or_insert(absent);
            }
        }
        session.fetch_all(missing.into_values().collect())
    })
    .map_err(filter_failure)
}

fn written<'a>(
    changes: &'a Changes,
    sparse: &SparsePatterns,
    forced: &BTreeSet<Vec<u8>>,
) -> Vec<(&'a Path, &'a Change)> {
    changes
        .iter()
        .filter(|(path, change)| change.is_written(path, sparse) || forced.contains(*path))
        .map(|(path, change)| (bytes_path(path), change))
        .collect()
}

fn filtered_files<'a>(
    files: impl Iterator<Item = &'a (&'a Path, &'a Change)>,
) -> Vec<(PathBuf, Oid)> {
    files
        .filter_map(|(path, change)| {
            let (id, mode) = change.new?;
            (!matches!(mode, LINK_MODE | GITLINK_MODE)).then(|| (path.to_path_buf(), id))
        })
        .collect()
}

pub(crate) fn fill_new_worktree(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    attach(repo, environment)?;
    let tree = repo.head().and_then(|head| head.peel_to_tree()).map_err(failed)?;
    prepare_checkout(repo, environment, &tree)?;
    let diff = repo.diff_tree_to_tree(None, Some(&tree), None).map_err(failed)?;
    let fetches = fetch_missing_lfs_objects(repo, environment, &[&tree])?;
    let (mut index, lock) = IndexLock::take(repo, OPERATION)?;
    let changes = changes(&diff)?;
    require_valid_paths(repo, changes.keys())?;
    let sparse = SparsePatterns::read(repo, &index)?;
    let forced = crate::tree_switch::conflicted_index_paths(&index);
    Update { repo, previous: None, tree: &tree, changes: &changes, sparse: &sparse }.apply(
        &mut index,
        environment,
        fetches,
        &forced,
        &[],
    )?;
    commit_index(repo, environment, lock)
}

struct Update<'a> {
    repo: &'a Repository,
    previous: Option<&'a Tree<'a>>,
    tree: &'a Tree<'a>,
    changes: &'a Changes,
    sparse: &'a SparsePatterns,
}

impl Update<'_> {
    // forced carries the paths that are written although the sparse cone
    // excludes them (a conflict, in the filtered switch; the caller's own
    // policy, in a forced reset). NGG-4248 (F9, F1).
    fn apply(
        &self,
        index: &mut Index,
        environment: GitEnvironmentPolicy,
        fetches: LfsFetches,
        forced: &BTreeSet<Vec<u8>>,
        conflicts: &[crate::tree_merge::ConflictStages],
    ) -> Result<(), Error> {
        let Self { repo, previous, tree, changes, sparse } = *self;
        let written = written(changes, sparse, forced);
        clear_replaced(repo, &written)?;
        with_filter_session(repo, environment, FilterUse::Checkout, &|| Ok(()), |session| {
            session.resume(fetches);
            let (attributes, files): (Vec<_>, Vec<_>) = written
                .iter()
                .filter(|(_, change)| !is_gitlink(change.new.or(change.old)))
                .partition(|(path, _)| path.ends_with(ATTRIBUTES_FILE));
            write_files(repo, previous, tree, &attributes)?;
            record(index, &unwritten_attributes(changes, sparse, forced), sparse, forced)?;
            session.request_early(repo, &filtered_files(files.iter().copied()))?;
            write_files(repo, previous, tree, &files)
        })
        .map_err(filter_failure)?;
        create_gitlinks(repo, &written)?;
        record(index, changes, sparse, forced)?;
        // Stages the same index write that materialized the worktree, so a
        // crash between them never leaves conflict markers at stage 0 with
        // no MERGE_HEAD to resume them. NGG-4248 (review M L5).
        crate::tree_merge::stage_conflicts(index, conflicts)?;
        Ok(())
    }
}

fn unwritten_attributes(
    changes: &Changes,
    sparse: &SparsePatterns,
    forced: &BTreeSet<Vec<u8>>,
) -> Changes {
    changes
        .iter()
        .filter(|(path, change)| {
            bytes_path(path).ends_with(ATTRIBUTES_FILE)
                && (change.new.is_none()
                    || (!change.is_written(path, sparse) && !forced.contains(*path)))
        })
        .map(|(path, change)| (path.clone(), *change))
        .collect()
}

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn file_failed(path: &Path, error: &io::Error) -> Error {
    Error::Repo { operation: OPERATION, path: Some(path.to_path_buf()), detail: error.to_string() }
}

pub(crate) fn filter_failure(error: Error) -> Error {
    match error {
        Error::Git { detail, .. } => Error::CheckoutFilterFailed { detail },
        error => error,
    }
}

fn refused(path: &[u8], reason: &str) -> Error {
    Error::Git {
        operation: CHECKOUT_REFUSED,
        detail: format!("{}: {reason}", String::from_utf8_lossy(path)),
    }
}

pub(crate) fn bytes_path(path: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(path))
}

pub(crate) fn is_gitlink(version: Option<Version>) -> bool {
    version.is_some_and(|(_, mode)| mode == GITLINK_MODE)
}

fn worktree(repo: &Repository) -> Result<&Path, Error> {
    repo.workdir().ok_or_else(|| Error::Validation { reason: NO_WORKTREE.to_owned() })
}

pub(crate) fn changes(diff: &Diff<'_>) -> Result<Changes, Error> {
    let mut changes = Changes::new();
    for delta in diff.deltas() {
        let version = |file: &git2::DiffFile<'_>| (file.id(), u32::from(file.mode()));
        let (old, new) = (delta.old_file(), delta.new_file());
        let (old, new) = match delta.status() {
            Delta::Added => (None, Some((new.path_bytes(), version(&new)))),
            Delta::Deleted => (Some((old.path_bytes(), version(&old))), None),
            _ => (Some((old.path_bytes(), version(&old))), Some((new.path_bytes(), version(&new)))),
        };
        for (path, version, is_old) in old
            .into_iter()
            .map(|(path, version)| (path, version, true))
            .chain(new.into_iter().map(|(path, version)| (path, version, false)))
        {
            let path = path.ok_or_else(|| Error::Diff { detail: OPERATION.to_owned() })?;
            let change = changes.entry(path.to_vec()).or_insert(Change { old: None, new: None });
            if is_old {
                change.old = Some(version);
            } else {
                change.new = Some(version);
            }
        }
    }
    Ok(changes)
}

fn retain_unapplied(index: &Index, changes: &mut Changes) -> Result<(), Error> {
    let mut applied = Vec::new();
    for (path, change) in &*changes {
        let relative = bytes_path(path);
        if CONFLICT_STAGES.iter().any(|stage| index.get_path(relative, *stage).is_some()) {
            return Err(refused(path, STAGED));
        }
        let staged = index.get_path(relative, 0).map(|entry| (entry.id, entry.mode));
        if staged == change.new && staged != change.old {
            applied.push(path.clone());
        } else if staged != change.old {
            return Err(refused(path, STAGED));
        }
    }
    for path in applied {
        changes.remove(&path);
    }
    Ok(())
}

fn refuse_lost_work(
    repo: &Repository,
    changes: &Changes,
    sparse: &SparsePatterns,
    occupants: &BTreeSet<Vec<u8>>,
) -> Result<(), Error> {
    let root = worktree(repo)?;
    let removed: BTreeSet<&[u8]> = changes
        .iter()
        .filter(|(_, change)| change.old.is_some())
        .map(|(path, _)| path.as_slice())
        .collect();
    if !removed.is_empty() {
        for path in edited_paths(repo, false).map_err(filter_failure)? {
            let lost = changes.get(&path).is_some_and(|change| {
                change.old.is_some() && !is_gitlink(change.old) && change.is_written(&path, sparse)
            });
            if lost && exists(&root.join(bytes_path(&path)))? {
                return Err(refused(&path, EDITED));
            }
        }
    }
    let config = repo.config().map_err(failed)?;
    let ignore_case = optional_config(config.get_bool(IGNORE_CASE_KEY), OPERATION)? == Some(true);
    let folded: BTreeSet<Vec<u8>> = if ignore_case {
        removed.iter().map(|path| path.to_ascii_lowercase()).collect()
    } else {
        BTreeSet::new()
    };
    // An occupant this call is about to remove on the caller's behalf is
    // not untracked work to protect; see F4(b) (NGG-4248).
    let is_removed = |path: &[u8]| {
        removed.contains(path)
            || occupants.iter().any(|occupant| occupant.as_slice() == path)
            || (ignore_case && folded.contains(&path.to_ascii_lowercase()))
    };
    let mut parents = HashSet::new();
    for (path, change) in changes {
        if !change.is_written(path, sparse) {
            continue;
        }
        for ancestor in bytes_path(path).ancestors().skip(1) {
            if ancestor.as_os_str().is_empty() || !parents.insert(ancestor) {
                break;
            }
            let bytes = ancestor.as_os_str().as_bytes();
            match fs::symlink_metadata(root.join(ancestor)) {
                Ok(metadata) if metadata.is_dir() || is_removed(bytes) => {}
                Ok(_) => return Err(refused(bytes, UNTRACKED)),
                Err(error) if is_absent(&error) => {}
                Err(error) => return Err(file_failed(ancestor, &error)),
            }
        }
        let populated = is_gitlink(change.old) && !is_gitlink(change.new);
        if change.new.is_none() || (change.old.is_some() && !populated) {
            continue;
        }
        let target = root.join(bytes_path(path));
        match fs::symlink_metadata(&target) {
            Ok(metadata) if metadata.is_dir() && is_gitlink(change.new) => {}
            Ok(metadata) if metadata.is_dir() => {
                if holds_untracked(root, &target, &is_removed)? {
                    return Err(refused(path, UNTRACKED));
                }
            }
            Ok(_) if is_removed(path) => {}
            Ok(_) => return Err(refused(path, UNTRACKED)),
            Err(error) if is_absent(&error) => {}
            Err(error) => return Err(file_failed(&target, &error)),
        }
    }
    Ok(())
}

fn exists(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if is_absent(&error) => Ok(false),
        Err(error) => Err(file_failed(path, &error)),
    }
}

fn holds_untracked(
    root: &Path,
    directory: &Path,
    is_removed: &impl Fn(&[u8]) -> bool,
) -> Result<bool, Error> {
    let mut waiting = vec![directory.to_path_buf()];
    while let Some(directory) = waiting.pop() {
        if exists(&directory.join(GIT_ENTRY))? {
            return Ok(true);
        }
        for entry in fs::read_dir(&directory).map_err(|error| file_failed(&directory, &error))? {
            let entry = entry.map_err(|error| file_failed(&directory, &error))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|error| file_failed(&path, &error))?;
            let relative = path
                .strip_prefix(root)
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
            if kind.is_dir() {
                waiting.push(path);
            } else if !is_removed(relative.as_os_str().as_bytes()) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn write_files(
    repo: &Repository,
    previous: Option<&Tree<'_>>,
    tree: &Tree<'_>,
    files: &[&(&Path, &Change)],
) -> Result<(), Error> {
    if files.is_empty() {
        return Ok(());
    }
    let baseline = match previous {
        Some(previous) => repo.find_tree(previous.id()).map_err(failed)?,
        None => {
            let empty = repo.treebuilder(None).and_then(|builder| builder.write());
            repo.find_tree(empty.map_err(failed)?).map_err(failed)?
        }
    };
    write_filtered(repo, &baseline, tree, files.iter().map(|(path, _)| *path))
}

fn clear_replaced(repo: &Repository, written: &[(&Path, &Change)]) -> Result<(), Error> {
    for (path, change) in written.iter().filter(|(_, change)| change.old.is_some()) {
        if is_gitlink(change.old) == is_gitlink(change.new) {
            continue;
        }
        let target = recovery_path(repo, &encode(path.as_os_str().as_bytes()))?;
        let cleared =
            if is_gitlink(change.old) { fs::remove_dir(&target) } else { fs::remove_file(&target) };
        match cleared {
            Err(error)
                if !is_absent(&error) && error.kind() != io::ErrorKind::DirectoryNotEmpty =>
            {
                return Err(file_failed(&target, &error));
            }
            _ => {}
        }
    }
    Ok(())
}

fn create_gitlinks(repo: &Repository, written: &[(&Path, &Change)]) -> Result<(), Error> {
    for (path, _) in written.iter().filter(|(_, change)| is_gitlink(change.new)) {
        let target = recovery_path(repo, &encode(path.as_os_str().as_bytes()))?;
        fs::create_dir_all(&target).map_err(|error| file_failed(&target, &error))?;
    }
    Ok(())
}

fn record(
    index: &mut Index,
    changes: &Changes,
    sparse: &SparsePatterns,
    forced: &BTreeSet<Vec<u8>>,
) -> Result<(), Error> {
    for (path, _) in changes.iter().filter(|(_, change)| change.new.is_none()) {
        for stage in INDEX_STAGES {
            if index.get_path(bytes_path(path), stage).is_some() {
                index.remove(bytes_path(path), stage).map_err(failed)?;
            }
        }
    }
    for (path, change) in changes {
        let Some((id, mode)) = change.new else {
            continue;
        };
        let written = index.get_path(bytes_path(path), 0).filter(|entry| entry.id == id);
        let mut entry = match written {
            Some(written) => written,
            None => index_entry(path.clone(), id, mode),
        };
        entry.mode = mode;
        entry.flags &= !IndexEntryFlag::VALID.bits();
        entry.flags_extended &=
            !(IndexEntryExtendedFlag::SKIP_WORKTREE | IndexEntryExtendedFlag::INTENT_TO_ADD).bits();
        // A conflicted path is force-included although it sits outside the
        // sparse cone; see the forced set this shares with written() and
        // unwritten_attributes(). NGG-4248 (F9).
        if !sparse.contains(path) && !forced.contains(path) {
            entry.flags_extended |= IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
        }
        index.add(&entry).map_err(failed)?;
    }
    Ok(())
}

pub(crate) fn read_stat(entry: &mut IndexEntry, metadata: &fs::Metadata) {
    entry.ctime = IndexTime::new(metadata.ctime() as i32, metadata.ctime_nsec() as u32);
    entry.mtime = IndexTime::new(metadata.mtime() as i32, metadata.mtime_nsec() as u32);
    entry.dev = metadata.dev() as u32;
    entry.ino = metadata.ino() as u32;
    entry.uid = metadata.uid();
    entry.gid = metadata.gid();
    entry.file_size = metadata.len() as u32;
}
