use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::io::ErrorKind as IoErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::build::CheckoutBuilder;
use git2::{
    Delta, ErrorCode, Index, IndexEntry, IndexEntryExtendedFlag, ObjectType, Oid, Repository,
    StatusOptions, Tree,
};
use shared_errors::{Error, StashMutationRefusal};
use shared_types::{StashEntry, StashSaveRequest};

use crate::{
    GitEnvironmentPolicy,
    checkout_filters::is_name_on_disk,
    discard::{changed_from, index_entry},
    external_filter::{FilterUse, with_filters},
    open_change::IndexLock,
    path_identity::{decode, encode},
    repository::{git_err, open_repository},
    validation::validated_diff_path,
};

use super::STASH_REF;

const OPERATION: &str = "save_stash";
const WORKTREE_MISSING: &str = "the repository has no working tree";
const SAVED_STASH_MISSING: &str = "saved stash entry is no longer in the stash list";
const DETACHED_BRANCH: &str = "(no branch)";
const SHORT_OID_CHARACTERS: usize = 7;
const GITLINK_MODE: u32 = 0o160000;
const FIRST_CONFLICT_STAGE: i32 = 1;
const LAST_CONFLICT_STAGE: i32 = 3;

struct Selected {
    path: Vec<u8>,
    head: Option<(Oid, u32)>,
    staged: Option<IndexEntry>,
    on_disk: bool,
    sparse: bool,
    submodule: bool,
}

impl Selected {
    fn untracked(&self) -> bool {
        self.head.is_none() && self.staged.is_none()
    }

    fn relative(&self) -> &Path {
        relative(&self.path)
    }

    fn staged_differs(&self) -> bool {
        self.staged.as_ref().map(|entry| (entry.id, entry.mode)) != self.head
    }
}

struct Trees {
    index: Oid,
    worktree: Oid,
    untracked: Option<Oid>,
}

pub(super) fn save(
    repo_path: &str,
    repository: &Repository,
    request: &StashSaveRequest,
) -> Result<StashEntry, Error> {
    let requested = requested_paths(&request.paths)?;
    let whole = requested.is_empty();
    let head = repository.head().map_err(failed)?;
    let base = head.peel_to_commit().map_err(failed)?;
    let base_tree = base.tree().map_err(failed)?;
    let (mut index, lock) = IndexLock::take(repository, OPERATION)?;
    let paths = match whole {
        true => changed_files(repository, request.include_untracked)?,
        false => {
            let files = files_below_folders(repository, requested, request.include_untracked)?;
            refuse_case_twins(&files)?;
            files
        }
    };
    refuse_conflicted(&index, &paths)?;
    let selected = select(repository, &index, &base_tree, &paths, whole)?;
    if !whole {
        refuse_split_renames(repository, &paths)?;
    }
    refuse_unavailable(repository, &selected, request.include_untracked)?;
    let signature =
        repository.signature().map_err(|_| refused(StashMutationRefusal::MissingIdentity))?;

    let trees = build_trees(repo_path, &base_tree, &selected)?;
    let worktree = repository.find_tree(trees.worktree).map_err(failed)?;
    let mut changed = Vec::new();
    for entry in &selected {
        let current = file_entry(&worktree, entry.relative())?;
        if entry.untracked() || entry.staged_differs() || current != entry.head {
            changed.push(entry);
        }
    }
    if changed.is_empty() {
        return Err(refused(StashMutationRefusal::NoLocalChanges));
    }

    let branch = match repository.head_detached().map_err(failed)? {
        true => DETACHED_BRANCH.into(),
        false => String::from_utf8_lossy(head.shorthand_bytes()),
    };
    let short: String = base.id().to_string().chars().take(SHORT_OID_CHARACTERS).collect();
    let summary: String = base.summary_bytes().map(String::from_utf8_lossy).into_iter().collect();
    let prefix = format!("{branch}: {short} {summary}");
    let message = match &request.message {
        Some(message) => format!("On {branch}: {message}"),
        None => format!("WIP on {prefix}"),
    };
    let commit = |message: &str, tree: Oid, parents: &[&git2::Commit<'_>]| {
        let tree = repository.find_tree(tree)?;
        let id = repository.commit(None, &signature, &signature, message, &tree, parents)?;
        repository.find_commit(id)
    };
    let staged = commit(&format!("index on {prefix}\n"), trees.index, &[&base]).map_err(failed)?;
    let untracked = trees
        .untracked
        .map(|tree| commit(&format!("untracked files on {prefix}\n"), tree, &[]))
        .transpose()
        .map_err(failed)?;
    let mut parents = vec![&base, &staged];
    parents.extend(untracked.as_ref());
    let stash = commit(&format!("{message}\n"), trees.worktree, &parents).map_err(failed)?.id();
    repository.reference_ensure_log(STASH_REF).map_err(failed)?;
    repository.reference(STASH_REF, stash, true, &message).map_err(failed)?;

    let saved = restore(repository, &mut index, &trees, &changed, request.keep_index)
        .and_then(|left| {
            lock.commit().map_err(failed)?;
            let entry = crate::stash::list_stashes(repo_path)?
                .entries
                .into_iter()
                .find(|entry| entry.oid == stash.to_string())
                .ok_or_else(|| detail(SAVED_STASH_MISSING))?;
            Ok((entry, left))
        })
        .map_err(|error| {
            detail(format!("stash {stash}: {error}; changes may be in the stash list"))
        });
    let (entry, left) = saved?;
    if left.is_empty() {
        return Ok(entry);
    }
    Err(refused(StashMutationRefusal::FilesChangedWhileSaved {
        stash_oid: entry.oid,
        paths: left.iter().map(|path| encode(path)).collect(),
    }))
}

fn requested_paths(paths: &[String]) -> Result<BTreeSet<Vec<u8>>, Error> {
    let mut requested = BTreeSet::new();
    for path in paths {
        if !path.is_empty() {
            validated_diff_path(path)?;
        }
        requested.insert(decode(path)?);
    }
    Ok(requested)
}

fn refuse_case_twins(paths: &BTreeSet<Vec<u8>>) -> Result<(), Error> {
    let folded: BTreeSet<_> = paths.iter().map(|path| path.to_ascii_lowercase()).collect();
    match folded.len() == paths.len() {
        true => Ok(()),
        false => Err(not_separable(paths)),
    }
}

fn changed_files(
    repository: &Repository,
    include_untracked: bool,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let mut options = StatusOptions::new();
    options
        .include_untracked(include_untracked)
        .recurse_untracked_dirs(include_untracked)
        .update_index(false);
    let statuses = repository.statuses(Some(&mut options)).map_err(failed)?;
    Ok(statuses
        .iter()
        .map(|entry| entry.path_bytes().to_vec())
        .filter(|path| !path.ends_with(b"/"))
        .collect())
}

fn files_below_folders(
    repository: &Repository,
    requested: BTreeSet<Vec<u8>>,
    include_untracked: bool,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let changed = changed_files(repository, include_untracked)?;
    let root = repository.workdir().ok_or_else(|| detail(WORKTREE_MISSING))?;
    let mut files = BTreeSet::new();
    for path in requested {
        let is_folder = path.is_empty()
            || metadata(&root.join(relative(&path)))?.is_some_and(|found| found.is_dir());
        let below: Vec<_> = changed
            .iter()
            .filter(|file| {
                path.is_empty()
                    || file.strip_prefix(path.as_slice()).is_some_and(|rest| rest.starts_with(b"/"))
            })
            .cloned()
            .collect();
        match !changed.contains(&path) && (is_folder || !below.is_empty()) {
            true => files.extend(below),
            false => {
                files.insert(path);
            }
        }
    }
    Ok(files)
}

fn refuse_conflicted(index: &Index, paths: &BTreeSet<Vec<u8>>) -> Result<(), Error> {
    let conflicted: Vec<_> = paths
        .iter()
        .filter(|path| {
            (FIRST_CONFLICT_STAGE..=LAST_CONFLICT_STAGE)
                .any(|stage| index.get_path(relative(path), stage).is_some())
        })
        .map(|path| encode(path))
        .collect();
    match conflicted.is_empty() {
        true => Ok(()),
        false => Err(refused(StashMutationRefusal::PathsConflicted { paths: conflicted })),
    }
}

fn select(
    repository: &Repository,
    index: &Index,
    head: &Tree<'_>,
    paths: &BTreeSet<Vec<u8>>,
    whole: bool,
) -> Result<Vec<Selected>, Error> {
    let root = repository.workdir().ok_or_else(|| detail(WORKTREE_MISSING))?;
    let mut selected = Vec::new();
    let mut inseparable = BTreeSet::new();
    for path in paths {
        let file = relative(path);
        let head_entry = tree_entry(head, file)?;
        let staged = index.get_path(file, 0).filter(|entry| entry.path == *path);
        let disk = metadata(&root.join(file))?;
        let submodule = head_entry.is_some_and(|(_, mode)| mode == GITLINK_MODE)
            || staged.as_ref().is_some_and(|entry| entry.mode == GITLINK_MODE);
        let sparse = disk.is_none()
            && staged.as_ref().is_some_and(|entry| {
                entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits() != 0
            });
        if !whole && blocks_selection(index, head, root, path, head_entry, submodule)? {
            inseparable.insert(path.clone());
        }
        let on_disk = match submodule {
            true => Repository::open(root.join(file)).is_ok(),
            false => {
                disk.is_some_and(|found| !found.is_dir())
                    && (staged.is_some() || is_name_on_disk(repository, &encode(path))?)
            }
        };
        selected.push(Selected {
            path: path.clone(),
            head: head_entry.filter(|(_, mode)| !is_folder(*mode)),
            staged,
            on_disk,
            sparse,
            submodule,
        });
    }
    match inseparable.is_empty() {
        true => Ok(selected),
        false => Err(not_separable(&inseparable)),
    }
}

fn blocks_selection(
    index: &Index,
    head: &Tree<'_>,
    root: &Path,
    path: &[u8],
    head_entry: Option<(Oid, u32)>,
    submodule: bool,
) -> Result<bool, Error> {
    let file = relative(path);
    let mut folder = path.to_vec();
    folder.push(b'/');
    let holds_folder = match index.find_prefix(folder) {
        Ok(_) => true,
        Err(error) if error.code() == ErrorCode::NotFound => false,
        Err(error) => return Err(failed(error)),
    };
    let mut blocked = submodule
        || holds_folder
        || metadata(&root.join(file))?.is_some_and(|found| found.is_dir())
        || head_entry.is_some_and(|(_, mode)| is_folder(mode));
    for parent in parents(file) {
        let tracked_file = index.get_path(parent, 0).is_some()
            || tree_entry(head, parent)?.is_some_and(|(_, mode)| !is_folder(mode));
        let occupied = metadata(&root.join(parent))?.is_some_and(|found| !found.is_dir());
        blocked = blocked || tracked_file || occupied;
    }
    Ok(blocked)
}

fn parents(file: &Path) -> impl Iterator<Item = &Path> {
    file.ancestors().skip(1).filter(|parent| !parent.as_os_str().is_empty())
}

fn refuse_split_renames(repository: &Repository, paths: &BTreeSet<Vec<u8>>) -> Result<(), Error> {
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .renames_head_to_index(true)
        .renames_index_to_workdir(true)
        .update_index(false);
    let statuses = repository.statuses(Some(&mut options)).map_err(failed)?;
    let mut split = BTreeSet::new();
    for entry in statuses.iter() {
        for delta in [entry.head_to_index(), entry.index_to_workdir()].into_iter().flatten() {
            if delta.status() != Delta::Renamed {
                continue;
            }
            let sides: Vec<_> = [delta.old_file(), delta.new_file()]
                .iter()
                .filter_map(git2::DiffFile::path_bytes)
                .map(<[u8]>::to_vec)
                .collect();
            if sides.iter().any(|side| paths.contains(side))
                && !sides.iter().all(|side| paths.contains(side))
            {
                split.extend(sides);
            }
        }
    }
    match split.is_empty() {
        true => Ok(()),
        false => Err(not_separable(&split)),
    }
}

fn refuse_unavailable(
    repository: &Repository,
    selected: &[Selected],
    include_untracked: bool,
) -> Result<(), Error> {
    let mut untracked = Vec::new();
    for entry in selected.iter().filter(|entry| entry.untracked()) {
        if !entry.on_disk {
            return Err(refused(StashMutationRefusal::NoLocalChanges));
        }
        if repository.is_path_ignored(entry.relative()).map_err(failed)? {
            return Err(not_separable(&BTreeSet::from([entry.path.clone()])));
        }
        untracked.push(encode(&entry.path));
    }
    match include_untracked || untracked.is_empty() {
        true => Ok(()),
        false => Err(refused(StashMutationRefusal::UntrackedNotIncluded { paths: untracked })),
    }
}

fn build_trees(repo_path: &str, head: &Tree<'_>, selected: &[Selected]) -> Result<Trees, Error> {
    let scratch = open_repository(repo_path)?;
    let mut index = scratch.index().map_err(failed)?;
    let mut write = || -> Result<Trees, git2::Error> {
        index.read_tree(head)?;
        for entry in selected {
            match &entry.staged {
                Some(staged) => index.add(staged)?,
                None if entry.head.is_some() => index.remove_path(entry.relative())?,
                None => {}
            }
        }
        let staged = index.write_tree()?;
        for entry in selected.iter().filter(|entry| !entry.untracked()) {
            if entry.on_disk {
                index.add_path(entry.relative())?;
            } else if !entry.sparse
                && !entry.submodule
                && index.get_path(entry.relative(), 0).is_some()
            {
                index.remove_path(entry.relative())?;
            }
        }
        let worktree = index.write_tree()?;
        index.clear()?;
        for entry in selected.iter().filter(|entry| entry.untracked()) {
            index.add_path(entry.relative())?;
        }
        let untracked = match selected.iter().any(Selected::untracked) {
            true => Some(index.write_tree()?),
            false => None,
        };
        Ok(Trees { index: staged, worktree, untracked })
    };
    let environment = GitEnvironmentPolicy::ScrubInherited;
    with_filters(&scratch, environment, FilterUse::Stash, &|| Ok(()), || Ok(write()))?
        .map_err(failed)
}

fn restore(
    repository: &Repository,
    index: &mut Index,
    trees: &Trees,
    changed: &[&Selected],
    keep_index: bool,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let root = repository.workdir().ok_or_else(|| detail(WORKTREE_MISSING))?;
    let worktree = repository.find_tree(trees.worktree).map_err(failed)?;
    let untracked =
        trees.untracked.map(|tree| repository.find_tree(tree)).transpose().map_err(failed)?;
    index.read(false).map_err(failed)?;
    let identity = |entry: &IndexEntry| (entry.id, entry.mode);
    let mut left = BTreeSet::new();
    for entry in changed {
        let current = staged_entry(index, &entry.path);
        if current.as_ref().map(identity) != entry.staged.as_ref().map(identity) {
            left.insert(entry.path.clone());
        }
    }
    if !keep_index {
        let resets: Vec<_> = changed
            .iter()
            .filter(|entry| entry.staged_differs() || entry.untracked())
            .filter(|entry| !left.contains(&entry.path))
            .collect();
        for entry in resets.iter().filter(|entry| entry.head.is_none() && entry.staged.is_some()) {
            index.remove_path(entry.relative()).map_err(failed)?;
        }
        for entry in &resets {
            let Some((id, mode)) = entry.head else {
                continue;
            };
            let reset = match staged_entry(index, &entry.path).filter(|_| entry.sparse) {
                Some(sparse) => IndexEntry { id, mode, ..sparse },
                None => index_entry(entry.path.clone(), id, mode),
            };
            index.add(&reset).map_err(failed)?;
        }
    }
    let (kept, dropped): (Vec<_>, Vec<_>) = changed
        .iter()
        .filter(|entry| !entry.sparse && !entry.submodule && !left.contains(&entry.path))
        .map(|entry| (entry, staged_entry(index, &entry.path).is_some()))
        .partition(|(_, kept)| *kept);
    for (entry, kept) in dropped.into_iter().chain(kept) {
        let saved = match entry.untracked() {
            true => untracked.as_ref(),
            false => Some(&worktree),
        };
        let expected = match saved {
            Some(tree) => file_entry(tree, entry.relative())?,
            None => None,
        };
        if !unchanged(repository, root, &entry.path, expected)? {
            left.insert(entry.path.clone());
        } else if kept {
            checkout(repository, index, entry.relative())?;
        } else {
            remove(root, entry.relative())?;
        }
    }
    Ok(left)
}

fn staged_entry(index: &Index, path: &[u8]) -> Option<IndexEntry> {
    index.get_path(relative(path), 0).filter(|entry| entry.path == path)
}

fn unchanged(
    repository: &Repository,
    root: &Path,
    path: &[u8],
    expected: Option<(Oid, u32)>,
) -> Result<bool, Error> {
    let file = relative(path);
    for parent in parents(file) {
        if metadata(&root.join(parent))?.is_some_and(|found| !found.is_dir()) {
            return Ok(false);
        }
    }
    let absolute = root.join(file);
    match (metadata(&absolute)?, expected) {
        (None, None) => Ok(true),
        (Some(found), None) if found.is_dir() => {
            let mut held = fs::read_dir(&absolute).map_err(|error| detail(error.to_string()))?;
            Ok(held.next().is_none())
        }
        (Some(found), Some((id, mode))) if !found.is_dir() => {
            let saved = vec![index_entry(path.to_vec(), id, mode)];
            Ok(!changed_from(repository, saved)?.contains(path))
        }
        _ => Ok(false),
    }
}

fn checkout(repository: &Repository, index: &mut Index, file: &Path) -> Result<(), Error> {
    let mut checkout = CheckoutBuilder::new();
    checkout
        .force()
        .recreate_missing(true)
        .disable_pathspec_match(true)
        .update_index(false)
        .refresh(false);
    checkout.path(file).map_err(failed)?;
    let environment = GitEnvironmentPolicy::ScrubInherited;
    with_filters(repository, environment, FilterUse::Checkout, &|| Ok(()), || {
        repository.checkout_index(Some(index), Some(&mut checkout)).map_err(failed)
    })
}

fn remove(root: &Path, file: &Path) -> Result<(), Error> {
    let absolute = root.join(file);
    if metadata(&absolute)?.is_none_or(|found| found.is_dir()) {
        return Ok(());
    }
    fs::remove_file(&absolute).map_err(|error| detail(error.to_string()))?;
    let mut folder = absolute.parent();
    while let Some(current) = folder.filter(|current| *current != root) {
        if fs::remove_dir(current).is_err() {
            break;
        }
        folder = current.parent();
    }
    Ok(())
}

fn metadata(path: &Path) -> Result<Option<Metadata>, Error> {
    match fs::symlink_metadata(path) {
        Ok(found) => Ok(Some(found)),
        Err(error)
            if matches!(error.kind(), IoErrorKind::NotFound | IoErrorKind::NotADirectory) =>
        {
            Ok(None)
        }
        Err(error) => Err(detail(error.to_string())),
    }
}

fn tree_entry(tree: &Tree<'_>, path: &Path) -> Result<Option<(Oid, u32)>, Error> {
    match tree.get_path(path) {
        Ok(entry) => Ok(Some((entry.id(), entry.filemode() as u32))),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(failed(error)),
    }
}

fn file_entry(tree: &Tree<'_>, path: &Path) -> Result<Option<(Oid, u32)>, Error> {
    Ok(tree_entry(tree, path)?.filter(|(_, mode)| !is_folder(*mode)))
}

fn is_folder(mode: u32) -> bool {
    mode == u32::from(git2::FileMode::Tree)
}

fn relative(path: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(path))
}

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn detail(detail: impl Into<String>) -> Error {
    Error::Git { operation: OPERATION, detail: detail.into() }
}

fn refused(reason: StashMutationRefusal) -> Error {
    Error::StashMutationRefused { operation: OPERATION, reason }
}

fn not_separable(paths: &BTreeSet<Vec<u8>>) -> Error {
    let paths = paths.iter().map(|path| encode(path)).collect();
    refused(StashMutationRefusal::PathsNotSeparable { paths })
}
