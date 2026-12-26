use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{
    ErrorCode, Index, IndexEntry, ObjectType, Oid, Repository, Tree, TreeWalkMode,
    build::CheckoutBuilder,
};
use shared_errors::{BranchIntegrationRejection, Error};

use crate::GitEnvironmentPolicy;
use crate::checkout_filters::{materialize_from, require_unfiltered_checkout, requires_filters};
use crate::discard::index_entry;
use crate::index_lock_retry::{IndexAttempt, SystemIndexLockWait, retry_index_lock};
use crate::open_change::OpenChange;
pub(crate) use crate::promisor::object_lookup_error;
use crate::promisor::{attach, prepare_checkout};
use crate::ref_transaction::transaction;
use crate::repository::git_err;
use crate::status::SparsePatterns;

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
    switch_tree_forcing(repo, policy, from, to, ignored, &BTreeSet::new())
}

// A merge's conflicted paths are not yet staged here, so the sparse split
// needs them passed in or one outside the cone goes skip-worktree and is
// never written for the user. NGG-4248 (review B M5).
pub(crate) fn switch_tree_forcing(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    from: Option<Oid>,
    to: Oid,
    ignored: IgnoredFiles,
    extra_forced: &BTreeSet<Vec<u8>>,
) -> Result<(), Error> {
    attach(repo, policy)?;
    let to_tree = find_tree(repo, to)?;
    prepare_checkout(repo, policy, &to_tree)?;
    let change = OpenChange::begin(OPERATION)?;
    crate::checkout::require_no_decomposed_names_replaced(
        repo,
        to_tree.as_object(),
        &to.to_string(),
    )?;
    if let Some(from) = from
        && let Some(path) = crate::native_rebase::added_path_collision(repo, from, &[to])?
    {
        // git overwrites an ignored occupant of an added path the same as
        // any other ignored file; only a non-ignored one blocks. NGG-4248.
        let ignored_occupant = ignored == IgnoredFiles::Overwrite
            && repo.status_should_ignore(&path).map_err(|error| git_err(OPERATION, error))?;
        if !ignored_occupant {
            refuse_if_any(vec![path.as_os_str().as_bytes().to_vec()])?;
        }
    }
    let from_tree = from.map(|oid| find_tree(repo, oid)).transpose()?;
    let touched = tree_diff_paths(repo, from_tree.as_ref(), &to_tree)?;
    refuse_index_divergence(repo, from_tree.as_ref(), &to_tree, &touched)?;
    let index = index_of_present_files(repo)?;
    let sparse = SparsePatterns::read(repo, &index)?;
    if requires_filters(repo, to_tree.as_object())?
        || governs_attributes_outside_cone(&sparse, &touched)
    {
        refuse_ignored_collisions(repo, &to_tree, &touched, ignored)?;
        materialize_from(repo, from_tree.as_ref(), &to_tree, policy)?;
        notify_index_changed(repo, policy, true, false)?;
        change.complete();
        return Ok(());
    }
    refuse_dirty_sparse_exclusions(repo, &sparse, &touched)?;
    let mut force_included = conflicted_index_paths(&index);
    force_included.extend(extra_forced.iter().cloned());
    let (included, excluded) = sparse_split(&sparse, &to_tree, &touched, &force_included)?;
    run_safe_checkout(repo, from_tree.as_ref(), &to_tree, &included, true, ignored)?;
    let skip_worktree_changed = apply_sparse_entries(repo, &excluded)?;
    notify_index_changed(repo, policy, true, skip_worktree_changed)?;
    change.complete();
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
    let repo_path = workdir_path(repo)?;
    retry_index_lock(&repo_path, &mut SystemIndexLockWait, &|| Ok(()), || {
        let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
        index.read(true).map_err(|error| git_err(OPERATION, error))?;
        let sparse = SparsePatterns::read(repo, &index)?;
        index.read_tree(&target_tree).map_err(|error| git_err(OPERATION, error))?;
        restore_sparse_flags(&mut index, &sparse)?;
        match index.write() {
            Ok(()) => Ok(IndexAttempt::Complete(())),
            Err(error) if error.code() == ErrorCode::Locked => Ok(IndexAttempt::Locked),
            Err(error) => Err(git_err(OPERATION, error)),
        }
    })?;
    notify_index_changed(repo, policy, false, false)?;
    change.complete();
    Ok(())
}

pub(crate) fn reset_worktree_to(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    tree: Oid,
) -> Result<(), Error> {
    attach(repo, policy)?;
    let target_tree = find_tree(repo, tree)?;
    prepare_checkout(repo, policy, &target_tree)?;
    let change = OpenChange::begin(OPERATION)?;
    let index = index_of_present_files(repo)?;
    let touched = hard_reset_touched_paths(repo, &target_tree, &index)?;
    let sparse = SparsePatterns::read(repo, &index)?;
    let (included, excluded) = sparse_split(&sparse, &target_tree, &touched, &BTreeSet::new())?;
    run_forced_checkout(repo, &target_tree, &included)?;
    let skip_worktree_changed = apply_sparse_entries(repo, &excluded)?;
    notify_index_changed(repo, policy, true, skip_worktree_changed)?;
    change.complete();
    Ok(())
}

pub(crate) fn reset_merge(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    tree: Oid,
) -> Result<(), Error> {
    attach(repo, policy)?;
    let target_tree = find_tree(repo, tree)?;
    prepare_checkout(repo, policy, &target_tree)?;
    let change = OpenChange::begin(OPERATION)?;
    let mut index = index_of_present_files(repo)?;
    // Same ignore_case fold as apply_merge_conflicts, hit here on abort's
    // own read and rewrite of the conflict stages; see NGG-4248.
    index.set_ignores_case(false).map_err(|error| git_err(OPERATION, error))?;
    let (conflicts, changed) = merge_touched_paths(&target_tree, &index)?;
    refuse_unstaged_edit_within(repo, &changed)?;
    let touched_set: BTreeSet<Vec<u8>> = conflicts.union(&changed).cloned().collect();
    let touched: Vec<Vec<u8>> = touched_set.iter().cloned().collect();
    let sparse = SparsePatterns::read(repo, &index)?;
    let (included, excluded) = sparse_split(&sparse, &target_tree, &touched_set, &conflicts)?;
    // git's own `reset --merge` refuses an untracked file in the way of a
    // path it must write, the same as a checkout; see NGG-4248 (review D
    // new L2), proof in exp-fixB2/reset_merge_untracked.
    refuse_untracked_collisions(repo, &index, &target_tree, &included)?;
    run_forced_checkout(repo, &target_tree, &included)?;
    let repo_path = workdir_path(repo)?;
    retry_index_lock(&repo_path, &mut SystemIndexLockWait, &|| Ok(()), || {
        let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
        index.read(true).map_err(|error| git_err(OPERATION, error))?;
        for path in &touched {
            let native = Path::new(OsStr::from_bytes(path));
            for stage in 0..=3 {
                match index.remove(native, stage) {
                    Ok(()) => {}
                    Err(error) if error.code() == ErrorCode::NotFound => {}
                    Err(error) => return Err(git_err(OPERATION, error)),
                }
            }
        }
        for path in &included {
            match target_tree.get_path(Path::new(OsStr::from_bytes(path))) {
                Ok(found) => {
                    let entry = index_entry(path.clone(), found.id(), found.filemode() as u32);
                    index.add(&entry).map_err(|error| git_err(OPERATION, error))?;
                }
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(git_err(OPERATION, error)),
            }
        }
        match index.write() {
            Ok(()) => Ok(IndexAttempt::Complete(())),
            Err(error) if error.code() == ErrorCode::Locked => Ok(IndexAttempt::Locked),
            Err(error) => Err(git_err(OPERATION, error)),
        }
    })?;
    apply_sparse_entries(repo, &excluded)?;
    notify_index_changed(repo, policy, true, !excluded.is_empty())?;
    // reset_to, the only caller, clears rerere once after every reset kind
    // completes; see NGG-4248 (review B new L4, rerere::clear ran twice).
    change.complete();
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
            reset_worktree_to(repo, policy, target)?;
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
fn optional_tree_entry(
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

fn tree_diff_paths(
    repo: &Repository,
    from: Option<&Tree<'_>>,
    to: &Tree<'_>,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let diff =
        repo.diff_tree_to_tree(from, Some(to), None).map_err(|error| git_err(OPERATION, error))?;
    Ok(collect_delta_paths(&diff))
}

fn index_diff_paths(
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

fn hard_reset_touched_paths(
    repo: &Repository,
    target: &Tree<'_>,
    index: &Index,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let mut touched = index_diff_paths(repo, target, index)?;
    let mut options = git2::DiffOptions::new();
    options.update_index(false);
    let dirty = repo
        .diff_index_to_workdir(Some(index), Some(&mut options))
        .map_err(|error| git_err(OPERATION, error))?;
    touched.extend(collect_delta_paths(&dirty));
    touched.extend(crate::reset::resized_paths(repo, index)?);
    touched.extend(crate::discard::marked_changes(repo, index)?);
    for entry in index.iter() {
        if (entry.flags & INDEX_STAGE_MASK) != 0 {
            touched.insert(entry.path.clone());
        }
    }
    Ok(touched)
}

fn refuse_unstaged_edit_within(
    repo: &Repository,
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
    let diff = repo
        .diff_index_to_workdir(Some(&index), Some(&mut options))
        .map_err(|error| git_err(OPERATION, error))?;
    let dirty = collect_delta_paths(&diff);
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
            Some(metadata) if metadata.is_file() || metadata.is_symlink()
        );
        if collides {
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
    update_index: bool,
    ignored: IgnoredFiles,
) -> Result<(), Error> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut conflicting = Vec::new();
    let mut checkout = CheckoutBuilder::new();
    checkout.safe().update_index(update_index).disable_pathspec_match(true);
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
    let result = require_unfiltered_checkout(repo, Some(target.as_object()), None, &checkout)?
        .checkout_tree(target.as_object(), Some(&mut checkout));
    drop(checkout);
    match result {
        Ok(()) => Ok(()),
        Err(_) if !conflicting.is_empty() => refuse_if_any(conflicting),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn run_forced_checkout(
    repo: &Repository,
    target: &Tree<'_>,
    paths: &[Vec<u8>],
) -> Result<(), Error> {
    if paths.is_empty() {
        return Ok(());
    }
    let (plain, colliding) = partition_case_folded_groups(paths);
    checkout_tree_paths(repo, target, &plain)?;
    // core.ignorecase can't hold two case-colliding entries distinctly, so
    // a batched checkout_tree loses one even on a case-sensitive disk;
    // write each path in the group directly. NGG-4248 (review B/D H5).
    for group in &colliding {
        materialize_case_colliding_group(repo, target, group)?;
    }
    remove_case_folded_survivors(repo, target, paths)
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
    checkout.force().update_index(true).disable_pathspec_match(true);
    for path in paths {
        checkout.path(path.as_slice()).map_err(|error| git_err(OPERATION, error))?;
    }
    let result = require_unfiltered_checkout(repo, Some(target.as_object()), None, &checkout)?
        .checkout_tree(target.as_object(), Some(&mut checkout));
    drop(checkout);
    result.map_err(|error| git_err(OPERATION, error))
}

fn case_fold_key(path: &[u8]) -> Vec<u8> {
    path.to_ascii_lowercase()
}

fn partition_case_folded_groups(paths: &[Vec<u8>]) -> (Vec<Vec<u8>>, Vec<Vec<Vec<u8>>>) {
    let mut by_key: BTreeMap<Vec<u8>, Vec<Vec<u8>>> = BTreeMap::new();
    for path in paths {
        by_key.entry(case_fold_key(path)).or_default().push(path.clone());
    }
    let mut plain = Vec::new();
    let mut colliding = Vec::new();
    for (_, group) in by_key {
        if group.len() <= 1 {
            plain.extend(group);
        } else {
            colliding.push(group);
        }
    }
    (plain, colliding)
}

fn materialize_case_colliding_group(
    repo: &Repository,
    target: &Tree<'_>,
    group: &[Vec<u8>],
) -> Result<(), Error> {
    let workdir =
        repo.workdir().ok_or_else(|| Error::Validation { reason: NO_WORKDIR.to_owned() })?;
    for path in group {
        let native = Path::new(OsStr::from_bytes(path));
        match target.get_path(native) {
            Ok(entry) => write_tree_entry(repo, workdir, native, entry.id(), entry.filemode())?,
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(OPERATION, error)),
        }
    }
    Ok(())
}

fn write_tree_entry(
    repo: &Repository,
    workdir: &Path,
    native: &Path,
    oid: Oid,
    mode: i32,
) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;

    let destination = workdir.join(native);
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|error| Error::Repo {
            operation: OPERATION,
            path: Some(parent.to_owned()),
            detail: error.to_string(),
        })?;
    }
    let file_error = |error: std::io::Error| Error::Repo {
        operation: OPERATION,
        path: Some(destination.clone()),
        detail: error.to_string(),
    };
    if mode == i32::from(git2::FileMode::Commit) {
        return Ok(());
    }
    let blob = repo.find_blob(oid).map_err(|error| git_err(OPERATION, error))?;
    if mode == i32::from(git2::FileMode::Link) {
        let _ = std::fs::remove_file(&destination);
        std::os::unix::fs::symlink(OsStr::from_bytes(blob.content()), &destination)
            .map_err(file_error)?;
        return Ok(());
    }
    std::fs::write(&destination, blob.content()).map_err(file_error)?;
    let executable = mode == i32::from(git2::FileMode::BlobExecutable);
    let permissions = std::fs::Permissions::from_mode(if executable { 0o755 } else { 0o644 });
    std::fs::set_permissions(&destination, permissions).map_err(file_error)
}

// A case-only-differing path absent from target can survive untouched
// under core.ignorecase; remove it, unless it is the same inode as a
// kept path just written. NGG-4248.
fn remove_case_folded_survivors(
    repo: &Repository,
    target: &Tree<'_>,
    paths: &[Vec<u8>],
) -> Result<(), Error> {
    use std::os::unix::fs::MetadataExt;

    let Some(workdir) = repo.workdir() else {
        return Ok(());
    };
    let mut kept_identities: Vec<(u64, u64)> = Vec::new();
    for path in paths {
        if optional_tree_entry(target, Path::new(OsStr::from_bytes(path)))?.is_none() {
            continue;
        }
        if let Some(metadata) = present(&workdir.join(OsStr::from_bytes(path)))? {
            kept_identities.push((metadata.dev(), metadata.ino()));
        }
    }
    for path in paths {
        if optional_tree_entry(target, Path::new(OsStr::from_bytes(path)))?.is_some() {
            continue;
        }
        let on_disk = workdir.join(OsStr::from_bytes(path));
        let Some(metadata) = present(&on_disk)? else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        if kept_identities.contains(&(metadata.dev(), metadata.ino())) {
            continue;
        }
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
    Ok(())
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

fn conflicted_index_paths(index: &Index) -> BTreeSet<Vec<u8>> {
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
    let repo_path = workdir_path(repo)?;
    let workdir = Path::new(&repo_path);
    for (path, _, _) in excluded {
        let native = Path::new(OsStr::from_bytes(path));
        if matches!(std::fs::symlink_metadata(workdir.join(native)), Ok(metadata) if !metadata.is_file())
        {
            continue;
        }
        match std::fs::remove_file(workdir.join(native)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Error::Repo {
                    operation: OPERATION,
                    path: Some(workdir.join(native)),
                    detail: error.to_string(),
                });
            }
        }
    }
    retry_index_lock(&repo_path, &mut SystemIndexLockWait, &|| Ok(()), || {
        let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
        index.read(true).map_err(|error| git_err(OPERATION, error))?;
        for (path, id, mode) in excluded {
            let mut entry = index_entry(path.clone(), *id, *mode);
            entry.flags_extended |= SKIP_WORKTREE_FLAG;
            index.add(&entry).map_err(|error| git_err(OPERATION, error))?;
        }
        match index.write() {
            Ok(()) => Ok(IndexAttempt::Complete(())),
            Err(error) if error.code() == ErrorCode::Locked => Ok(IndexAttempt::Locked),
            Err(error) => Err(git_err(OPERATION, error)),
        }
    })?;
    Ok(true)
}

pub(crate) fn refuse_dirty_sparse_exclusions(
    repo: &Repository,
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
    refuse_unstaged_edit_within(repo, &tracked)
}

const SKIP_WORKTREE_FLAG: u16 = 0x4000;

// libgit2 calls every SKIP_WORKTREE entry unmodified, git only an absent
// one: it drops the mark in memory for a file that is there. See NGG-4248.
pub(crate) fn index_of_present_files(repo: &Repository) -> Result<Index, Error> {
    let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    let marked: Vec<IndexEntry> =
        index.iter().filter(|entry| entry.flags_extended & SKIP_WORKTREE_FLAG != 0).collect();
    if marked.is_empty() {
        return Ok(index);
    }
    let repo_path = workdir_path(repo)?;
    for mut entry in marked {
        if present(&Path::new(&repo_path).join(OsStr::from_bytes(&entry.path)))?.is_some() {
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

fn restore_sparse_flags(index: &mut Index, sparse: &SparsePatterns) -> Result<(), Error> {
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
