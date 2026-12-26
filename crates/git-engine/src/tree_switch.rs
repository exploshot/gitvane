use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use git2::{
    ErrorCode, Index, IndexEntry, ObjectType, Oid, Repository, Tree, TreeWalkMode,
    build::CheckoutBuilder,
};
use shared_errors::{BranchIntegrationRejection, Error};

use crate::GitEnvironmentPolicy;
use crate::checkout_filters::{
    ignores_case, materialize_from, require_unfiltered_checkout, requires_filters,
};
use crate::discard::index_entry;
use crate::index_lock_retry::{IndexAttempt, SystemIndexLockWait, retry_index_lock};
use crate::open_change::{IndexLock, OpenChange};
pub(crate) use crate::promisor::object_lookup_error;
use crate::promisor::{attach, prepare_checkout};
use crate::ref_transaction::transaction;
use crate::repository::{git_err, open_repository_path};
use crate::status::SparsePatterns;
use crate::tree_merge::{ConflictStages, stage_conflicts};
use crate::worktree_update::{SetAside, with_occupants_removed};

const OPERATION: &str = "tree_switch";
const MAX_REPORTED_COLLISION_PATHS: usize = 50;
const NO_WORKDIR: &str = "repository has no working directory";
const RESET_REFLOG_PREFIX: &str = "reset: moving to ";
const DETACHED_HEAD_NAME: &str = "HEAD";
const UNBORN_HEAD_UNSUPPORTED: &str = "reset requires HEAD to resolve to a commit";
const INDEX_DIVERGED: &str = "index entry no longer matches either tree";
const SYMBOLIC_HEAD_UPDATE: &str = "expected a direct reference or an absent reference";
const STAGE_SHIFT: u16 = 12;
const INDEX_STAGE_MASK: u16 = 0x3000;
const INDEX_STAGES: [i32; 4] = [0, 1, 2, 3];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IgnoredFiles {
    Overwrite,
    Keep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResetKind {
    Soft,
    Mixed,
    Hard,
    Merge,
}

pub(crate) fn switch_tree(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    from: Option<Oid>,
    to: Oid,
    ignored: IgnoredFiles,
) -> Result<(), Error> {
    switch_tree_forcing(repo, policy, from, to, ignored, &[])
}

// A conflicted path outside the sparse cone is still written for the user.
// The stages go in with the files, so MERGE_HEAD never meets an index
// without them. NGG-4248 (review B M5).
pub(crate) fn switch_tree_forcing(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    from: Option<Oid>,
    to: Oid,
    ignored: IgnoredFiles,
    conflicts: &[ConflictStages],
) -> Result<(), Error> {
    attach(repo, policy)?;
    let to_tree = find_tree(repo, to)?;
    prepare_checkout(repo, policy, &to_tree)?;
    with_names_as_on_disk(repo, || {
        let change = OpenChange::begin(OPERATION)?;
        let skip_worktree_changed =
            write_switched_tree(repo, policy, from, &to_tree, ignored, conflicts)?;
        notify_index_changed(repo, policy, true, skip_worktree_changed)?;
        change.complete();
        Ok(())
    })
}

fn write_switched_tree(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    from: Option<Oid>,
    to_tree: &Tree<'_>,
    ignored: IgnoredFiles,
    conflicts: &[ConflictStages],
) -> Result<bool, Error> {
    let to = to_tree.id();
    crate::checkout::require_no_decomposed_names_replaced(
        repo,
        to_tree.as_object(),
        &to.to_string(),
    )?;
    let mut removable_occupants = BTreeSet::new();
    if let Some(from) = from {
        for leaf in crate::native_rebase::added_path_collisions(repo, from, &[to])? {
            removable_occupants.extend(scan_added_path_occupants(repo, to_tree, &leaf, ignored)?);
        }
    }
    let from_tree = from.map(|oid| find_tree(repo, oid)).transpose()?;
    let touched = tree_diff_paths(repo, from_tree.as_ref(), to_tree)?;
    require_valid_paths(repo, touched.iter())?;
    let sparse = SparsePatterns::read(repo, &index_of_present_files(repo)?)?;
    if requires_filters(repo, to_tree.as_object())?
        || governs_attributes_outside_cone(&sparse, &touched)
    {
        refuse_index_divergence(repo, from_tree.as_ref(), to_tree, &touched)?;
        refuse_ignored_collisions(repo, to_tree, &touched, ignored)?;
        // Deletion is update_worktree's job, after its own refusals and
        // under its lock; see F4(b) (NGG-4248).
        materialize_from(
            repo,
            from_tree.as_ref(),
            to_tree,
            policy,
            conflicts,
            &removable_occupants,
        )?;
        return Ok(false);
    }
    if touched.is_empty() && conflicts.is_empty() {
        return Ok(false);
    }
    let restore_files = |(included, _, aside): (Vec<Vec<u8>>, bool, SetAside)| {
        let restored = match from_tree.as_ref() {
            Some(from) => {
                run_safe_checkout(repo, Some(to_tree), from, &included, false, IgnoredFiles::Keep)
            }
            None => Ok(()),
        };
        match restored {
            Ok(()) => aside.put_back(),
            Err(error) => Err(crate::worktrees::with_rollback(error, aside.put_back())),
        }
    };
    let written = |index: &mut Index| {
        refuse_index_divergence(repo, from_tree.as_ref(), to_tree, &touched)?;
        index_of_present_files(repo)?;
        refuse_dirty_sparse_exclusions(repo, policy, &sparse, &touched)?;
        let tracked = tracked_paths(index, &touched);
        let mut force_included = conflicted_index_paths(index);
        force_included.extend(conflicts.iter().map(|conflict| conflict.path.clone()));
        let (included, excluded) = sparse_split(&sparse, to_tree, &touched, &force_included)?;
        let ((), aside) = with_occupants_removed(repo, &removable_occupants, || {
            run_safe_checkout(repo, from_tree.as_ref(), to_tree, &included, false, ignored)?;
            exclude_sparse_entries(repo, index, &excluded, &tracked)?;
            stage_conflicts(index, conflicts)
        })?;
        Ok((included, !excluded.is_empty(), aside))
    };
    with_restoring_locked_index(repo, written, restore_files).map(|(_, skipped, _)| skipped)
}

// Every occupant under the path the target tree turns into a file must be
// checked, not only the first one a directory listing happens to return;
// an ignored occupant never hides a real one behind it. Deletion is left to
// the caller, after the last refusal and under the lock. NGG-4248 (M M2, F4).
fn scan_added_path_occupants(
    repo: &Repository,
    to_tree: &Tree<'_>,
    leaf: &Path,
    ignored: IgnoredFiles,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let root = added_path_root(to_tree, leaf)?;
    let occupants = crate::discard::standing(repo, root.as_os_str().as_bytes())?;
    let index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    let mut blocking = Vec::new();
    let mut removable = BTreeSet::new();
    for occupant in occupants {
        let native = Path::new(OsStr::from_bytes(&occupant));
        // A tracked occupant is the ordinary checkout's own job to remove;
        // only an untracked one can be a genuine collision. NGG-4248 (M M2).
        if index.get_path(native, 0).is_some() {
            continue;
        }
        let is_ignored =
            repo.status_should_ignore(native).map_err(|error| git_err(OPERATION, error))?;
        if is_ignored && ignored == IgnoredFiles::Overwrite {
            removable.insert(occupant);
        } else {
            blocking.push(occupant);
        }
    }
    refuse_if_any(blocking)?;
    Ok(removable)
}

fn added_path_root(to_tree: &Tree<'_>, leaf: &Path) -> Result<PathBuf, Error> {
    let mut current = leaf.to_path_buf();
    loop {
        let is_file = optional_tree_entry(to_tree, &current)?
            .is_some_and(|entry| entry.kind() != Some(ObjectType::Tree));
        if is_file {
            return Ok(current);
        }
        let Some(parent) = current.parent().filter(|parent| !parent.as_os_str().is_empty()) else {
            return Ok(current);
        };
        current = parent.to_path_buf();
    }
}

// Files change only under the index lock, so a held lock leaves both the
// worktree and the index as they were. See NGG-4248.
fn with_locked_index<T>(
    repo: &Repository,
    run: impl FnMut(&mut Index) -> Result<T, Error>,
) -> Result<T, Error> {
    with_restoring_locked_index(repo, run, |_| Ok(()))
}

fn with_restoring_locked_index<T>(
    repo: &Repository,
    mut run: impl FnMut(&mut Index) -> Result<T, Error>,
    restore: impl Fn(T) -> Result<(), Error>,
) -> Result<T, Error> {
    let repo_path = workdir_path(repo)?;
    retry_index_lock(&repo_path, &mut SystemIndexLockWait, &|| Ok(()), || {
        let Some((mut index, lock)) = IndexLock::try_take(repo, OPERATION)? else {
            return Ok(IndexAttempt::Locked);
        };
        let value = run(&mut index)?;
        if let Err(error) = lock.commit() {
            let undone = index
                .read(true)
                .map_err(|error| git_err(OPERATION, error))
                .and_then(|()| restore(value));
            return Err(crate::worktrees::with_rollback(git_err(OPERATION, error), undone));
        }
        Ok(IndexAttempt::Complete(value))
    })
}

// libgit2's ignore_case index flag folds two exact names onto one entry and
// drops a side; git compares tracked names exactly. See NGG-4248 (B/D H5).
pub(crate) fn with_exact_names<T>(
    repo: &Repository,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    if !index.ignores_case() {
        return run();
    }
    let mut fold = |folded| {
        index
            .set_ignores_case(folded)
            .and_then(|()| index.read(true))
            .map_err(|error| git_err(OPERATION, error))
    };
    fold(false)?;
    let outcome = run();
    let restored = fold(true);
    let value = outcome?;
    restored?;
    Ok(value)
}

// On a disk that folds case, exact names would take an untracked Foo for a
// stranger to foo. Two tracked files prove the disk apart. See NGG-4248.
pub(crate) fn with_names_as_on_disk<T>(
    repo: &Repository,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    if disk_holds_names_apart(repo)? { with_exact_names(repo, run) } else { run() }
}

fn disk_holds_names_apart(repo: &Repository) -> Result<bool, Error> {
    let index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    let Some(workdir) = repo.workdir() else {
        return Ok(false);
    };
    if !index.ignores_case() {
        return Ok(false);
    }
    let mut names: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    for entry in index.iter() {
        let Some(other) = names.insert(entry.path.to_ascii_lowercase(), entry.path.clone()) else {
            continue;
        };
        if other == entry.path {
            continue;
        }
        let first = present(&workdir.join(OsStr::from_bytes(&other)))?;
        let second = present(&workdir.join(OsStr::from_bytes(&entry.path)))?;
        if let (Some(first), Some(second)) = (first, second)
            && file_identity(&first) != file_identity(&second)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn file_identity(metadata: &std::fs::Metadata) -> (u64, u64) {
    (metadata.dev(), metadata.ino())
}

// An index owned by the repository applies the .git, traversal and
// protectNTFS/protectHFS checks before any file changes. See NGG-4248.
pub(crate) fn require_valid_paths<'a>(
    repo: &Repository,
    paths: impl Iterator<Item = &'a Vec<u8>>,
) -> Result<(), Error> {
    let failed = |error| git_err(OPERATION, error);
    let owner = open_repository_path(repo.path())?;
    owner.set_config(&repo.config().map_err(failed)?).map_err(failed)?;
    let mut scratch = Index::new_ext(repo.object_format()).map_err(failed)?;
    owner.set_index(&mut scratch).map_err(failed)?;
    let placeholder = crate::validation::repository_zero_oid(repo).map_err(failed)?;
    let mode = u32::from(git2::FileMode::Commit);
    for path in paths {
        scratch.add(&index_entry(path.clone(), placeholder, mode)).map_err(failed)?;
    }
    Ok(())
}

pub(crate) fn reset_index_to(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    tree: Oid,
) -> Result<(), Error> {
    attach(repo, policy)?;
    let change = OpenChange::begin(OPERATION)?;
    let target_tree = find_tree(repo, tree)?;
    with_locked_index(repo, |index| {
        let changed = index_diff_paths(repo, &target_tree, index)?;
        require_valid_paths(repo, changed.iter())?;
        let sparse = SparsePatterns::read(repo, index)?;
        index.read_tree(&target_tree).map_err(|error| git_err(OPERATION, error))?;
        restore_sparse_flags(index, &sparse)?;
        index_of_present_files(repo).map(drop)
    })?;
    notify_index_changed(repo, policy, false, false)?;
    change.complete();
    Ok(())
}

pub(crate) fn reset_worktree_to(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    tree: Oid,
    assumed: AssumedUnchanged,
) -> Result<(), Error> {
    attach(repo, policy)?;
    let target_tree = find_tree(repo, tree)?;
    prepare_checkout(repo, policy, &target_tree)?;
    let change = OpenChange::begin(OPERATION)?;
    // A filtered write goes through the same checkout-filter session a
    // plain switch uses, LFS fetched before the index lock; see F1
    // (NGG-4248). Only the LFS fetch runs ahead of the lock: the touched
    // set itself depends on live index/workdir state and is recomputed
    // once the lock is held, same as the unfiltered path below.
    let mut fetches = if requires_filters(repo, target_tree.as_object())? {
        Some(crate::worktree_update::fetch_missing_lfs_objects(repo, policy, &[&target_tree])?)
    } else {
        None
    };
    let reset = |index: &mut Index| -> Result<bool, Error> {
        index_of_present_files(repo)?;
        let touched = hard_reset_touched_paths(repo, policy, &target_tree, index, assumed)?;
        if let Some(fetches) = fetches.take() {
            // A hard reset forces only a path that is, or was, conflicted;
            // every other touched path outside the cone stays unwritten,
            // the same as the unfiltered branch below. NGG-4248 (F1).
            let forced = conflicted_index_paths(index);
            return crate::worktree_update::force_write_paths(
                repo,
                policy,
                &target_tree,
                index,
                &touched,
                &forced,
                fetches,
            );
        }
        require_valid_paths(repo, touched.iter())?;
        let sparse = SparsePatterns::read(repo, index)?;
        let tracked = tracked_paths(index, &touched);
        let (included, excluded) = sparse_split(&sparse, &target_tree, &touched, &BTreeSet::new())?;
        run_forced_checkout(repo, &target_tree, &included)?;
        exclude_sparse_entries(repo, index, &excluded, &tracked)?;
        Ok(!excluded.is_empty())
    };
    let skip_worktree_changed = with_exact_names(repo, || with_locked_index(repo, reset))?;
    notify_index_changed(repo, policy, true, skip_worktree_changed)?;
    change.complete();
    Ok(())
}

pub(crate) fn reset_merge(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    tree: Oid,
) -> Result<(), Error> {
    reset_merge_over(repo, policy, tree, &BTreeSet::new())
}

pub(crate) fn reset_merge_over(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    tree: Oid,
    saved: &BTreeSet<Vec<u8>>,
) -> Result<(), Error> {
    attach(repo, policy)?;
    let target_tree = find_tree(repo, tree)?;
    prepare_checkout(repo, policy, &target_tree)?;
    let change = OpenChange::begin(OPERATION)?;
    let mut fetches = if requires_filters(repo, target_tree.as_object())? {
        Some(crate::worktree_update::fetch_missing_lfs_objects(repo, policy, &[&target_tree])?)
    } else {
        None
    };
    let skip_worktree_changed = with_exact_names(repo, || {
        with_locked_index(repo, |index| {
            write_merge_reset(repo, policy, index, &target_tree, fetches.take(), saved)
        })
    })?;
    notify_index_changed(repo, policy, true, skip_worktree_changed)?;
    // reset_to, the only caller, clears rerere once after every reset kind
    // completes; see NGG-4248 (review B new L4, rerere::clear ran twice).
    change.complete();
    Ok(())
}

fn write_merge_reset(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    index: &mut Index,
    target: &Tree<'_>,
    fetches: Option<crate::lfs_fetch::LfsFetches>,
    saved: &BTreeSet<Vec<u8>>,
) -> Result<bool, Error> {
    index_of_present_files(repo)?;
    let (conflicts, changed) = merge_touched_paths(target, index)?;
    let touched: BTreeSet<Vec<u8>> = conflicts.union(&changed).cloned().collect();
    require_valid_paths(repo, touched.iter())?;
    let checked = changed.difference(saved).cloned().collect();
    refuse_unstaged_edit_within(repo, policy, &checked)?;
    let forced = conflicts.union(saved).cloned().collect();
    let sparse = SparsePatterns::read(repo, index)?;
    let (included, excluded) = sparse_split(&sparse, target, &touched, &conflicts)?;
    // git's own `reset --merge` refuses an untracked file in the way of a
    // path it must write and overwrites an ignored one; see NGG-4248
    // (review D new L2), proof in exp-fixB2/reset_merge_untracked.
    refuse_untracked_collisions(repo, index, target, &included)?;
    if let Some(fetches) = fetches {
        // A merge abort forces only conflicts, same as sparse_split above;
        // an unconflicted path outside the cone stays unwritten. NGG-4248
        // (F1).
        return crate::worktree_update::force_write_paths(
            repo, policy, target, index, &touched, &forced, fetches,
        );
    }
    let tracked = tracked_paths(index, &touched);
    run_forced_checkout(repo, target, &included)?;
    for path in &touched {
        remove_every_stage(index, path)?;
    }
    for path in &included {
        if let Some(found) = optional_tree_entry(target, Path::new(OsStr::from_bytes(path)))? {
            let entry = index_entry(path.clone(), found.id(), found.filemode() as u32);
            index.add(&entry).map_err(|error| git_err(OPERATION, error))?;
        }
    }
    exclude_sparse_entries(repo, index, &excluded, &tracked)?;
    Ok(!excluded.is_empty())
}

pub(crate) fn remove_every_stage(index: &mut Index, path: &[u8]) -> Result<(), Error> {
    for stage in INDEX_STAGES {
        match index.remove(Path::new(OsStr::from_bytes(path)), stage) {
            Ok(()) => {}
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(OPERATION, error)),
        }
    }
    Ok(())
}

pub(crate) fn reset_to(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    kind: ResetKind,
    target: Oid,
    expression: &str,
    expected: Option<Oid>,
) -> Result<(), Error> {
    let change = OpenChange::begin(OPERATION)?;
    let head_ref_name = head_reference_name(repo)?;
    let old = resolve_old_tip(repo, &head_ref_name)?;
    if let Some(expected) = expected
        && expected != old
    {
        return Err(Error::RefOldValueMismatch {
            ref_name: head_ref_name,
            expected: expected.to_string(),
            actual: (!old.is_zero()).then(|| old.to_string()),
        });
    }
    match kind {
        ResetKind::Soft => {}
        ResetKind::Mixed => reset_index_to(repo, policy, target)?,
        ResetKind::Hard => {
            reset_worktree_to(repo, policy, target, AssumedUnchanged::Restore)?;
            reset_index_to(repo, policy, target)?;
        }
        ResetKind::Merge => reset_merge(repo, policy, target)?,
    }
    crate::operation_state::write_worktree_ref(
        repo,
        policy,
        crate::operation_state::WorktreeRef::OrigHead,
        old,
    )?;
    let message = format!("{RESET_REFLOG_PREFIX}{expression}");
    let expected = match expected {
        Some(oid) => oid,
        None => old,
    };
    move_head_reference(repo, policy, &head_ref_name, target, expected, &message)?;
    if let Err(error) = crate::tree_merge::rerere::clear(repo) {
        tracing::warn!(%error, "rerere reset cleanup failed");
    }
    change.complete();
    Ok(())
}

pub(crate) fn require_index_matches(repo: &Repository, tree: Oid) -> Result<(), Error> {
    let target_tree = find_tree(repo, tree)?;
    let index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    let diff = repo
        .diff_tree_to_index(Some(&target_tree), Some(&index), None)
        .map_err(|error| git_err(OPERATION, error))?;
    if diff.deltas().next().is_some() {
        return Err(Error::Validation { reason: INDEX_DIVERGED.to_owned() });
    }
    Ok(())
}

// A tree lookup error other than NotFound (a corrupt or unreadable object)
// must propagate, never collapse into "path absent"; see NGG-4248 (review
// B/D old L2).
pub(crate) fn optional_tree_entry(
    tree: &Tree<'_>,
    path: &Path,
) -> Result<Option<git2::TreeEntry<'static>>, Error> {
    match tree.get_path(path) {
        Ok(entry) => Ok(Some(entry)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn find_tree(repo: &Repository, oid: Oid) -> Result<Tree<'_>, Error> {
    match repo.find_object(oid, None).and_then(|object| object.peel_to_tree()) {
        Ok(tree) => Ok(tree),
        Err(error) => Err(object_lookup_error(repo, oid, OPERATION, error)?),
    }
}

pub(crate) fn workdir_path(repo: &Repository) -> Result<String, Error> {
    let workdir =
        repo.workdir().ok_or_else(|| Error::Validation { reason: NO_WORKDIR.to_owned() })?;
    workdir
        .to_str()
        .map(ToOwned::to_owned)
        .ok_or_else(|| Error::Validation { reason: NO_WORKDIR.to_owned() })
}

pub(crate) fn tree_diff_paths(
    repo: &Repository,
    from: Option<&Tree<'_>>,
    to: &Tree<'_>,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let diff =
        repo.diff_tree_to_tree(from, Some(to), None).map_err(|error| git_err(OPERATION, error))?;
    Ok(collect_delta_paths(&diff))
}

pub(crate) fn index_diff_paths(
    repo: &Repository,
    tree: &Tree<'_>,
    index: &Index,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let diff = repo
        .diff_tree_to_index(Some(tree), Some(index), None)
        .map_err(|error| git_err(OPERATION, error))?;
    Ok(collect_delta_paths(&diff))
}

fn collect_delta_paths(diff: &git2::Diff<'_>) -> BTreeSet<Vec<u8>> {
    let mut paths = BTreeSet::new();
    for delta in diff.deltas() {
        for file in [delta.old_file(), delta.new_file()] {
            if let Some(path) = file.path() {
                paths.insert(path.as_os_str().as_bytes().to_vec());
            }
        }
    }
    paths
}

type PathSet = BTreeSet<Vec<u8>>;

fn merge_touched_paths(target: &Tree<'_>, index: &Index) -> Result<(PathSet, PathSet), Error> {
    let mut conflicts = BTreeSet::new();
    let mut changed = BTreeSet::new();
    let mut present = BTreeSet::new();
    for entry in index.iter() {
        present.insert(entry.path.clone());
        let stage = (entry.flags & INDEX_STAGE_MASK) >> STAGE_SHIFT;
        if stage != 0 {
            conflicts.insert(entry.path.clone());
            continue;
        }
        match optional_tree_entry(target, Path::new(OsStr::from_bytes(&entry.path)))? {
            Some(found) if found.id() == entry.id && found.filemode() as u32 == entry.mode => {}
            _ => {
                changed.insert(entry.path.clone());
            }
        }
    }
    target
        .walk(TreeWalkMode::PreOrder, |root, entry| {
            if entry.kind() == Some(ObjectType::Tree) {
                return 0;
            }
            let mut full = root.as_bytes().to_vec();
            full.extend_from_slice(entry.name_bytes());
            if !present.contains(&full) {
                changed.insert(full);
            }
            0
        })
        .map_err(|error| git_err(OPERATION, error))?;
    Ok((conflicts, changed))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AssumedUnchanged {
    Keep,
    Restore,
}

fn hard_reset_touched_paths(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    target: &Tree<'_>,
    index: &Index,
    assumed: AssumedUnchanged,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let mut touched = index_diff_paths(repo, target, index)?;
    let mut options = git2::DiffOptions::new();
    options.update_index(false);
    // A workdir diff runs inside a clean-filter session so a touched LFS
    // file compares its pointer, not its smudged content, same as
    // discard::changed_from already does. See F10 (NGG-4248).
    let dirty = crate::external_filter::comparing_edits(repo, environment, || {
        repo.diff_index_to_workdir(Some(index), Some(&mut options))
            .map_err(|error| git_err(OPERATION, error))
    })?;
    touched.extend(collect_delta_paths(&dirty));
    touched.extend(crate::reset::resized_paths(repo, index)?);
    for entry in index.iter() {
        if (entry.flags & INDEX_STAGE_MASK) != 0 {
            touched.insert(entry.path.clone());
        }
    }
    keep_hidden_edits(repo, target, index, assumed, &mut touched)?;
    Ok(touched)
}

fn keep_hidden_edits(
    repo: &Repository,
    target: &Tree<'_>,
    index: &Index,
    assumed: AssumedUnchanged,
    touched: &mut BTreeSet<Vec<u8>>,
) -> Result<(), Error> {
    let changed = index_diff_paths(repo, target, index)?;
    let mut blocking = Vec::new();
    for path in crate::discard::marked_changes(repo, index)? {
        let skipped = index
            .get_path(Path::new(OsStr::from_bytes(&path)), 0)
            .is_some_and(|entry| entry.flags_extended & SKIP_WORKTREE_FLAG != 0);
        if changed.contains(&path) {
            blocking.push(path);
        } else if skipped || assumed == AssumedUnchanged::Keep {
            touched.remove(&path);
        } else {
            touched.insert(path);
        }
    }
    refuse_if_any(blocking)
}

fn refuse_unstaged_edit_within(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    touched: &BTreeSet<Vec<u8>>,
) -> Result<(), Error> {
    if touched.is_empty() {
        return Ok(());
    }
    let index = index_of_present_files(repo)?;
    let mut options = git2::DiffOptions::new();
    options.update_index(false).disable_pathspec_match(true);
    for path in touched {
        options.pathspec(path.as_slice()).map_err(|error| git_err(OPERATION, error))?;
    }
    // See F10 (NGG-4248): without a clean-filter session a touched LFS
    // file's smudged content never matches the index's pointer oid, a
    // false "unstaged changes" refusal libgit2's own diff cannot avoid.
    let dirty = crate::external_filter::comparing_edits(repo, environment, || {
        let diff = repo
            .diff_index_to_workdir(Some(&index), Some(&mut options))
            .map_err(|error| git_err(OPERATION, error))?;
        Ok(collect_delta_paths(&diff))
    })?;
    let matching: Vec<Vec<u8>> =
        touched.iter().filter(|path| dirty.contains(path.as_slice())).cloned().collect();
    refuse_if_any(matching)
}

fn refuse_untracked_collisions(
    repo: &Repository,
    index: &Index,
    target: &Tree<'_>,
    included: &[Vec<u8>],
) -> Result<(), Error> {
    let Some(workdir) = repo.workdir() else {
        return Ok(());
    };
    let tracked: BTreeSet<Vec<u8>> = index.iter().map(|entry| entry.path).collect();
    // On a disk that folds case, lstat finds a tracked file under its old
    // name too; that is no untracked file. See NGG-4248.
    let mut tracked_files = BTreeSet::new();
    for path in included.iter().filter(|path| tracked.contains(*path)) {
        if let Some(metadata) = present(&workdir.join(OsStr::from_bytes(path)))? {
            tracked_files.insert((path.to_ascii_lowercase(), file_identity(&metadata)));
        }
    }
    let mut offenders = Vec::new();
    for path in included {
        if tracked.contains(path) {
            continue;
        }
        if optional_tree_entry(target, Path::new(OsStr::from_bytes(path)))?.is_none() {
            continue;
        }
        let on_disk = workdir.join(OsStr::from_bytes(path));
        let collides = matches!(
            present(&on_disk)?,
            Some(metadata) if (metadata.is_file() || metadata.is_symlink())
                && !tracked_files.contains(&(path.to_ascii_lowercase(), file_identity(&metadata)))
        );
        let ignored = || repo.status_should_ignore(Path::new(OsStr::from_bytes(path)));
        if collides && !ignored().map_err(|error| git_err(OPERATION, error))? {
            offenders.push(path.clone());
        }
    }
    refuse_if_any(offenders)
}

fn refuse_index_divergence(
    repo: &Repository,
    from: Option<&Tree<'_>>,
    to: &Tree<'_>,
    touched: &BTreeSet<Vec<u8>>,
) -> Result<(), Error> {
    if touched.is_empty() {
        return Ok(());
    }
    let index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    let mut offenders = Vec::new();
    for path in touched {
        let native = Path::new(OsStr::from_bytes(path));
        let Some(current_entry) = index.get_path(native, 0) else {
            continue;
        };
        if &current_entry.path != path {
            continue;
        }
        let from_entry = match from {
            Some(tree) => optional_tree_entry(tree, native)?,
            None => None,
        };
        let matches_from = from_entry.is_some_and(|entry| {
            entry.id() == current_entry.id && entry.filemode() as u32 == current_entry.mode
        });
        let matches_to = optional_tree_entry(to, native)?.is_some_and(|entry| {
            entry.id() == current_entry.id && entry.filemode() as u32 == current_entry.mode
        });
        if !matches_from && !matches_to {
            offenders.push(path.clone());
        }
    }
    refuse_if_any(offenders)
}

fn refuse_ignored_collisions(
    repo: &Repository,
    to: &Tree<'_>,
    touched: &BTreeSet<Vec<u8>>,
    ignored: IgnoredFiles,
) -> Result<(), Error> {
    if ignored == IgnoredFiles::Overwrite || touched.is_empty() {
        return Ok(());
    }
    let Some(workdir) = repo.workdir() else {
        return Ok(());
    };
    let mut options = git2::StatusOptions::new();
    options
        .include_ignored(true)
        .include_untracked(false)
        .recurse_ignored_dirs(true)
        .no_refresh(true)
        .disable_pathspec_match(true);
    for path in touched {
        options.pathspec(path.as_slice()).map_err(|error| git_err(OPERATION, error))?;
    }
    let statuses = repo.statuses(Some(&mut options)).map_err(|error| git_err(OPERATION, error))?;
    let mut offenders = Vec::new();
    for entry in statuses.iter() {
        if !entry.status().contains(git2::Status::IGNORED) {
            continue;
        }
        let path = entry.path_bytes();
        let native = Path::new(OsStr::from_bytes(path));
        if optional_tree_entry(to, native)?.is_some()
            && present(&workdir.join(OsStr::from_bytes(path)))?.is_some()
        {
            offenders.push(path.to_vec());
        }
    }
    refuse_if_any(offenders)
}

fn refuse_if_any(paths: Vec<Vec<u8>>) -> Result<(), Error> {
    if paths.is_empty() {
        return Ok(());
    }
    let omitted = paths.len().saturating_sub(MAX_REPORTED_COLLISION_PATHS);
    let paths = paths
        .into_iter()
        .take(MAX_REPORTED_COLLISION_PATHS)
        .map(|path| String::from_utf8_lossy(&path).into_owned())
        .collect();
    Err(Error::BranchIntegration {
        reason: BranchIntegrationRejection::DirtyTarget { paths, omitted },
    })
}

pub(crate) fn run_safe_checkout(
    repo: &Repository,
    baseline: Option<&Tree<'_>>,
    target: &Tree<'_>,
    paths: &[Vec<u8>],
    write_index: bool,
    ignored: IgnoredFiles,
) -> Result<(), Error> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut conflicting = Vec::new();
    let mut checkout = CheckoutBuilder::new();
    checkout.safe().write_index(write_index).disable_pathspec_match(true);
    checkout.overwrite_ignored(ignored == IgnoredFiles::Overwrite);
    checkout.notify_on(git2::CheckoutNotificationType::CONFLICT);
    if let Some(baseline) = baseline {
        checkout.baseline(baseline);
    }
    for path in paths {
        checkout.path(path.as_slice()).map_err(|error| git_err(OPERATION, error))?;
    }
    checkout.notify(|_, path, _, _, _| {
        if let Some(path) = path {
            conflicting.push(path.as_os_str().as_bytes().to_vec());
        }
        true
    });
    let restorable = match baseline {
        Some(baseline) => restorable_paths(repo, baseline, paths)?,
        None => Vec::new(),
    };
    let mut writing = false;
    checkout.progress(|_, _, total| writing |= total > 0);
    let result = require_unfiltered_checkout(repo, Some(target.as_object()), None, &checkout)?
        .checkout_tree(target.as_object(), Some(&mut checkout));
    drop(checkout);
    match result {
        Ok(()) => Ok(()),
        Err(_) if !conflicting.is_empty() => refuse_if_any(conflicting),
        Err(error) => {
            let put_back = match baseline {
                Some(baseline) if writing && !restorable.is_empty() => {
                    put_back_paths(repo, baseline, target, &restorable)
                }
                _ => Ok(()),
            };
            Err(crate::worktrees::with_rollback(git_err(OPERATION, error), put_back))
        }
    }
}

// A file that is there but not in the baseline may be an ignored one of the
// person. NGG-4426.
fn restorable_paths(
    repo: &Repository,
    baseline: &Tree<'_>,
    paths: &[Vec<u8>],
) -> Result<Vec<Vec<u8>>, Error> {
    let root = workdir_path(repo)?;
    let mut restorable = Vec::new();
    for path in paths {
        let native = Path::new(OsStr::from_bytes(path));
        if optional_tree_entry(baseline, native)?.is_some()
            || present(&Path::new(&root).join(native))?.is_none()
        {
            restorable.push(path.clone());
        }
    }
    Ok(restorable)
}

fn put_back_paths(
    repo: &Repository,
    baseline: &Tree<'_>,
    written: &Tree<'_>,
    paths: &[Vec<u8>],
) -> Result<(), Error> {
    let mut checkout = CheckoutBuilder::new();
    checkout.force().write_index(false).disable_pathspec_match(true).baseline(written);
    for path in paths {
        checkout.path(path.as_slice()).map_err(|error| git_err(OPERATION, error))?;
    }
    require_unfiltered_checkout(repo, Some(baseline.as_object()), None, &checkout)?
        .checkout_tree(baseline.as_object(), Some(&mut checkout))
        .map_err(|error| git_err(OPERATION, error))
}

// Runs with exact names. On a disk that folds case, removing the old name
// can take the new one with it, so what is gone is written again. Two
// tracked names that differ only in case stay apart. NGG-4248 (B/D H5).
fn run_forced_checkout(
    repo: &Repository,
    target: &Tree<'_>,
    paths: &[Vec<u8>],
) -> Result<(), Error> {
    checkout_tree_paths(repo, target, paths)?;
    let Some(workdir) = repo.workdir() else {
        return Ok(());
    };
    if !ignores_case(repo)? {
        return Ok(());
    }
    let mut lost = Vec::new();
    for path in paths {
        if optional_tree_entry(target, Path::new(OsStr::from_bytes(path)))?
            .is_some_and(|entry| entry.kind() != Some(ObjectType::Tree))
            && present(&workdir.join(OsStr::from_bytes(path)))?.is_none()
        {
            lost.push(path.clone());
        }
    }
    checkout_tree_paths(repo, target, &lost)
}

fn checkout_tree_paths(
    repo: &Repository,
    target: &Tree<'_>,
    paths: &[Vec<u8>],
) -> Result<(), Error> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut checkout = CheckoutBuilder::new();
    checkout.force().write_index(false).disable_pathspec_match(true);
    for path in paths {
        checkout.path(path.as_slice()).map_err(|error| git_err(OPERATION, error))?;
    }
    let result = require_unfiltered_checkout(repo, Some(target.as_object()), None, &checkout)?
        .checkout_tree(target.as_object(), Some(&mut checkout));
    drop(checkout);
    result.map_err(|error| git_err(OPERATION, error))
}

pub(crate) type SparseEntry = (Vec<u8>, Oid, u32);
pub(crate) type SparseSplit = (Vec<Vec<u8>>, Vec<SparseEntry>);

pub(crate) fn sparse_split(
    sparse: &SparsePatterns,
    target: &Tree<'_>,
    touched: &BTreeSet<Vec<u8>>,
    force_included: &BTreeSet<Vec<u8>>,
) -> Result<SparseSplit, Error> {
    if !sparse.is_configured() {
        return Ok((touched.iter().cloned().collect(), Vec::new()));
    }
    let mut included = Vec::new();
    let mut excluded = Vec::new();
    for path in touched {
        match target.get_path(Path::new(OsStr::from_bytes(path))) {
            Ok(found) if found.kind() != Some(ObjectType::Tree) => {
                if sparse.contains(path) || force_included.contains(path) {
                    included.push(path.clone());
                } else {
                    excluded.push((path.clone(), found.id(), found.filemode() as u32));
                }
            }
            // A file/symlink becoming a directory must still reach checkout
            // to clear the stale entry, or it blocks the new directory's
            // own paths. NGG-4248 (review B/D Low2).
            Ok(_) => included.push(path.clone()),
            Err(error) if error.code() == ErrorCode::NotFound => included.push(path.clone()),
            Err(error) => return Err(git_err(OPERATION, error)),
        }
    }
    Ok((included, excluded))
}

pub(crate) fn governs_attributes_outside_cone(
    sparse: &SparsePatterns,
    touched: &BTreeSet<Vec<u8>>,
) -> bool {
    sparse.is_configured()
        && touched.iter().any(|path| is_attributes_path(path) && !sparse.contains(path))
}

fn is_attributes_path(path: &[u8]) -> bool {
    path == b".gitattributes" || path.ends_with(b"/.gitattributes")
}

pub(crate) fn conflicted_index_paths(index: &Index) -> BTreeSet<Vec<u8>> {
    index
        .iter()
        .filter(|entry| entry.flags & INDEX_STAGE_MASK != 0)
        .map(|entry| entry.path)
        .collect()
}

pub(crate) fn apply_sparse_entries(
    repo: &Repository,
    excluded: &[SparseEntry],
) -> Result<bool, Error> {
    if excluded.is_empty() {
        return Ok(false);
    }
    require_valid_paths(repo, excluded.iter().map(|(path, _, _)| path))?;
    let paths = excluded.iter().map(|(path, _, _)| path.clone()).collect();
    with_locked_index(repo, |index| {
        let tracked = tracked_paths(index, &paths);
        exclude_sparse_entries(repo, index, excluded, &tracked)
    })?;
    Ok(true)
}

fn tracked_paths(index: &Index, paths: &BTreeSet<Vec<u8>>) -> BTreeSet<Vec<u8>> {
    index.iter().map(|entry| entry.path).filter(|path| paths.contains(path)).collect()
}

fn exclude_sparse_entries(
    repo: &Repository,
    index: &mut Index,
    excluded: &[SparseEntry],
    tracked: &BTreeSet<Vec<u8>>,
) -> Result<(), Error> {
    let repo_path = workdir_path(repo)?;
    let workdir = Path::new(&repo_path);
    for (path, id, mode) in excluded {
        let native = Path::new(OsStr::from_bytes(path));
        let on_disk = workdir.join(native);
        if tracked.contains(path)
            && !is_below_symlink(workdir, native)?
            && present(&on_disk)?.is_some_and(|metadata| !metadata.is_dir())
        {
            match std::fs::remove_file(&on_disk) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(Error::Repo {
                        operation: OPERATION,
                        path: Some(on_disk),
                        detail: error.to_string(),
                    });
                }
            }
        }
        let mut entry = index_entry(path.clone(), *id, *mode);
        entry.flags_extended |= SKIP_WORKTREE_FLAG;
        index.add(&entry).map_err(|error| git_err(OPERATION, error))?;
    }
    Ok(())
}

pub(crate) fn write_outside_cone(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    from: Oid,
    to: Oid,
) -> Result<(), Error> {
    let (from_tree, target) = (find_tree(repo, from)?, find_tree(repo, to)?);
    let mut fetches = if requires_filters(repo, target.as_object())? {
        Some(crate::worktree_update::fetch_missing_lfs_objects(repo, policy, &[&target])?)
    } else {
        None
    };
    with_locked_index(repo, |index| {
        let sparse = SparsePatterns::read(repo, index)?;
        let touched = tree_diff_paths(repo, Some(&from_tree), &target)?;
        let (_, excluded) = sparse_split(&sparse, &target, &touched, &BTreeSet::new())?;
        let workdir = workdir_path(repo)?;
        let mut paths = BTreeSet::new();
        let mut occupied = Vec::new();
        for (path, _, _) in excluded {
            match present(&Path::new(&workdir).join(OsStr::from_bytes(&path)))? {
                Some(_) => occupied.push(path),
                None => {
                    paths.insert(path);
                }
            }
        }
        refuse_if_any(occupied)?;
        if let Some(fetches) = fetches.take() {
            // Every absent outside-cone path here is being materialized on
            // purpose (an autostashed edit outside the cone); unlike reset,
            // none of it stays unwritten. NGG-4248 (F1).
            crate::worktree_update::force_write_paths(
                repo, policy, &target, index, &paths, &paths, fetches,
            )?;
            return Ok(());
        }
        run_forced_checkout(repo, &target, &paths.into_iter().collect::<Vec<_>>())
    })
}

pub(crate) fn is_below_symlink(workdir: &Path, relative: &Path) -> Result<bool, Error> {
    for parent in relative.ancestors().skip(1).filter(|parent| !parent.as_os_str().is_empty()) {
        if present(&workdir.join(parent))?.is_some_and(|metadata| metadata.is_symlink()) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn refuse_dirty_sparse_exclusions(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    sparse: &SparsePatterns,
    touched: &BTreeSet<Vec<u8>>,
) -> Result<(), Error> {
    if !sparse.is_configured() {
        return Ok(());
    }
    let index = index_of_present_files(repo)?;
    let repo_path = workdir_path(repo)?;
    let mut offenders = Vec::new();
    let mut tracked = BTreeSet::new();
    for path in touched.iter().filter(|path| !sparse.contains(path)) {
        let native = Path::new(OsStr::from_bytes(path));
        let Some(metadata) = present(&Path::new(&repo_path).join(native))? else {
            continue;
        };
        match index.get_path(native, 0) {
            Some(entry) if entry.mode == u32::from(git2::FileMode::Commit) => {}
            Some(_) if !metadata.is_dir() => {
                tracked.insert(path.clone());
            }
            Some(_) | None => offenders.push(path.clone()),
        }
    }
    refuse_if_any(offenders)?;
    refuse_unstaged_edit_within(repo, environment, &tracked)
}

const SKIP_WORKTREE_FLAG: u16 = 0x4000;

// libgit2 calls every SKIP_WORKTREE entry unmodified, git only an absent
// one of a sparse checkout: it drops the mark in memory. See NGG-4248.
pub(crate) fn index_of_present_files(repo: &Repository) -> Result<Index, Error> {
    let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    let marked: Vec<IndexEntry> =
        index.iter().filter(|entry| entry.flags_extended & SKIP_WORKTREE_FLAG != 0).collect();
    if marked.is_empty() || !SparsePatterns::read(repo, &index)?.is_configured() {
        return Ok(index);
    }
    let repo_path = workdir_path(repo)?;
    let workdir = Path::new(&repo_path);
    for mut entry in marked {
        let relative = Path::new(OsStr::from_bytes(&entry.path));
        let present = present(&workdir.join(relative))?.is_some();
        // A path reached only through an untracked symlink outside the cone
        // is not present for sparse purposes; git keeps its skip-worktree
        // mark and never follows the symlink. See NGG-4248 (F1 review).
        if present && !is_below_symlink(workdir, relative)? {
            entry.flags_extended &= !SKIP_WORKTREE_FLAG;
            index.add(&entry).map_err(|error| git_err(OPERATION, error))?;
        }
    }
    Ok(index)
}

fn present(path: &Path) -> Result<Option<std::fs::Metadata>, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(Error::Repo {
            operation: OPERATION,
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        }),
    }
}

pub(crate) fn restore_sparse_flags(
    index: &mut Index,
    sparse: &SparsePatterns,
) -> Result<(), Error> {
    let entries: Vec<_> = index.iter().collect();
    for mut entry in entries {
        let skip = !sparse.contains(&entry.path);
        if skip == (entry.flags_extended & SKIP_WORKTREE_FLAG != 0) {
            continue;
        }
        if skip {
            entry.flags_extended |= SKIP_WORKTREE_FLAG;
        } else {
            entry.flags_extended &= !SKIP_WORKTREE_FLAG;
        }
        index.add(&entry).map_err(|error| git_err(OPERATION, error))?;
    }
    Ok(())
}

fn head_reference_name(repo: &Repository) -> Result<String, Error> {
    match repo.head() {
        Ok(head) => head.name().map(ToOwned::to_owned).map_err(|error| git_err(OPERATION, error)),
        Err(error) if matches!(error.code(), ErrorCode::UnbornBranch) => {
            match repo.find_reference(DETACHED_HEAD_NAME) {
                Ok(reference) => reference
                    .symbolic_target()
                    .map_err(|error| git_err(OPERATION, error))?
                    .map(ToOwned::to_owned)
                    .ok_or_else(|| Error::Validation {
                        reason: UNBORN_HEAD_UNSUPPORTED.to_owned(),
                    }),
                Err(error) => Err(git_err(OPERATION, error)),
            }
        }
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn resolve_old_tip(repo: &Repository, reference_name: &str) -> Result<Oid, Error> {
    match repo.refname_to_id(reference_name) {
        Ok(oid) => Ok(oid),
        Err(error) if matches!(error.code(), ErrorCode::NotFound | ErrorCode::UnbornBranch) => {
            crate::validation::repository_zero_oid(repo).map_err(|error| git_err(OPERATION, error))
        }
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn move_head_reference(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    name: &str,
    target: Oid,
    expected: Oid,
    message: &str,
) -> Result<(), Error> {
    let signature = crate::operation_state::reflog_identity(repo, policy)?;
    let mut update = transaction(repo, policy, OPERATION)?;
    update.lock_ref(name)?;
    let current = match repo.find_reference(name) {
        Ok(reference) if reference.kind() == Some(git2::ReferenceType::Direct) => {
            reference.target()
        }
        Ok(_) => return Err(Error::Validation { reason: SYMBOLIC_HEAD_UPDATE.to_owned() }),
        Err(error) if error.code() == ErrorCode::NotFound => None,
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    if current != (!expected.is_zero()).then_some(expected) {
        return Err(Error::RefOldValueMismatch {
            ref_name: name.to_owned(),
            expected: expected.to_string(),
            actual: current.map(|oid| oid.to_string()),
        });
    }
    if current == Some(target) {
        // Real git logs a same-value reset only under "HEAD" itself, never
        // under the branch ref it resolves to; see NGG-4248.
        let head_name = if name == DETACHED_HEAD_NAME {
            name
        } else {
            update.lock_ref(DETACHED_HEAD_NAME)?;
            DETACHED_HEAD_NAME
        };
        let mut log = repo.reflog(head_name).map_err(|error| git_err(OPERATION, error))?;
        log.append(target, &signature, Some(message)).map_err(|error| git_err(OPERATION, error))?;
        update.set_reflog(head_name, log)?;
    }
    update.set_target(name, target, Some(&signature), message)?;
    update.finish()
}

pub(crate) fn notify_index_changed(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    worktree_updated: bool,
    skip_worktree_changed: bool,
) -> Result<(), Error> {
    let call = crate::programs::hooks::HookCall {
        name: crate::programs::hooks::HookName::PostIndexChange,
        arguments: vec![bool_argument(worktree_updated), bool_argument(skip_worktree_changed)],
        input: None,
        environment: Vec::new(),
    };
    crate::programs::hooks::run_hook(repo, policy, call, None)?;
    Ok(())
}

fn bool_argument(value: bool) -> std::ffi::OsString {
    std::ffi::OsString::from(if value { "1" } else { "0" })
}
