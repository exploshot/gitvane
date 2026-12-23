use std::collections::BTreeSet;
use std::path::Path;

use git2::{ConfigLevel, Delta, ErrorCode, Oid, Repository, Status, StatusOptions};
use git2::{StashFlags, StashSaveOptions};
use shared_errors::{Error, StashMutationRefusal, SwitchMutationRefusal};
use shared_types::{
    CheckoutOutcome, CheckoutRequest, DirtySwitchAnalysisRequest, DirtySwitchBlockers,
    DirtySwitchKind, StashEntry, StashPopRequest, SwitchChangesChoice, SwitchReturnOutcome,
    SwitchWithChangesOutcome, SwitchWithChangesRequest,
};

use crate::merge_cleanup::SubmoduleStatus;
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::{git_err, open_repository};

const ANALYZE: &str = "analyze_dirty_switch";
const SWITCH: &str = "switch_with_changes";
const APPLY_RETURN: &str = "apply_switch_return";
const NON_UTF8_PATH: &str = "switch path is not valid UTF-8";
const NEWEST_STASH_MISSING: &str = "no stash entry found after a successful save";
const SWITCH_RETURN_SECTION: &str = "switchreturn";
const SWITCH_RETURN_KEY: &str = "stash";

pub fn analyze_dirty_switch(
    repo_path: &str,
    request: &DirtySwitchAnalysisRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Option<DirtySwitchBlockers>, Error> {
    let repo = open_repository(repo_path)?;
    let to = crate::validation::validated_oid(&crate::revision::resolve_revision(
        repo_path,
        &request.target,
    )?)?;
    repo.find_commit(to).map_err(|error| git_err(ANALYZE, error))?;
    let from = current_head_oid(&repo, ANALYZE)?;
    if from == Some(to) {
        return Ok(None);
    }
    let with_submodules = crate::merge_cleanup::linked_worktree_has_changes(
        &repo,
        environment,
        true,
        SubmoduleStatus::Include,
    )?;
    if !with_submodules {
        return Ok(None);
    }
    let without_submodules = crate::merge_cleanup::linked_worktree_has_changes(
        &repo,
        environment,
        true,
        SubmoduleStatus::Ignore,
    )?;
    let (blocking_tracked_paths, overwritten_untracked_paths) = diff_blockers(&repo, from, to)?;
    let carry_available = blocking_tracked_paths.is_empty();
    let checked_out_elsewhere = if request.kind == DirtySwitchKind::Checkout {
        let branch_name = match request.target.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
            Some(stripped) => stripped,
            None => request.target.as_str(),
        };
        if crate::validation::local_branch_name_is_valid(branch_name)
            .map_err(|error| git_err(ANALYZE, error))?
        {
            other_worktree_for_branch(&repo, repo_path, branch_name)?
        } else {
            None
        }
    } else {
        None
    };
    Ok(Some(DirtySwitchBlockers {
        kind: request.kind,
        target: request.target.clone(),
        head_oid: oid_or_empty(from),
        blocking_tracked_paths,
        overwritten_untracked_paths,
        carry_available,
        submodule_changes: with_submodules && !without_submodules,
        checked_out_elsewhere,
    }))
}

fn current_head_oid(repo: &Repository, operation: &'static str) -> Result<Option<Oid>, Error> {
    match repo.head() {
        Ok(head) => Ok(Some(head.peel_to_commit().map_err(|err| git_err(operation, err))?.id())),
        Err(err) if matches!(err.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => Ok(None),
        Err(err) => Err(git_err(operation, err)),
    }
}

fn oid_or_empty(oid: Option<Oid>) -> String {
    match oid {
        Some(oid) => oid.to_string(),
        None => String::new(),
    }
}

fn path_str(path: &Path) -> Result<String, Error> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::Validation { reason: NON_UTF8_PATH.to_owned() })
}

fn local_dirty_tracked_paths(
    repo: &Repository,
    operation: &'static str,
) -> Result<BTreeSet<String>, Error> {
    let mut options = StatusOptions::new();
    options.include_untracked(false).include_ignored(false).update_index(false);
    let statuses = repo.statuses(Some(&mut options)).map_err(|err| git_err(operation, err))?;
    let mut paths = BTreeSet::new();
    for entry in statuses.iter() {
        let path = String::from_utf8(entry.path_bytes().to_vec())
            .map_err(|error| Error::Validation { reason: format!("{NON_UTF8_PATH}: {error}") })?;
        paths.insert(path);
    }
    Ok(paths)
}

fn diff_blockers(
    repo: &Repository,
    from: Option<Oid>,
    to: Oid,
) -> Result<(Vec<String>, Vec<String>), Error> {
    let dirty = local_dirty_tracked_paths(repo, ANALYZE)?;
    let commit_tree = |oid| {
        repo.find_commit(oid)
            .and_then(|commit| commit.tree())
            .map_err(|error| git_err(ANALYZE, error))
    };
    let from_tree = match from {
        Some(oid) => Some(commit_tree(oid)?),
        None => None,
    };
    let to_tree = commit_tree(to)?;
    let diff = repo
        .diff_tree_to_tree(from_tree.as_ref(), Some(&to_tree), None)
        .map_err(|error| git_err(ANALYZE, error))?;
    let mut tracked = Vec::new();
    let mut untracked = Vec::new();
    for delta in diff.deltas() {
        let Some(path) = delta.new_file().path().or_else(|| delta.old_file().path()) else {
            continue;
        };
        let display = path_str(path)?;
        if delta.status() == Delta::Added {
            match repo.status_file(path) {
                Ok(status) if status.intersects(Status::WT_NEW | Status::IGNORED) => {
                    untracked.push(display);
                    continue;
                }
                Ok(_) => {}
                Err(error)
                    if matches!(error.code(), ErrorCode::NotFound | ErrorCode::Ambiguous) => {}
                Err(error) => return Err(git_err(ANALYZE, error)),
            }
        }
        if dirty.contains(&display) {
            tracked.push(display);
        }
    }
    Ok((tracked, untracked))
}

fn other_worktree_for_branch(
    repo: &Repository,
    repo_path: &str,
    branch_name: &str,
) -> Result<Option<String>, Error> {
    let Some(current) = repo.workdir() else {
        return Ok(None);
    };
    let current = current.canonicalize().map_err(|error| Error::Repo {
        operation: ANALYZE,
        path: Some(current.to_path_buf()),
        detail: error.to_string(),
    })?;
    for worktree in crate::worktrees::list_worktrees(repo_path)? {
        if worktree.branch_name.as_deref() == Some(branch_name)
            && Path::new(&worktree.path) != current.as_path()
        {
            return Ok(Some(worktree.path));
        }
    }
    Ok(None)
}

pub fn switch_with_changes(
    repo_path: &str,
    request: &SwitchWithChangesRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<SwitchWithChangesOutcome, Error> {
    let repo = open_repository(repo_path)?;
    crate::checkout::require_clean_operation(&repo)?;
    if crate::agent_worktrees::is_managed_filter_worktree(&repo)? {
        return Err(refused(SwitchMutationRefusal::AgentWorktree));
    }
    let head_oid = current_head_oid(&repo, SWITCH)?;
    if oid_or_empty(head_oid) != request.expected_head_oid {
        return Err(refused(SwitchMutationRefusal::StaleHead));
    }
    let current_branch_name = match repo.head() {
        Ok(head) if head.is_branch() => {
            Some(head.shorthand().map_err(|error| git_err(SWITCH, error))?.to_owned())
        }
        Ok(_) => None,
        Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
        Err(error) => return Err(git_err(SWITCH, error)),
    };
    if matches!(request.choice, SwitchChangesChoice::StashAndReturn)
        && current_branch_name.is_none()
    {
        return Err(refused(SwitchMutationRefusal::DetachedHead));
    }
    drop(repo);
    let analysis_request = DirtySwitchAnalysisRequest {
        kind: DirtySwitchKind::Checkout,
        target: request.target.clone(),
    };
    let Some(blockers) = analyze_dirty_switch(repo_path, &analysis_request, environment)? else {
        let outcome = checkout_resuming_switch(
            repo_path,
            &CheckoutRequest { target: request.target.clone() },
            environment,
        )?;
        return Ok(SwitchWithChangesOutcome { checkout: outcome, stash: None });
    };
    if blockers.submodule_changes {
        return Err(refused(SwitchMutationRefusal::SubmoduleChanges));
    }
    if !blockers.overwritten_untracked_paths.is_empty() && !request.include_untracked {
        return Err(refused(SwitchMutationRefusal::UntrackedConsentRequired {
            paths: blockers.overwritten_untracked_paths.clone(),
        }));
    }
    match request.choice {
        SwitchChangesChoice::Carry => {
            if !blockers.carry_available {
                return Err(refused(SwitchMutationRefusal::CarryUnavailable));
            }
            if blockers.overwritten_untracked_paths.is_empty() {
                let outcome = checkout_resuming_switch(
                    repo_path,
                    &CheckoutRequest { target: request.target.clone() },
                    environment,
                )?;
                Ok(SwitchWithChangesOutcome { checkout: outcome, stash: None })
            } else {
                let stash =
                    stash_specific_paths(repo_path, &blockers.overwritten_untracked_paths, true)?
                        .ok_or_else(|| refused(SwitchMutationRefusal::NoLocalChanges))?;
                let outcome =
                    checkout_or_restore(repo_path, &request.target, environment, &stash.oid)?;
                Ok(SwitchWithChangesOutcome { checkout: outcome, stash: Some(stash) })
            }
        }
        SwitchChangesChoice::StashAndSwitch | SwitchChangesChoice::StashAndReturn => {
            let repo = open_repository(repo_path)?;
            let mut paths: Vec<String> =
                local_dirty_tracked_paths(&repo, SWITCH)?.into_iter().collect();
            drop(repo);
            if request.include_untracked {
                paths.extend(blockers.overwritten_untracked_paths.iter().cloned());
            }
            let stash = stash_specific_paths(repo_path, &paths, request.include_untracked)?
                .ok_or_else(|| refused(SwitchMutationRefusal::NoLocalChanges))?;
            let outcome = checkout_or_restore(repo_path, &request.target, environment, &stash.oid)?;
            if matches!(request.choice, SwitchChangesChoice::StashAndReturn) {
                let branch_name = current_branch_name
                    .ok_or_else(|| refused(SwitchMutationRefusal::DetachedHead))?;
                record_switch_return(repo_path, &branch_name, &stash.oid)?;
            }
            Ok(SwitchWithChangesOutcome { checkout: outcome, stash: Some(stash) })
        }
    }
}

fn checkout_or_restore(
    repo_path: &str,
    target: &str,
    environment: crate::GitEnvironmentPolicy,
    stash_oid: &str,
) -> Result<CheckoutOutcome, Error> {
    match checkout_resuming_switch(
        repo_path,
        &CheckoutRequest { target: target.to_owned() },
        environment,
    ) {
        Ok(outcome) => Ok(outcome),
        Err(checkout_error) => Err(match restore_stash(repo_path, stash_oid, environment) {
            Ok(RestoreStashResult::Applied) => {
                refused(SwitchMutationRefusal::CheckoutFailedRestored {
                    detail: checkout_error.to_string(),
                })
            }
            Ok(RestoreStashResult::Conflicted | RestoreStashResult::NotFound) => {
                refused(SwitchMutationRefusal::CheckoutFailedStashKept {
                    stash_oid: stash_oid.to_owned(),
                    detail: checkout_error.to_string(),
                })
            }
            Err(restore_error) => refused(SwitchMutationRefusal::CheckoutFailedStashKept {
                stash_oid: stash_oid.to_owned(),
                detail: format!("{checkout_error}; restore also failed: {restore_error}"),
            }),
        }),
    }
}

pub fn checkout_resuming_switch(
    repo_path: &str,
    request: &CheckoutRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<CheckoutOutcome, Error> {
    let outcome = crate::checkout::checkout_branch(repo_path, request, environment)?;
    let switch_return = match &outcome.branch_name {
        Some(branch_name) => apply_pending_switch_return(repo_path, branch_name, environment)?,
        None => None,
    };
    Ok(CheckoutOutcome { switch_return, ..outcome })
}

fn refused(reason: SwitchMutationRefusal) -> Error {
    Error::SwitchMutationRefused { operation: SWITCH, reason }
}

fn stash_specific_paths(
    repo_path: &str,
    paths: &[String],
    include_untracked: bool,
) -> Result<Option<StashEntry>, Error> {
    if paths.is_empty() {
        return Ok(None);
    }
    let mut repository = open_repository(repo_path)?;
    let signature = repository.signature().map_err(|_| Error::StashMutationRefused {
        operation: SWITCH,
        reason: StashMutationRefusal::MissingIdentity,
    })?;
    let mut options = StashSaveOptions::new(signature);
    options.flags(Some(if include_untracked {
        StashFlags::INCLUDE_UNTRACKED
    } else {
        StashFlags::DEFAULT
    }));
    for path in paths {
        options.pathspec(path.as_str()).map_err(|error| git_err(SWITCH, error))?;
    }
    repository.stash_save_ext(Some(&mut options)).map_err(|error| git_err(SWITCH, error))?;
    drop(repository);
    let listing = crate::stash::list_stashes(repo_path)?;
    let entry = listing
        .entries
        .into_iter()
        .find(|entry| entry.index == 0)
        .ok_or_else(|| Error::Git { operation: SWITCH, detail: NEWEST_STASH_MISSING.to_owned() })?;
    Ok(Some(entry))
}

enum RestoreStashResult {
    Applied,
    Conflicted,
    NotFound,
}

fn stash_index_for_oid(repo_path: &str, oid: &str) -> Result<Option<usize>, Error> {
    let listing = crate::stash::list_stashes(repo_path)?;
    Ok(listing.entries.into_iter().find(|entry| entry.oid == oid).map(|entry| entry.index))
}

fn restore_stash(
    repo_path: &str,
    oid: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<RestoreStashResult, Error> {
    let Some(index) = stash_index_for_oid(repo_path, oid)? else {
        return Ok(RestoreStashResult::NotFound);
    };
    match crate::stash::pop_stash(
        repo_path,
        &StashPopRequest { index, oid: oid.to_owned(), reinstate_index: true },
        environment,
    ) {
        Ok(_) => Ok(RestoreStashResult::Applied),
        Err(Error::StashMutationRefused { .. }) => Ok(RestoreStashResult::Conflicted),
        Err(error) => Err(error),
    }
}

fn switch_return_key(branch_name: &str) -> String {
    format!("{SWITCH_RETURN_SECTION}.{branch_name}.{SWITCH_RETURN_KEY}")
}

fn record_switch_return(repo_path: &str, branch_name: &str, stash_oid: &str) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let mut config = repo
        .config()
        .and_then(|config| config.open_level(ConfigLevel::Local))
        .map_err(|error| git_err(SWITCH, error))?;
    config
        .set_str(&switch_return_key(branch_name), stash_oid)
        .map_err(|error| git_err(SWITCH, error))
}

fn clear_switch_return(repo_path: &str, branch_name: &str) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let mut config = repo
        .config()
        .and_then(|config| config.open_level(ConfigLevel::Local))
        .map_err(|error| git_err(APPLY_RETURN, error))?;
    match config.remove(&switch_return_key(branch_name)) {
        Ok(()) => Ok(()),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(git_err(APPLY_RETURN, error)),
    }
}

fn apply_pending_switch_return(
    repo_path: &str,
    branch_name: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Option<SwitchReturnOutcome>, Error> {
    let repo = open_repository(repo_path)?;
    let key = switch_return_key(branch_name);
    let stash_oid = match crate::git_environment::optional_config(
        repo.config().and_then(|config| config.get_string(&key)),
        APPLY_RETURN,
    )? {
        Some(oid) => oid,
        None => return Ok(None),
    };
    let clean = !crate::merge_cleanup::linked_worktree_has_changes(
        &repo,
        environment,
        true,
        SubmoduleStatus::Include,
    )?;
    drop(repo);
    if !clean {
        return Ok(Some(SwitchReturnOutcome { stash_oid, applied: false }));
    }
    let result = restore_stash(repo_path, &stash_oid, environment)?;
    let applied = matches!(result, RestoreStashResult::Applied);
    if !matches!(result, RestoreStashResult::Conflicted) {
        clear_switch_return(repo_path, branch_name)?;
    }
    Ok(Some(SwitchReturnOutcome { stash_oid, applied }))
}
