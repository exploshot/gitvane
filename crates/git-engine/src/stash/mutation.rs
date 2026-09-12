use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::Path;
use std::rc::Rc;

use git2::build::CheckoutBuilder;
use git2::{
    CheckoutNotificationType, ErrorCode, Repository, StashApplyOptions, StashFlags, StatusOptions,
};
use shared_errors::{Error, StashMutationRefusal};
use shared_types::{
    StashApplyRequest, StashDropRequest, StashEntry, StashListing, StashPopRequest,
    StashSaveRequest,
};

use crate::repository::{git_err, open_repository};

const SAVE_OPERATION: &str = "save_stash";
const APPLY_OPERATION: &str = "apply_stash";
const POP_OPERATION: &str = "pop_stash";
const DROP_OPERATION: &str = "drop_stash";
const NEWEST_STASH_MISSING: &str = "no stash entry found after a successful save";

pub fn save_stash(repo_path: &str, request: &StashSaveRequest) -> Result<StashEntry, Error> {
    let mut repository = open_repository(repo_path)?;
    require_local_changes(SAVE_OPERATION, &repository, request.include_untracked)?;
    let signature = repository
        .signature()
        .map_err(|_| refused(SAVE_OPERATION, StashMutationRefusal::MissingIdentity))?;

    let mut flags = StashFlags::DEFAULT;
    if request.include_untracked {
        flags |= StashFlags::INCLUDE_UNTRACKED;
    }
    if request.keep_index {
        flags |= StashFlags::KEEP_INDEX;
    }
    repository
        .stash_save2(&signature, request.message.as_deref(), Some(flags))
        .map_err(|err| git_err(SAVE_OPERATION, err))?;

    newest_entry(SAVE_OPERATION, repo_path)
}

pub fn apply_stash(repo_path: &str, request: &StashApplyRequest) -> Result<StashListing, Error> {
    let mut repository = open_repository(repo_path)?;
    require_stash_entry(APPLY_OPERATION, &mut repository, request.index, &request.oid)?;
    apply_without_conflict(
        APPLY_OPERATION,
        &mut repository,
        request.index,
        request.reinstate_index,
    )?;
    drop(repository);
    crate::stash::list_stashes(repo_path)
}

pub fn pop_stash(repo_path: &str, request: &StashPopRequest) -> Result<StashListing, Error> {
    let mut repository = open_repository(repo_path)?;
    require_stash_entry(POP_OPERATION, &mut repository, request.index, &request.oid)?;
    apply_without_conflict(POP_OPERATION, &mut repository, request.index, request.reinstate_index)?;
    repository.stash_drop(request.index).map_err(|err| git_err(POP_OPERATION, err))?;
    drop(repository);
    crate::stash::list_stashes(repo_path)
}

fn apply_without_conflict(
    operation: &'static str,
    repository: &mut Repository,
    index: usize,
    reinstate_index: bool,
) -> Result<(), Error> {
    let conflicts = Rc::new(RefCell::new(BTreeSet::new()));
    let mut options = apply_options(Rc::clone(&conflicts), reinstate_index);
    match repository.stash_apply(index, Some(&mut options)) {
        Ok(()) => {}
        Err(err) if err.code() == ErrorCode::Conflict => {
            return Err(conflict_refusal(operation, conflicts.borrow().clone()));
        }
        Err(err) => return Err(git_err(operation, err)),
    }
    let index_conflicts = conflicts_from_index(operation, repository)?;
    if !index_conflicts.is_empty() {
        return Err(conflict_refusal(operation, index_conflicts));
    }
    Ok(())
}

fn conflicts_from_index(
    operation: &'static str,
    repository: &Repository,
) -> Result<BTreeSet<String>, Error> {
    let index = repository.index().map_err(|err| git_err(operation, err))?;
    if !index.has_conflicts() {
        return Ok(BTreeSet::new());
    }
    let mut paths = BTreeSet::new();
    for conflict in index.conflicts().map_err(|err| git_err(operation, err))? {
        let conflict = conflict.map_err(|err| git_err(operation, err))?;
        for entry in [conflict.ancestor, conflict.our, conflict.their].into_iter().flatten() {
            if let Ok(path) = std::str::from_utf8(&entry.path) {
                paths.insert(path.to_string());
            }
        }
    }
    Ok(paths)
}

pub fn drop_stash(repo_path: &str, request: &StashDropRequest) -> Result<StashListing, Error> {
    let mut repository = open_repository(repo_path)?;
    require_stash_entry(DROP_OPERATION, &mut repository, request.index, &request.oid)?;
    repository.stash_drop(request.index).map_err(|err| git_err(DROP_OPERATION, err))?;
    drop(repository);
    crate::stash::list_stashes(repo_path)
}

fn refused(operation: &'static str, reason: StashMutationRefusal) -> Error {
    Error::StashMutationRefused { operation, reason }
}

fn conflict_refusal(operation: &'static str, paths: BTreeSet<String>) -> Error {
    refused(operation, StashMutationRefusal::ConflictsOnApply { paths })
}

fn apply_options(
    conflicts: Rc<RefCell<BTreeSet<String>>>,
    reinstate_index: bool,
) -> StashApplyOptions<'static> {
    let mut checkout = CheckoutBuilder::new();
    checkout.safe();
    checkout.notify_on(CheckoutNotificationType::CONFLICT);
    checkout.notify(move |_kind, path, _baseline, _target, _workdir| {
        if let Some(path) = path.and_then(Path::to_str) {
            conflicts.borrow_mut().insert(path.to_string());
        }
        true
    });
    let mut options = StashApplyOptions::new();
    options.checkout_options(checkout);
    if reinstate_index {
        options.reinstantiate_index();
    }
    options
}

fn require_local_changes(
    operation: &'static str,
    repo: &Repository,
    include_untracked: bool,
) -> Result<(), Error> {
    let mut status_options = StatusOptions::new();
    status_options
        .include_untracked(include_untracked)
        .recurse_untracked_dirs(include_untracked)
        .include_ignored(false);
    let statuses =
        repo.statuses(Some(&mut status_options)).map_err(|err| git_err(operation, err))?;
    if statuses.is_empty() {
        return Err(refused(operation, StashMutationRefusal::NoLocalChanges));
    }
    Ok(())
}

// see NGG-296: resolves the entry at `index` and confirms its oid still
// matches what the caller last observed, refusing a stash prepended by
// another tab or the CLI before it can destroy the wrong entry.
fn require_stash_entry(
    operation: &'static str,
    repo: &mut Repository,
    index: usize,
    expected_oid: &str,
) -> Result<(), Error> {
    let mut actual_oid: Option<String> = None;
    let mut count = 0usize;
    repo.stash_foreach(|stash_index, _message, oid| {
        count += 1;
        if stash_index == index {
            actual_oid = Some(oid.to_string());
        }
        true
    })
    .map_err(|err| git_err(operation, err))?;
    let Some(actual_oid) = actual_oid else {
        return Err(refused(operation, StashMutationRefusal::IndexOutOfRange { index, count }));
    };
    if actual_oid != expected_oid {
        return Err(refused(
            operation,
            StashMutationRefusal::EntryMoved {
                index,
                expected_oid: expected_oid.to_string(),
                actual_oid,
            },
        ));
    }
    Ok(())
}

fn newest_entry(operation: &'static str, repo_path: &str) -> Result<StashEntry, Error> {
    let listing = crate::stash::list_stashes(repo_path)?;
    listing
        .entries
        .into_iter()
        .find(|entry| entry.index == 0)
        .ok_or_else(|| Error::Git { operation, detail: NEWEST_STASH_MISSING.to_string() })
}
