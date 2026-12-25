use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::io::ErrorKind as IoErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::build::CheckoutBuilder;
use git2::{Delta, ErrorCode, Index, IndexEntry, ObjectType, Oid, Repository, StatusOptions, Tree};
use shared_errors::{Error, StashMutationRefusal};
use shared_types::{StashEntry, StashSaveRequest};

use crate::{
    GitEnvironmentPolicy,
    discard::index_entry,
    external_filter::{FilterUse, with_filters},
    path_identity::{decode, encode},
    repository::{git_err, open_repository},
    validation::validated_diff_path,
};

use super::STASH_REF;

const OPERATION: &str = "save_stash";
const WORKTREE_MISSING: &str = "the repository has no working tree";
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
    let paths = files_below_folders(repository, requested, request.include_untracked)?;
    let head = repository.head().map_err(failed)?;
    let base = head.peel_to_commit().map_err(failed)?;
    let base_tree = base.tree().map_err(failed)?;
    let index = repository.index().map_err(failed)?;
    refuse_conflicted(&index, &paths)?;
    let selected = select(repository, &index, &base_tree, &paths)?;
    refuse_split_renames(repository, &paths)?;
    refuse_unavailable(repository, &selected, request.include_untracked)?;
    let signature =
        repository.signature().map_err(|_| refused(StashMutationRefusal::MissingIdentity))?;

    let trees = build_trees(repo_path, &base_tree, &selected)?;
    let worktree = repository.find_tree(trees.worktree).map_err(failed)?;
    let mut changed = Vec::new();
    for entry in &selected {
        let current = tree_entry(&worktree, entry.relative())?;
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

    let saved = restore(repo_path, &changed, request.keep_index).and_then(|()| {
        crate::stash::list_stashes(repo_path)?
            .entries
            .into_iter()
            .find(|entry| entry.oid == stash.to_string())
            .ok_or_else(|| detail(super::mutation::SAVED_STASH_MISSING))
    });
    saved.map_err(|error| {
        detail(format!("stash {stash}: {error}; changes may be in the stash list"))
    })
}

fn requested_paths(paths: &[String]) -> Result<BTreeSet<Vec<u8>>, Error> {
    let mut requested = BTreeSet::new();
    for path in paths {
        if !path.is_empty() {
            validated_diff_path(path)?;
        }
        requested.insert(decode(path)?);
    }
    let folded: BTreeSet<_> = requested.iter().map(|path| path.to_ascii_lowercase()).collect();
    if folded.len() != requested.len() {
        return Err(not_separable(&requested));
    }
    Ok(requested)
}

fn files_below_folders(
    repository: &Repository,
    requested: BTreeSet<Vec<u8>>,
    include_untracked: bool,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let mut options = StatusOptions::new();
    options
        .include_untracked(include_untracked)
        .recurse_untracked_dirs(include_untracked)
        .update_index(false);
    let statuses = repository.statuses(Some(&mut options)).map_err(failed)?;
    let changed: BTreeSet<_> = statuses.iter().map(|entry| entry.path_bytes().to_vec()).collect();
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
) -> Result<Vec<Selected>, Error> {
    let root = repository.workdir().ok_or_else(|| detail(WORKTREE_MISSING))?;
    let mut selected = Vec::new();
    let mut inseparable = BTreeSet::new();
    for path in paths {
        let file = relative(path);
        let head_entry = tree_entry(head, file)?;
        let staged = index.get_path(file, 0).filter(|entry| entry.path == *path);
        let disk = metadata(&root.join(file))?;
        let mut folder = path.clone();
        folder.push(b'/');
        let holds_folder = match index.find_prefix(folder) {
            Ok(_) => true,
            Err(error) if error.code() == ErrorCode::NotFound => false,
            Err(error) => return Err(failed(error)),
        };
        let mut blocked = holds_folder
            || disk.as_ref().is_some_and(Metadata::is_dir)
            || head_entry.is_some_and(|(_, mode)| is_folder_or_submodule(mode))
            || staged.as_ref().is_some_and(|entry| entry.mode == GITLINK_MODE);
        for parent in file.ancestors().skip(1).filter(|parent| !parent.as_os_str().is_empty()) {
            let tracked_file = index.get_path(parent, 0).is_some()
                || tree_entry(head, parent)?.is_some_and(|(_, mode)| !is_folder_or_submodule(mode));
            let occupied = metadata(&root.join(parent))?.is_some_and(|found| !found.is_dir());
            blocked = blocked || tracked_file || occupied;
        }
        if blocked {
            inseparable.insert(path.clone());
        }
        selected.push(Selected {
            path: path.clone(),
            head: head_entry,
            staged,
            on_disk: disk.is_some(),
        });
    }
    match inseparable.is_empty() {
        true => Ok(selected),
        false => Err(not_separable(&inseparable)),
    }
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
            } else if index.get_path(entry.relative(), 0).is_some() {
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

fn restore(repo_path: &str, changed: &[&Selected], keep_index: bool) -> Result<(), Error> {
    let repository = open_repository(repo_path)?;
    let root = repository.workdir().ok_or_else(|| detail(WORKTREE_MISSING))?;
    let mut index = repository.index().map_err(failed)?;
    if !keep_index {
        for entry in changed.iter().filter(|entry| entry.staged_differs() || entry.untracked()) {
            match entry.head {
                Some((id, mode)) => {
                    index.add(&index_entry(entry.path.clone(), id, mode)).map_err(failed)?
                }
                None if entry.staged.is_some() => {
                    index.remove_path(entry.relative()).map_err(failed)?
                }
                None => {}
            }
        }
        index.write().map_err(failed)?;
    }
    let mut kept = Vec::new();
    for entry in changed {
        if index.get_path(entry.relative(), 0).is_some() {
            kept.push(entry.relative());
        } else {
            remove(root, entry.relative())?;
        }
    }
    if kept.is_empty() {
        return Ok(());
    }
    let mut checkout = CheckoutBuilder::new();
    checkout.force().recreate_missing(true).disable_pathspec_match(true);
    for file in kept {
        checkout.path(file).map_err(failed)?;
    }
    let environment = GitEnvironmentPolicy::ScrubInherited;
    with_filters(&repository, environment, FilterUse::Checkout, &|| Ok(()), || {
        repository.checkout_index(Some(&mut index), Some(&mut checkout)).map_err(failed)
    })
}

fn remove(root: &Path, file: &Path) -> Result<(), Error> {
    let absolute = root.join(file);
    if metadata(&absolute)?.is_none() {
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

fn is_folder_or_submodule(mode: u32) -> bool {
    mode == GITLINK_MODE || mode == u32::from(git2::FileMode::Tree)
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
