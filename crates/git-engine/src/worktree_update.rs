use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use git2::{
    Delta, Diff, Index, IndexEntry, IndexEntryExtendedFlag, IndexTime, Oid, Repository, Tree,
    build::CheckoutBuilder,
};
use shared_errors::Error;

use crate::GitEnvironmentPolicy;
use crate::checkout::CHECKOUT_REFUSED;
use crate::checkout_filters::restoring_on_failure;
use crate::discard::{GITLINK_MODE, LINK_MODE, index_entry};
use crate::external_filter::{FilterUse, with_filter_session};
use crate::git_environment::optional_config;
use crate::repository::git_err;
use crate::status::{SparsePatterns, dirty_workdir_paths};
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

type Version = (Oid, u32);

struct Change {
    old: Option<Version>,
    new: Option<Version>,
}

type Changes = BTreeMap<Vec<u8>, Change>;

pub(crate) fn update_worktree(
    repo: &Repository,
    previous: Option<&Tree<'_>>,
    tree: &Tree<'_>,
    environment: GitEnvironmentPolicy,
    cancelled: &AtomicBool,
) -> Result<(), Error> {
    let diff = repo.diff_tree_to_tree(previous, Some(tree), None).map_err(failed)?;
    let mut index = repo.index().map_err(failed)?;
    index.read(true).map_err(failed)?;
    let mut changes = changes(&diff)?;
    retain_unapplied(&index, &mut changes)?;
    let sparse = SparsePatterns::read(repo, &index)?;
    refuse_lost_work(repo, &changes, &sparse)?;
    let update = Update { repo, previous, tree, changes: &changes, sparse: &sparse };
    restoring_on_failure(repo, &diff, environment, || {
        update.apply(&mut index, environment, cancelled)
    })
}

pub(crate) fn fill_new_worktree(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let tree = repo.head().and_then(|head| head.peel_to_tree()).map_err(failed)?;
    let mut index = repo.index().map_err(failed)?;
    index.read(true).map_err(failed)?;
    let changes = changes(&repo.diff_tree_to_tree(None, Some(&tree), None).map_err(failed)?)?;
    let sparse = SparsePatterns::read(repo, &index)?;
    Update { repo, previous: None, tree: &tree, changes: &changes, sparse: &sparse }.apply(
        &mut index,
        environment,
        &AtomicBool::new(false),
    )
}

struct Update<'a> {
    repo: &'a Repository,
    previous: Option<&'a Tree<'a>>,
    tree: &'a Tree<'a>,
    changes: &'a Changes,
    sparse: &'a SparsePatterns,
}

impl Update<'_> {
    fn apply(
        &self,
        index: &mut Index,
        environment: GitEnvironmentPolicy,
        cancelled: &AtomicBool,
    ) -> Result<(), Error> {
        let Self { repo, previous, tree, changes, sparse } = *self;
        let written: Vec<_> = changes
            .iter()
            .filter(|(path, change)| change.new.is_none() || sparse.contains(path))
            .map(|(path, change)| (bytes_path(path), change))
            .collect();
        clear_replaced(repo, &written)?;
        with_filter_session(repo, environment, FilterUse::Checkout, cancelled, |session| {
            let (attributes, files): (Vec<_>, Vec<_>) = written
                .iter()
                .filter(|(_, change)| !is_gitlink(change.new.or(change.old)))
                .partition(|(path, _)| path.ends_with(ATTRIBUTES_FILE));
            write_files(repo, previous, tree, &attributes)?;
            let targets: Vec<_> = files
                .iter()
                .filter_map(|(path, change)| {
                    let (id, mode) = change.new?;
                    (mode != LINK_MODE).then(|| (path.to_path_buf(), id))
                })
                .collect();
            session.request_early(repo, &targets)?;
            write_files(repo, previous, tree, &files)
        })
        .map_err(filter_failure)?;
        create_gitlinks(repo, &written)?;
        record(repo, index, changes, sparse)
    }
}

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn file_failed(path: &Path, error: &io::Error) -> Error {
    Error::Repo { operation: OPERATION, path: Some(path.to_path_buf()), detail: error.to_string() }
}

fn filter_failure(error: Error) -> Error {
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

fn bytes_path(path: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(path))
}

fn is_gitlink(version: Option<Version>) -> bool {
    version.is_some_and(|(_, mode)| mode == GITLINK_MODE)
}

fn worktree(repo: &Repository) -> Result<&Path, Error> {
    repo.workdir().ok_or_else(|| Error::Validation { reason: NO_WORKTREE.to_owned() })
}

fn changes(diff: &Diff<'_>) -> Result<Changes, Error> {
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
) -> Result<(), Error> {
    let root = worktree(repo)?;
    let removed: BTreeSet<&[u8]> = changes
        .iter()
        .filter(|(_, change)| change.old.is_some())
        .map(|(path, _)| path.as_slice())
        .collect();
    if !removed.is_empty() {
        for path in dirty_workdir_paths(repo, false, false).map_err(filter_failure)? {
            let lost = changes
                .get(&path)
                .is_some_and(|change| change.old.is_some() && !is_gitlink(change.old));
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
    let is_removed = |path: &[u8]| {
        removed.contains(path) || (ignore_case && folded.contains(&path.to_ascii_lowercase()))
    };
    for (path, change) in changes {
        let populated = is_gitlink(change.old) && !is_gitlink(change.new);
        if change.new.is_none() || (change.old.is_some() && !populated) || !sparse.contains(path) {
            continue;
        }
        for ancestor in bytes_path(path).ancestors().skip(1) {
            let bytes = ancestor.as_os_str().as_bytes();
            match fs::symlink_metadata(root.join(ancestor)) {
                Ok(metadata) if metadata.is_dir() => break,
                Ok(_) if is_removed(bytes) => break,
                Ok(_) => return Err(refused(bytes, UNTRACKED)),
                Err(error) if is_absent(&error) => {}
                Err(error) => return Err(file_failed(ancestor, &error)),
            }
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
    if exists(&directory.join(GIT_ENTRY))? {
        return Ok(true);
    }
    for entry in fs::read_dir(directory).map_err(|error| file_failed(directory, &error))? {
        let entry = entry.map_err(|error| file_failed(directory, &error))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| file_failed(&path, &error))?;
        let relative = path
            .strip_prefix(root)
            .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
        let lost = if kind.is_dir() {
            holds_untracked(root, &path, is_removed)?
        } else {
            !is_removed(relative.as_os_str().as_bytes())
        };
        if lost {
            return Ok(true);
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
    let mut checkout = CheckoutBuilder::new();
    checkout.force().update_index(false).disable_pathspec_match(true).baseline(&baseline);
    for (path, _) in files {
        checkout.path(*path).map_err(failed)?;
    }
    repo.checkout_tree(tree.as_object(), Some(&mut checkout)).map_err(failed)
}

fn clear_replaced(repo: &Repository, written: &[(&Path, &Change)]) -> Result<(), Error> {
    let root = worktree(repo)?;
    for (path, change) in written.iter().filter(|(_, change)| change.old.is_some()) {
        let target = root.join(path);
        let cleared = match (is_gitlink(change.old), is_gitlink(change.new)) {
            (true, false) => fs::remove_dir(&target),
            (false, true) => fs::remove_file(&target),
            _ => continue,
        };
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
    let root = worktree(repo)?;
    for (path, _) in written.iter().filter(|(_, change)| is_gitlink(change.new)) {
        let target = root.join(path);
        fs::create_dir_all(&target).map_err(|error| file_failed(&target, &error))?;
    }
    Ok(())
}

fn record(
    repo: &Repository,
    index: &mut Index,
    changes: &Changes,
    sparse: &SparsePatterns,
) -> Result<(), Error> {
    let root = worktree(repo)?;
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
        let mut entry = index_entry(path.clone(), id, mode);
        if sparse.contains(path) {
            let target: PathBuf = root.join(bytes_path(path));
            let metadata =
                fs::symlink_metadata(&target).map_err(|error| file_failed(&target, &error))?;
            if mode != GITLINK_MODE {
                read_stat(&mut entry, &metadata);
            }
        } else {
            entry.flags_extended |= IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
        }
        index.add(&entry).map_err(failed)?;
    }
    index.write().map_err(failed)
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
