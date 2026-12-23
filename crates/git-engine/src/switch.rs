use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use git2::{BranchType, Delta, ErrorCode, Oid, Repository, Status, StatusOptions};
use git2::{StashFlags, StashSaveOptions};
use shared_errors::{Error, StashMutationRefusal, SwitchMutationRefusal};
use shared_types::{
    CheckoutOutcome, CheckoutRequest, DirtySwitchAnalysisRequest, DirtySwitchBlockers, StashEntry,
    StashPopRequest, SwitchChangesChoice, SwitchReturnOutcome, SwitchReturnStatus,
    SwitchWithChangesOutcome, SwitchWithChangesRequest,
};

use crate::repository::{git_err, open_repository};

const ANALYZE: &str = "analyze_dirty_switch";
const SWITCH: &str = "switch_with_changes";
const APPLY_RETURN: &str = "apply_switch_return";
const NON_UTF8_PATH: &str = "switch path is not valid UTF-8";
const SWITCH_RETURN_FILE: &str = "gitvane-switch-return.json";
const SWITCH_RETURN_MARKER_INVALID: &str = "switch return marker is not valid";

pub fn analyze_dirty_switch(
    repo_path: &str,
    request: &DirtySwitchAnalysisRequest,
) -> Result<Option<DirtySwitchBlockers>, Error> {
    let repo = open_repository(repo_path)?;
    Ok(analyze(&repo, repo_path, &request.target)?.map(|analysis| analysis.blockers))
}

struct Analysis {
    blockers: DirtySwitchBlockers,
    ignored_paths: Vec<String>,
}

fn analyze(repo: &Repository, repo_path: &str, target: &str) -> Result<Option<Analysis>, Error> {
    let (to, branch_name) = resolve_switch_target(repo, repo_path, target)?;
    repo.find_commit(to).map_err(|error| git_err(ANALYZE, error))?;
    let from = current_head_oid(repo, ANALYZE)?;
    if from == Some(to) {
        return Ok(None);
    }
    let (blocking_tracked_paths, overwritten_untracked_paths, ignored_paths) =
        diff_blockers(repo, from, to)?;
    if blocking_tracked_paths.is_empty()
        && overwritten_untracked_paths.is_empty()
        && ignored_paths.is_empty()
    {
        return Ok(None);
    }
    let carry_available = blocking_tracked_paths.is_empty();
    let checked_out_elsewhere = match &branch_name {
        Some(name) => crate::checkout::other_worktree_for_branch(repo, repo_path, name)?,
        None => None,
    };
    Ok(Some(Analysis {
        blockers: DirtySwitchBlockers {
            blocking_tracked_paths,
            overwritten_untracked_paths,
            carry_available,
            checked_out_elsewhere,
        },
        ignored_paths,
    }))
}

fn resolve_switch_target(
    repo: &Repository,
    repo_path: &str,
    target: &str,
) -> Result<(Oid, Option<String>), Error> {
    match crate::checkout::resolve_branch(repo, target)? {
        Some((branch, remote)) => {
            let commit = branch.get().peel_to_commit().map_err(|error| git_err(ANALYZE, error))?;
            let name = crate::checkout::resolved_branch_name(&branch, &remote)?;
            Ok((commit.id(), Some(name)))
        }
        None => {
            let oid = crate::validation::validated_oid(&crate::revision::resolve_revision(
                repo_path, target,
            )?)?;
            Ok((oid, None))
        }
    }
}

fn current_head_oid(repo: &Repository, operation: &'static str) -> Result<Option<Oid>, Error> {
    match repo.head() {
        Ok(head) => Ok(Some(head.peel_to_commit().map_err(|err| git_err(operation, err))?.id())),
        Err(err) if matches!(err.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => Ok(None),
        Err(err) => Err(git_err(operation, err)),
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

// see NGG-4366: one diff pass sorts a changed path into the tracked,
// untracked or ignored bucket; ignored paths can be neither carried nor
// stashed, so they are never folded into the untracked bucket.
fn diff_blockers(
    repo: &Repository,
    from: Option<Oid>,
    to: Oid,
) -> Result<(Vec<String>, Vec<String>, Vec<String>), Error> {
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
    let mut ignored = Vec::new();
    for delta in diff.deltas() {
        let Some(path) = delta.new_file().path().or_else(|| delta.old_file().path()) else {
            continue;
        };
        let display = path_str(path)?;
        if delta.status() == Delta::Added {
            match repo.status_file(path) {
                Ok(status) if status.contains(Status::IGNORED) => {
                    ignored.push(display);
                    continue;
                }
                Ok(status) if status.contains(Status::WT_NEW) => {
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
    Ok((tracked, untracked, ignored))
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
    let expected_head_oid = parse_expected_head(request.expected_head_oid.as_deref())?;
    if head_oid != expected_head_oid {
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
    // see NGG-4366: independent of the diff target, so a dirty submodule
    // never slips through alongside some other, diff-relevant change.
    if let Some(path) = crate::merge_cleanup::first_dirty_submodule(repo_path, environment)? {
        return Err(refused(SwitchMutationRefusal::SubmoduleChanges { path }));
    }
    let Some(analysis) = analyze(&repo, repo_path, &request.target)? else {
        drop(repo);
        let outcome = checkout_resuming_switch(
            repo_path,
            &CheckoutRequest { target: request.target.clone() },
            environment,
        )?;
        return Ok(SwitchWithChangesOutcome { checkout: outcome, stash: None });
    };
    if !analysis.ignored_paths.is_empty() {
        return Err(refused(SwitchMutationRefusal::IgnoredPathsInTheWay {
            paths: analysis.ignored_paths,
        }));
    }
    let blockers = analysis.blockers;
    if let Some(worktree_path) = blockers.checked_out_elsewhere.clone() {
        return Err(refused(SwitchMutationRefusal::CheckedOutElsewhere {
            branch_name: request.target.clone(),
            worktree_path,
        }));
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
                drop(repo);
                let outcome = checkout_resuming_switch(
                    repo_path,
                    &CheckoutRequest { target: request.target.clone() },
                    environment,
                )?;
                Ok(SwitchWithChangesOutcome { checkout: outcome, stash: None })
            } else {
                drop(repo);
                let Some(stash) = stash_specific_paths(
                    repo_path,
                    environment,
                    &blockers.overwritten_untracked_paths,
                    true,
                )?
                else {
                    return Err(refused(SwitchMutationRefusal::NoLocalChanges));
                };
                let outcome = checkout_or_restore(repo_path, &request.target, environment, &stash)?;
                Ok(SwitchWithChangesOutcome { checkout: outcome, stash: Some(stash) })
            }
        }
        SwitchChangesChoice::StashAndSwitch | SwitchChangesChoice::StashAndReturn => {
            let mut paths: Vec<String> =
                local_dirty_tracked_paths(&repo, SWITCH)?.into_iter().collect();
            drop(repo);
            if request.include_untracked {
                paths.extend(blockers.overwritten_untracked_paths.iter().cloned());
            }
            if paths.is_empty() {
                let outcome = checkout_resuming_switch(
                    repo_path,
                    &CheckoutRequest { target: request.target.clone() },
                    environment,
                )?;
                return Ok(SwitchWithChangesOutcome { checkout: outcome, stash: None });
            }
            let Some(stash) =
                stash_specific_paths(repo_path, environment, &paths, request.include_untracked)?
            else {
                return Err(refused(SwitchMutationRefusal::NoLocalChanges));
            };
            let outcome = checkout_or_restore(repo_path, &request.target, environment, &stash)?;
            if matches!(request.choice, SwitchChangesChoice::StashAndReturn) {
                let branch_name = current_branch_name
                    .ok_or_else(|| refused(SwitchMutationRefusal::DetachedHead))?;
                record_switch_return(repo_path, &branch_name, &stash.oid)?;
            }
            Ok(SwitchWithChangesOutcome { checkout: outcome, stash: Some(stash) })
        }
    }
}

fn parse_expected_head(expected: Option<&str>) -> Result<Option<Oid>, Error> {
    match expected {
        Some(oid) => Ok(Some(crate::validation::validated_oid(oid)?)),
        None => Ok(None),
    }
}

fn checkout_or_restore(
    repo_path: &str,
    target: &str,
    environment: crate::GitEnvironmentPolicy,
    stash: &StashEntry,
) -> Result<CheckoutOutcome, Error> {
    match checkout_resuming_switch(
        repo_path,
        &CheckoutRequest { target: target.to_owned() },
        environment,
    ) {
        Ok(outcome) => Ok(outcome),
        Err(checkout_error) => Err(match restore_stash(repo_path, stash, environment) {
            Ok(RestoreStashResult::Applied | RestoreStashResult::AppliedEntryKept) => {
                refused(SwitchMutationRefusal::CheckoutFailedRestored {
                    detail: checkout_error.to_string(),
                })
            }
            Ok(RestoreStashResult::Kept) => {
                refused(SwitchMutationRefusal::CheckoutFailedStashKept {
                    stash_oid: stash.oid.clone(),
                    detail: checkout_error.to_string(),
                })
            }
            Err(restore_error) => refused(SwitchMutationRefusal::CheckoutFailedStashKept {
                stash_oid: stash.oid.clone(),
                detail: format!("{checkout_error}; restore also failed: {restore_error}"),
            }),
        }),
    }
}

// see NGG-4366: HEAD-move and return-resume stay two steps for NGG-4364.
// Only switch_with_changes (`gv switch`) resumes a return; the generic
// Checkout mutation calls checkout_branch directly.
pub fn checkout_resuming_switch(
    repo_path: &str,
    request: &CheckoutRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<CheckoutOutcome, Error> {
    let before = {
        let repo = open_repository(repo_path)?;
        current_head_oid(&repo, SWITCH)?
    };
    let outcome = match crate::checkout::checkout_branch(repo_path, request, environment) {
        Ok(outcome) => outcome,
        Err(error) => {
            let repo = open_repository(repo_path)?;
            let after = current_head_oid(&repo, SWITCH)?;
            if after == before {
                return Err(error);
            }
            outcome_after_post_checkout_failure(&repo, after, error)?
        }
    };
    let Some(branch_name) = outcome.branch_name.clone() else {
        return Ok(outcome);
    };
    match apply_pending_switch_return(repo_path, &branch_name, environment) {
        Ok(switch_return) => Ok(CheckoutOutcome { switch_return, ..outcome }),
        Err(error) => {
            Ok(CheckoutOutcome { post_checkout_warning: Some(error.to_string()), ..outcome })
        }
    }
}

// see NGG-4366: HEAD already moved (verified above); a hook failure here is
// not a switch failure, so it is folded into a successful outcome instead of
// an error, and the stash is handled exactly as the chosen mode says.
fn outcome_after_post_checkout_failure(
    repo: &Repository,
    head_oid: Option<Oid>,
    failure: Error,
) -> Result<CheckoutOutcome, Error> {
    let branch_name = match repo.head() {
        Ok(head) if head.is_branch() => {
            Some(head.shorthand().map_err(|error| git_err(SWITCH, error))?.to_owned())
        }
        Ok(_) => None,
        Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
        Err(error) => return Err(git_err(SWITCH, error)),
    };
    Ok(CheckoutOutcome {
        head_oid: head_oid.map(|oid| oid.to_string()),
        branch_name,
        refusal_reason: None,
        switch_return: None,
        post_checkout_warning: Some(failure.to_string()),
    })
}

fn refused(reason: SwitchMutationRefusal) -> Error {
    Error::SwitchMutationRefused { operation: SWITCH, reason }
}

fn stash_specific_paths(
    repo_path: &str,
    environment: crate::GitEnvironmentPolicy,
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
    let oid =
        repository.stash_save_ext(Some(&mut options)).map_err(|error| git_err(SWITCH, error))?;
    drop(repository);
    Ok(Some(crate::stash::locate_stash_by_oid(repo_path, environment, oid)?))
}

enum RestoreStashResult {
    Applied,
    AppliedEntryKept,
    Kept,
}

fn restore_stash(
    repo_path: &str,
    stash: &StashEntry,
    environment: crate::GitEnvironmentPolicy,
) -> Result<RestoreStashResult, Error> {
    match crate::stash::pop_stash_reporting_removal(
        repo_path,
        &StashPopRequest { index: stash.index, oid: stash.oid.clone(), reinstate_index: true },
        environment,
    ) {
        Ok((_, Ok(()))) => Ok(RestoreStashResult::Applied),
        Ok((_, Err(_))) => Ok(RestoreStashResult::AppliedEntryKept),
        Err(Error::StashMutationRefused { .. }) => Ok(RestoreStashResult::Kept),
        Err(error) => Err(error),
    }
}

fn find_stash_entry(repo_path: &str, oid: Oid) -> Result<Option<StashEntry>, Error> {
    let target = oid.to_string();
    let listing = crate::stash::list_stashes(repo_path)?;
    Ok(listing.entries.into_iter().find(|entry| entry.oid == target))
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct SwitchReturnMarkers {
    #[serde(default)]
    by_branch: std::collections::BTreeMap<String, String>,
}

// see NGG-4366: a marker lives in this worktree's own git dir (`repo.path()`)
// rather than the local config, which linked worktrees share.
fn switch_return_marker_path(repo: &Repository) -> PathBuf {
    repo.path().join(SWITCH_RETURN_FILE)
}

fn read_switch_return_markers(repo: &Repository) -> Result<SwitchReturnMarkers, Error> {
    match std::fs::read_to_string(switch_return_marker_path(repo)) {
        Ok(contents) => serde_json::from_str(&contents).map_err(|error| Error::Git {
            operation: APPLY_RETURN,
            detail: format!("{SWITCH_RETURN_MARKER_INVALID}: {error}"),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(SwitchReturnMarkers::default())
        }
        Err(error) => Err(Error::Git { operation: APPLY_RETURN, detail: error.to_string() }),
    }
}

fn write_switch_return_markers(
    repo: &Repository,
    markers: &SwitchReturnMarkers,
) -> Result<(), Error> {
    let path = switch_return_marker_path(repo);
    if markers.by_branch.is_empty() {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(Error::Git { operation: APPLY_RETURN, detail: error.to_string() }),
        };
    }
    let serialized = serde_json::to_string(markers)
        .map_err(|error| Error::Git { operation: APPLY_RETURN, detail: error.to_string() })?;
    std::fs::write(&path, serialized)
        .map_err(|error| Error::Git { operation: APPLY_RETURN, detail: error.to_string() })
}

fn record_switch_return(repo_path: &str, branch_name: &str, stash_oid: &str) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let mut markers = read_switch_return_markers(&repo)?;
    markers.by_branch.insert(branch_name.to_owned(), stash_oid.to_owned());
    write_switch_return_markers(&repo, &markers)
}

fn clear_switch_return(repo: &Repository, branch_name: &str) -> Result<(), Error> {
    let mut markers = read_switch_return_markers(repo)?;
    if markers.by_branch.remove(branch_name).is_some() {
        write_switch_return_markers(repo, &markers)?;
    }
    Ok(())
}

// see NGG-4366: safe to resume only if the stash still exists and this
// branch's tip equals or descends from the stash's first parent; otherwise
// the marker is dropped and the stash is left exactly where it is.
fn branch_tip_descends_from_stash_base(
    repo: &Repository,
    branch_name: &str,
    stash: &StashEntry,
) -> Result<bool, Error> {
    let branch = match repo.find_branch(branch_name, BranchType::Local) {
        Ok(branch) => branch,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(false),
        Err(error) => return Err(git_err(APPLY_RETURN, error)),
    };
    let tip = branch.get().peel_to_commit().map_err(|error| git_err(APPLY_RETURN, error))?.id();
    let base = crate::validation::validated_oid(&stash.parent_oid)?;
    if tip == base {
        return Ok(true);
    }
    repo.graph_descendant_of(tip, base).map_err(|error| git_err(APPLY_RETURN, error))
}

fn apply_pending_switch_return(
    repo_path: &str,
    branch_name: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Option<SwitchReturnOutcome>, Error> {
    let repo = open_repository(repo_path)?;
    let markers = read_switch_return_markers(&repo)?;
    let Some(stash_oid) = markers.by_branch.get(branch_name).cloned() else {
        return Ok(None);
    };
    let oid = crate::validation::validated_oid(&stash_oid)?;
    let Some(stash) = find_stash_entry(repo_path, oid)? else {
        clear_switch_return(&repo, branch_name)?;
        return Ok(Some(SwitchReturnOutcome { stash_oid, status: SwitchReturnStatus::Kept }));
    };
    if !branch_tip_descends_from_stash_base(&repo, branch_name, &stash)? {
        clear_switch_return(&repo, branch_name)?;
        return Ok(Some(SwitchReturnOutcome { stash_oid, status: SwitchReturnStatus::Kept }));
    }
    drop(repo);
    let result = restore_stash(repo_path, &stash, environment)?;
    let repo = open_repository(repo_path)?;
    clear_switch_return(&repo, branch_name)?;
    let status = match result {
        RestoreStashResult::Applied => SwitchReturnStatus::Applied,
        RestoreStashResult::AppliedEntryKept => SwitchReturnStatus::AppliedEntryKept,
        RestoreStashResult::Kept => SwitchReturnStatus::Kept,
    };
    Ok(Some(SwitchReturnOutcome { stash_oid, status }))
}
