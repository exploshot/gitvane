use crate::branch_hygiene::landed_note;
use crate::checkout_filters::require_unfiltered_checkout;
use crate::open_change::OpenChange;
use crate::ref_transaction::transaction;
use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{
    Branch, BranchType, CheckoutNotificationType, Commit, ConfigLevel, DiffOptions, ErrorCode,
    Index, Oid, ReferenceType, Repository, build::CheckoutBuilder,
};
use shared_errors::{CheckoutFilterRefusal::Libgit2Checkout, Error};
use shared_types::{
    BranchCreateRequest, BranchDeleteRequest, CheckoutOutcome, CheckoutRequest, ContextTargetState,
    WorktreeUnavailableReason,
};

use crate::{
    branch_hygiene::BRANCH_HYGIENE_MAX_WALK_COMMITS,
    discard::replaced_by_folded_name,
    merge_cleanup::{SubmoduleStatus, linked_worktree_has_changes},
    ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX},
    repository::{git_err, open_repository},
    sequence_state::repository_operation_in_progress,
    validation::{local_branch_name_is_valid, validated_oid},
    worktrees::list_worktrees,
};

const CHECKOUT: &str = "checkout";
pub(crate) const CHECKOUT_REFUSED: &str = "checkout_refused";
const CREATE: &str = "create_branch";
const DELETE: &str = "delete_branch";
const INSPECT_CONTEXT_TARGET: &str = "inspect_context_target";
const UNMERGED_BRANCHES: &str = "unmerged_branches";
const UNMERGED_CHECKPOINT_INTERVAL: usize = 4096;
const STALE_BRANCH: &str = "branch tip changed since the menu opened";
const INVALID_BRANCH: &str = "invalid local branch name";
const INVALID_REMOTE: &str = "remote-tracking branch must identify a concrete branch";
const INVALID_STATE: &str =
    "branch mutation requires a repository without an operation in progress";
pub(crate) const BRANCH_EXISTS: &str = "branch already exists";
const UNMERGED_BRANCH: &str = "is not merged into HEAD, its upstream or any remote branch";
const UNKNOWN_MERGE: &str = "may or may not be merged; the history is too long to check";
const KEEP_OR_FORCE: &str =
    "Merge it into the current branch first, or force the deletion to discard its commits";
const NON_UTF8_REMOTE: &str = "remote name is not UTF-8";
const WORKTREE_REQUIRED: &str = "checkout requires a working directory";
const OCCUPIED_BRANCH: &str = "branch is checked out in another worktree";
const WORKTREE_STATE_UNVERIFIED: &str = "worktree reservation state could not be verified";
const HEAD_REVISION: &str = "HEAD";
const HEAD_REVISION_ALIAS: &str = "@";
const UNTRACKED_FILES_REPLACED: &str = "untracked files would be replaced";
const DIRTY_WORKTREE: &str = "checkout requires a clean worktree";

pub(crate) fn reason_text(reason: WorktreeUnavailableReason) -> &'static str {
    match reason {
        WorktreeUnavailableReason::PermissionDenied => "the worktree is not accessible",
        WorktreeUnavailableReason::Missing => "the worktree directory is missing",
        WorktreeUnavailableReason::InvalidRepository => "the worktree is not a valid repository",
    }
}

pub fn checkout_commit(
    repo_path: &str,
    commit_oid: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<CheckoutOutcome, Error> {
    let repo = open_repository(repo_path)?;
    require_clean_operation(&repo)?;
    if repo.workdir().is_none() {
        return Err(Error::Validation { reason: WORKTREE_REQUIRED.into() });
    }
    if linked_worktree_has_changes(&repo, environment, false, SubmoduleStatus::Include)? {
        return Err(Error::Git { operation: CHECKOUT_REFUSED, detail: DIRTY_WORKTREE.into() });
    }
    let oid = validated_oid(commit_oid)?;
    let commit = repo.find_commit(oid).map_err(|err| git_err(CHECKOUT, err))?;
    let old_oid = checkout_head_oid(&repo)?;
    let change = OpenChange::begin(CHECKOUT)?;
    safe_checkout(&repo, commit.as_object(), commit_oid, environment)?;
    repo.set_head_detached(oid).map_err(|err| git_err(CHECKOUT, err))?;
    change.complete();
    run_post_checkout_hook(&repo, old_oid, oid, environment)?;
    Ok(CheckoutOutcome { head_oid: Some(oid.to_string()), branch_name: None, refusal_reason: None })
}

pub fn checkout_branch(
    repo_path: &str,
    request: &CheckoutRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<CheckoutOutcome, Error> {
    let repo = open_repository(repo_path)?;
    require_clean_operation(&repo)?;
    if matches!(request.target.as_str(), HEAD_REVISION | HEAD_REVISION_ALIAS)
        && !repo.head_detached().map_err(|err| git_err(CHECKOUT, err))?
    {
        let head = repo.head().map_err(|err| git_err(CHECKOUT, err))?;
        let branch_name = head.shorthand().map_err(|err| git_err(CHECKOUT, err))?.to_owned();
        let commit = head.peel_to_commit().map_err(|err| git_err(CHECKOUT, err))?;
        return Ok(CheckoutOutcome {
            head_oid: Some(commit.id().to_string()),
            branch_name: Some(branch_name),
            refusal_reason: None,
        });
    }
    let Some((branch, remote)) = resolve_branch(&repo, &request.target)? else {
        let oid = crate::revision::resolve_revision(repo_path, &request.target)?;
        let commit =
            repo.find_commit(validated_oid(&oid)?).map_err(|err| git_err(CHECKOUT, err))?;
        let old_oid = checkout_head_oid(&repo)?;
        let change = OpenChange::begin(CHECKOUT)?;
        safe_checkout(&repo, commit.as_object(), &request.target, environment)?;
        repo.set_head_detached(commit.id()).map_err(|err| git_err(CHECKOUT, err))?;
        change.complete();
        run_post_checkout_hook(&repo, old_oid, commit.id(), environment)?;
        return Ok(CheckoutOutcome {
            head_oid: Some(oid),
            branch_name: None,
            refusal_reason: None,
        });
    };
    let commit = branch.get().peel_to_commit().map_err(|err| git_err(CHECKOUT, err))?;
    let branch_name = resolved_branch_name(&branch, &remote)?;
    let full_name = format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}");
    let reservation_lock = crate::checkout_reservations::lock(repo_path)?;
    require_available_worktree_branch(&repo, repo_path, &branch_name)?;
    crate::checkout_reservations::require_available(&repo, repo_path, &full_name)?;
    let old_oid = checkout_head_oid(&repo)?;
    let change = OpenChange::begin(CHECKOUT)?;
    let created = match remote {
        Some((local_name, upstream)) => {
            let mut local = crate::ref_transaction::create_branch(
                &repo,
                &local_name,
                commit.id(),
                environment,
            )?;
            if let Err(err) = local.set_upstream(Some(&upstream)) {
                return Err(rollback_created_branch(
                    &repo,
                    Some(&local),
                    environment,
                    git_err(CHECKOUT, err),
                ));
            }
            Some(local)
        }
        None => None,
    };
    if let Err(error) = safe_checkout(&repo, commit.as_object(), &request.target, environment) {
        return Err(rollback_created_branch(&repo, created.as_ref(), environment, error));
    }
    if let Err(error) = repo.set_head(&full_name) {
        return Err(rollback_created_branch(
            &repo,
            created.as_ref(),
            environment,
            git_err(CHECKOUT, error),
        ));
    }
    drop(reservation_lock);
    change.complete();
    run_post_checkout_hook(&repo, old_oid, commit.id(), environment)?;
    Ok(CheckoutOutcome {
        head_oid: Some(commit.id().to_string()),
        branch_name: Some(branch_name),
        refusal_reason: None,
    })
}

pub(crate) fn resolved_branch_name(
    branch: &Branch<'_>,
    remote: &Option<(String, String)>,
) -> Result<String, Error> {
    match remote {
        Some((local_name, _)) => Ok(local_name.clone()),
        None => Ok(branch
            .name()
            .map_err(|_| Error::Validation { reason: INVALID_BRANCH.into() })?
            .to_string()),
    }
}

fn rollback_created_branch(
    repo: &Repository,
    branch: Option<&git2::Branch<'_>>,
    environment: crate::GitEnvironmentPolicy,
    error: Error,
) -> Error {
    crate::worktrees::with_rollback(
        error,
        branch
            .map(|branch| crate::ref_transaction::delete_branch(repo, branch, environment))
            .transpose()
            .map(drop),
    )
}

fn checkout_head_oid(repo: &Repository) -> Result<git2::Oid, Error> {
    match repo.head() {
        Ok(head) => Ok(head.peel_to_commit().map_err(|err| git_err(CHECKOUT, err))?.id()),
        Err(err) if matches!(err.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => {
            crate::validation::repository_zero_oid(repo).map_err(|err| git_err(CHECKOUT, err))
        }
        Err(err) => Err(git_err(CHECKOUT, err)),
    }
}

fn run_post_checkout_hook(
    repo: &Repository,
    old_oid: git2::Oid,
    new_oid: git2::Oid,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(), Error> {
    let path =
        repo.workdir().ok_or_else(|| Error::Validation { reason: WORKTREE_REQUIRED.into() })?;
    crate::worktrees::run_post_checkout_hook(path, repo.path(), old_oid, new_oid, environment)
}

pub fn create_branch(
    repo_path: &str,
    request: &BranchCreateRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(), Error> {
    validate_branch_name(&request.branch_name)?;
    let repo = open_repository(repo_path)?;
    require_clean_operation(&repo)?;
    create_branch_at_revision(
        repo_path,
        &repo,
        &request.branch_name,
        &request.start_point,
        false,
        environment,
    )
}

pub(crate) fn create_branch_at_revision(
    repo_path: &str,
    repo: &Repository,
    branch_name: &str,
    start_point: &str,
    force: bool,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(), Error> {
    let start_oid = crate::revision::resolve_revision(repo_path, start_point)?;
    let oid = validated_oid(&start_oid)?;
    let commit = repo.find_commit(oid).map_err(|err| git_err(CREATE, err))?;
    if !force {
        return crate::ref_transaction::create_branch(repo, branch_name, oid, environment)
            .map(drop);
    }
    repo.branch(branch_name, &commit, force).map_err(|err| git_err(CREATE, err))?;
    Ok(())
}

pub fn delete_branch(
    repo_path: &str,
    request: &BranchDeleteRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(), Error> {
    validate_branch_name(&request.branch_name)?;
    let repo = open_repository(repo_path)?;
    require_clean_operation(&repo)?;
    let _reservation_lock = if request.expected_tip_oid.is_some() {
        Some(crate::checkout_reservations::lock(repo_path)?)
    } else {
        None
    };
    delete_branch_internal(
        repo_path,
        &repo,
        request,
        #[cfg(unix)]
        None,
        environment,
    )
}

pub(crate) fn delete_branch_after_worktree_removal(
    repo_path: &str,
    request: &BranchDeleteRequest,
    _reservation_lock: &std::fs::File,
    #[cfg(unix)] checkout: &Path,
    #[cfg(unix)] recovery: &crate::merge_cleanup::MergeCleanupRecovery,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(), Error> {
    validate_branch_name(&request.branch_name)?;
    let repo = open_repository(repo_path)?;
    require_clean_operation(&repo)?;
    crate::checkout_reservations::require_available(
        &repo,
        repo_path,
        &format!("{LOCAL_BRANCH_REF_PREFIX}{}", request.branch_name),
    )?;
    delete_branch_internal(
        repo_path,
        &repo,
        request,
        #[cfg(unix)]
        Some(WorktreeRemovalContext { checkout, recovery }),
        environment,
    )
}

#[cfg(unix)]
struct WorktreeRemovalContext<'a> {
    checkout: &'a Path,
    recovery: &'a crate::merge_cleanup::MergeCleanupRecovery,
}

fn delete_branch_internal(
    repo_path: &str,
    repo: &Repository,
    request: &BranchDeleteRequest,
    #[cfg(unix)] removal: Option<WorktreeRemovalContext<'_>>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(), Error> {
    let branch = local_branch(repo, &request.branch_name, DELETE)?;
    if let Some(expected_tip_oid) = &request.expected_tip_oid {
        let expected_tip = validated_oid(expected_tip_oid)?;
        if branch.get().target() != Some(expected_tip) {
            return Err(Error::BranchMutationRefused {
                branch_name: request.branch_name.clone(),
                detail: STALE_BRANCH.into(),
            });
        }
    }
    if !request.force {
        let (merged, _) = branch_merge_status(repo, &branch, DELETE)?;
        let doubt = match merged {
            Some(true) => None,
            Some(false) if landed_note(repo, &request.branch_name)?.is_some() => None,
            Some(false) => Some(UNMERGED_BRANCH),
            None => Some(UNKNOWN_MERGE),
        };
        if let Some(doubt) = doubt {
            return Err(Error::BranchMutationRefused {
                branch_name: request.branch_name.clone(),
                detail: format!("{} {doubt}. {KEEP_OR_FORCE}", request.branch_name),
            });
        }
    }
    let worktrees = list_worktrees(repo_path)?;
    #[cfg(unix)]
    let inspected_recovery = if removal.is_none()
        && worktrees.iter().any(|worktree| worktree.unavailable_reason.is_some())
    {
        crate::merge_cleanup::collect_merge_cleanup_recovery(repo, false)?
    } else {
        Default::default()
    };
    #[cfg(unix)]
    let recovery = removal.as_ref().map_or(&inspected_recovery, |context| context.recovery);
    for worktree in &worktrees {
        if let Some(reason) = &worktree.unavailable_reason {
            #[cfg(unix)]
            if *reason == WorktreeUnavailableReason::InvalidRepository
                && let Some(context) = &removal
                && crate::worktrees::cleanup_admin_reservation_is_unrelated(
                    repo,
                    Path::new(&worktree.path),
                    context.checkout,
                    &request.branch_name,
                )?
            {
                continue;
            }
            if worktree.branch_name.as_deref().is_some_and(|branch| branch != request.branch_name) {
                continue;
            }
            #[cfg(unix)]
            if *reason == WorktreeUnavailableReason::Missing
                && let Some(branch_name) = &worktree.branch_name
                && recovery.verifies_missing_checkout(
                    repo,
                    Path::new(&worktree.path),
                    branch_name,
                )?
            {
                continue;
            }
            #[cfg(unix)]
            if *reason == WorktreeUnavailableReason::Missing
                && worktree.branch_name.is_none()
                && recovery.permits_unrelated_missing_detached_checkout(
                    repo,
                    Path::new(&worktree.path),
                    &request.branch_name,
                    worktree.head_oid.is_some(),
                )?
            {
                continue;
            }
            return Err(Error::Git {
                operation: DELETE,
                detail: format!("{WORKTREE_STATE_UNVERIFIED}: {}", reason_text(*reason)),
            });
        }
    }
    crate::ref_transaction::refuse_branch_deletion(repo, &request.branch_name, |_| false).map_err(
        |error| match error {
            Error::WorktreeBranchCheckedOut { branch_name, worktree_path } => {
                let detail = format!(
                    "cannot delete branch '{branch_name}' used by worktree at '{worktree_path}'"
                );
                Error::BranchMutationRefused { branch_name, detail }
            }
            error => error,
        },
    )?;
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{}", request.branch_name);
    let mut transaction = transaction(repo, environment, DELETE)?;
    transaction.lock_ref(&branch_ref)?;
    let current = repo.find_reference(&branch_ref).map_err(|err| {
        if err.code() == ErrorCode::NotFound {
            Error::GitRefNotFound { operation: DELETE, git_ref: branch_ref.clone() }
        } else {
            git_err(DELETE, err)
        }
    })?;
    if current.target() != branch.get().target() {
        return Err(Error::BranchMutationRefused {
            branch_name: request.branch_name.clone(),
            detail: STALE_BRANCH.into(),
        });
    }
    transaction.remove(&branch_ref)?;
    transaction.finish()?;
    remove_branch_config(repo, &request.branch_name)
}

pub(crate) fn remove_branch_config(repo: &Repository, branch_name: &str) -> Result<(), Error> {
    let prefix = format!("branch.{branch_name}.");
    let mut config = repo
        .config()
        .and_then(|config| config.open_level(ConfigLevel::Local))
        .map_err(|err| git_err(DELETE, err))?;
    let mut names = Vec::new();
    let mut entries = config.entries(None).map_err(|err| git_err(DELETE, err))?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|err| git_err(DELETE, err))?;
        let name = String::from_utf8_lossy(entry.name_bytes());
        if name.strip_prefix(&prefix).is_some_and(|variable| !variable.contains('.')) {
            names.push(name.into_owned());
        }
    }
    drop(entries);
    for name in names {
        config.remove_multivar(&name, ".*").map_err(|err| git_err(DELETE, err))?;
    }
    Ok(())
}

pub fn inspect_context_target(
    repo_path: &str,
    commit_oid: &str,
    branch_name: Option<&str>,
) -> Result<ContextTargetState, Error> {
    let repo = open_repository(repo_path)?;
    let oid = validated_oid(commit_oid)?;
    let commit = repo.find_commit(oid).map_err(|err| git_err(INSPECT_CONTEXT_TARGET, err))?;
    let (branch_merged, branch_merge_target, branch_checked_out) = if let Some(name) = branch_name {
        validate_branch_name(name)?;
        let branch = local_branch(&repo, name, INSPECT_CONTEXT_TARGET)?;
        if branch.get().target() != Some(oid) {
            return Err(Error::BranchMutationRefused {
                branch_name: name.to_owned(),
                detail: STALE_BRANCH.into(),
            });
        }
        let (merged, merge_target) = branch_merge_status(&repo, &branch, INSPECT_CONTEXT_TARGET)?;
        let worktrees = list_worktrees(repo_path)?;
        let occupied = if worktrees.iter().any(|tree| tree.branch_name.as_deref() == Some(name)) {
            Some(true)
        } else if worktrees.iter().any(|tree| tree.unavailable_reason.is_some()) {
            None
        } else {
            Some(false)
        };
        (merged, Some(merge_target), occupied)
    } else {
        (None, None, None)
    };
    let head = match repo.head() {
        Ok(head) if head.is_branch() => Some(head),
        Ok(_) => None,
        Err(err) if matches!(err.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
        Err(err) => return Err(git_err(INSPECT_CONTEXT_TARGET, err)),
    };
    let (rewrite_reachable, interactive_rebase_range, replay_blocked) = if let Some(head) = head {
        let head_oid =
            head.peel_to_commit().map_err(|err| git_err(INSPECT_CONTEXT_TARGET, err))?.id();
        let reachable = head_oid == oid
            || repo
                .graph_descendant_of(head_oid, oid)
                .map_err(|err| git_err(INSPECT_CONTEXT_TARGET, err))?;
        let range_available = head_oid != oid && reachable;
        let replay_blocked = if head_oid != oid {
            let mut walk = repo.revwalk().map_err(|err| git_err(INSPECT_CONTEXT_TARGET, err))?;
            walk.push(head_oid).map_err(|err| git_err(INSPECT_CONTEXT_TARGET, err))?;
            walk.hide(oid).map_err(|err| git_err(INSPECT_CONTEXT_TARGET, err))?;
            let mut blocked = false;
            for range_oid in walk {
                let range_oid = range_oid.map_err(|err| git_err(INSPECT_CONTEXT_TARGET, err))?;
                if repo
                    .find_commit(range_oid)
                    .map_err(|err| git_err(INSPECT_CONTEXT_TARGET, err))?
                    .parent_count()
                    > 1
                {
                    blocked = true;
                    break;
                }
            }
            blocked
        } else {
            false
        };
        (reachable, range_available, replay_blocked)
    } else {
        (false, false, false)
    };
    let parent = if commit.parent_count() > 0 {
        Some(commit.parent(0).map_err(|err| git_err(INSPECT_CONTEXT_TARGET, err))?)
    } else {
        None
    };
    let on_remote = move_target_on_remote(repo_path, &repo, oid, parent.as_ref().map(Commit::id))?;
    Ok(ContextTargetState {
        rewrite_reachable,
        interactive_rebase_range,
        replay_blocked,
        has_parent: parent.is_some(),
        has_older_neighbor: parent.is_some_and(|older| older.parent_count() > 0),
        branch_merged,
        branch_merge_target,
        branch_checked_out,
        on_remote,
    })
}

fn move_target_on_remote(
    repo_path: &str,
    repo: &Repository,
    commit_oid: Oid,
    parent_oid: Option<Oid>,
) -> Result<Option<bool>, Error> {
    let mut refs = crate::branches::list_branch_refs(repo_path)?;
    let mut incomplete = false;
    refs.retain(|branch| {
        if !matches!(branch.kind, shared_types::RefKind::RemoteBranch) {
            return false;
        }
        let resolved = crate::validation::parse_repository_oid(repo, &branch.target_sha)
            .ok()
            .is_some_and(|oid| repo.find_commit(oid).is_ok());
        incomplete |= !resolved;
        resolved
    });
    if refs.is_empty() {
        return Ok((!incomplete).then_some(false));
    }
    let unpublished =
        crate::branch_containment::unpublished_commits(repo_path, &refs, &commit_oid.to_string())?;
    let published =
        std::iter::once(commit_oid).chain(parent_oid).any(|oid| !unpublished.contains(&oid));
    Ok(if published { Some(true) } else { (!incomplete).then_some(false) })
}

fn local_branch<'repo>(
    repo: &'repo Repository,
    name: &str,
    operation: &'static str,
) -> Result<Branch<'repo>, Error> {
    repo.find_branch(name, BranchType::Local).map_err(|err| {
        if err.code() == ErrorCode::NotFound {
            Error::GitRefNotFound { operation, git_ref: format!("{LOCAL_BRANCH_REF_PREFIX}{name}") }
        } else {
            git_err(operation, err)
        }
    })
}

fn upstream_target(
    branch: &Branch<'_>,
    operation: &'static str,
) -> Result<Option<(Oid, String)>, Error> {
    let upstream = match branch.upstream() {
        Ok(upstream) => upstream,
        Err(err) if err.code() == ErrorCode::NotFound => return Ok(None),
        Err(err) => return Err(git_err(operation, err)),
    };
    let name = upstream.get().name().map_err(|err| git_err(operation, err))?.to_owned();
    let target = upstream.get().peel_to_commit().map_err(|err| git_err(operation, err))?;
    Ok(Some((target.id(), name)))
}

fn shared_merge_targets(
    repo: &Repository,
    operation: &'static str,
) -> Result<Vec<(Oid, String)>, Error> {
    let mut targets = Vec::new();
    match repo.head() {
        Ok(head) => {
            let target = head.peel_to_commit().map_err(|err| git_err(operation, err))?;
            targets.push((target.id(), HEAD_REVISION.to_owned()));
        }
        Err(err) if matches!(err.code(), ErrorCode::NotFound | ErrorCode::UnbornBranch) => {}
        Err(err) => return Err(git_err(operation, err)),
    }
    for remote in repo.branches(Some(BranchType::Remote)).map_err(|err| git_err(operation, err))? {
        let (remote, _) = remote.map_err(|err| git_err(operation, err))?;
        if remote.get().kind() != Some(ReferenceType::Direct) {
            continue;
        }
        let target = remote.get().peel_to_commit().map_err(|err| git_err(operation, err))?;
        let name = remote.get().name().map_err(|err| git_err(operation, err))?.to_owned();
        targets.push((target.id(), name));
    }
    Ok(targets)
}

pub fn unmerged_branches(
    repo_path: &str,
    names: &[String],
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<String>, Error> {
    let failed = |err| git_err(UNMERGED_BRANCHES, err);
    let repo = open_repository(repo_path)?;
    let targets = shared_merge_targets(&repo, UNMERGED_BRANCHES)?;
    let mut tips = Vec::with_capacity(names.len());
    for name in names {
        validate_branch_name(name)?;
        let branch = local_branch(&repo, name, UNMERGED_BRANCHES)?;
        let tip = branch.get().peel_to_commit().map_err(failed)?.id();
        tips.push((name, branch, tip));
    }
    let mut unreached: HashSet<Oid> = tips.iter().map(|(_, _, tip)| *tip).collect();
    if !targets.is_empty() {
        checkpoint()?;
        let mut walk = repo.revwalk().map_err(failed)?;
        for (target, _) in &targets {
            walk.push(*target).map_err(failed)?;
        }
        for (visited, id) in walk.enumerate() {
            if visited == BRANCH_HYGIENE_MAX_WALK_COMMITS || unreached.is_empty() {
                break;
            }
            if visited.is_multiple_of(UNMERGED_CHECKPOINT_INTERVAL) {
                checkpoint()?;
            }
            unreached.remove(&id.map_err(failed)?);
        }
    }
    let mut unmerged = Vec::new();
    for (name, branch, tip) in tips {
        if !unreached.contains(&tip) {
            continue;
        }
        let in_upstream = match upstream_target(&branch, UNMERGED_BRANCHES)? {
            Some((target, _)) => {
                target == tip || repo.graph_descendant_of(target, tip).map_err(failed)?
            }
            None => false,
        };
        checkpoint()?;
        if !in_upstream && landed_note(&repo, name)?.is_none() {
            unmerged.push(name.clone());
        }
    }
    Ok(unmerged)
}

pub(crate) fn branch_merge_status(
    repo: &Repository,
    branch: &Branch<'_>,
    operation: &'static str,
) -> Result<(Option<bool>, String), Error> {
    let upstream = upstream_target(branch, operation)?;
    let tip = branch.get().peel_to_commit().map_err(|err| git_err(operation, err))?;
    let fallback_name =
        upstream.as_ref().map_or_else(|| HEAD_REVISION.to_owned(), |(_, name)| name.clone());
    let mut candidates: Vec<(Oid, String)> = upstream.into_iter().collect();
    candidates.extend(shared_merge_targets(repo, operation)?);
    merge_status(repo, tip.id(), &candidates, fallback_name, operation)
}

pub(crate) fn remote_branch_merge_status(
    repo: &Repository,
    tip: Oid,
    deleted_ref: &str,
    operation: &'static str,
) -> Result<Option<bool>, Error> {
    let mut candidates = shared_merge_targets(repo, operation)?;
    candidates.retain(|(_, name)| name != deleted_ref);
    let (merged, _) = merge_status(repo, tip, &candidates, HEAD_REVISION.to_owned(), operation)?;
    Ok(merged)
}

fn merge_status(
    repo: &Repository,
    tip: Oid,
    candidates: &[(Oid, String)],
    fallback_name: String,
    operation: &'static str,
) -> Result<(Option<bool>, String), Error> {
    if let Some((_, name)) = candidates.iter().find(|(target, _)| *target == tip) {
        return Ok((Some(true), name.clone()));
    }
    if candidates.is_empty() {
        return Ok((Some(false), fallback_name));
    }
    let mut walk = repo.revwalk().map_err(|err| git_err(operation, err))?;
    for (target, _) in candidates {
        walk.push(*target).map_err(|err| git_err(operation, err))?;
    }
    for (visited, id) in walk.enumerate() {
        if visited == BRANCH_HYGIENE_MAX_WALK_COMMITS {
            return Ok((None, fallback_name));
        }
        if id.map_err(|err| git_err(operation, err))? == tip {
            return Ok((Some(true), fallback_name));
        }
    }
    Ok((Some(false), fallback_name))
}

fn validate_branch_name(name: &str) -> Result<(), Error> {
    if !local_branch_name_is_valid(name).map_err(|err| git_err(CREATE, err))? {
        return Err(Error::Validation { reason: INVALID_BRANCH.into() });
    }
    Ok(())
}

pub(crate) fn require_clean_operation(repo: &Repository) -> Result<(), Error> {
    if repository_operation_in_progress(repo)? {
        return Err(Error::Validation { reason: INVALID_STATE.into() });
    }
    Ok(())
}

pub(crate) type ResolvedBranch<'repo> = (Branch<'repo>, Option<(String, String)>);

pub(crate) fn resolve_branch<'repo>(
    repo: &'repo Repository,
    target: &str,
) -> Result<Option<ResolvedBranch<'repo>>, Error> {
    if let Some(name) = target.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
        validate_branch_name(name)?;
        let branch = repo.find_branch(name, BranchType::Local).map_err(|err| {
            if err.code() == ErrorCode::NotFound {
                Error::GitRefNotFound { operation: CHECKOUT, git_ref: target.to_owned() }
            } else {
                git_err(CHECKOUT, err)
            }
        })?;
        return Ok(Some((branch, None)));
    }
    let remote_name = if let Some(name) = target.strip_prefix(REMOTE_BRANCH_REF_PREFIX) {
        name
    } else {
        if !local_branch_name_is_valid(target).map_err(|err| git_err(CHECKOUT, err))? {
            return Ok(None);
        }
        match repo.find_branch(target, BranchType::Local) {
            Ok(branch) => return Ok(Some((branch, None))),
            Err(err) if err.code() == ErrorCode::NotFound => {}
            Err(err) => return Err(git_err(CHECKOUT, err)),
        }
        target
    };
    let branch = match repo.find_branch(remote_name, BranchType::Remote) {
        Ok(branch) => branch,
        Err(err) if err.code() == ErrorCode::NotFound => return Ok(None),
        Err(err) => return Err(git_err(CHECKOUT, err)),
    };
    if branch.get().symbolic_target().map_err(|err| git_err(CHECKOUT, err))?.is_some() {
        return Err(Error::Validation { reason: INVALID_REMOTE.into() });
    }
    let full_name = format!("{REMOTE_BRANCH_REF_PREFIX}{remote_name}");
    let remote = repo.branch_remote_name(&full_name).map_err(|err| git_err(CHECKOUT, err))?;
    let remote =
        remote.as_str().map_err(|_| Error::Validation { reason: NON_UTF8_REMOTE.into() })?;
    let prefix = format!("{remote}/");
    let local = remote_name
        .strip_prefix(&prefix)
        .ok_or_else(|| Error::Validation { reason: INVALID_REMOTE.into() })?;
    validate_branch_name(local)?;
    Ok(Some((branch, Some((local.to_string(), remote_name.to_string())))))
}

// see NGG-4366
pub(crate) fn other_worktree_for_branch(
    repo: &Repository,
    repo_path: &str,
    branch_name: &str,
) -> Result<Option<String>, Error> {
    let current =
        repo.workdir().ok_or_else(|| Error::Validation { reason: WORKTREE_REQUIRED.into() })?;
    let current = current.canonicalize().map_err(|err| Error::Repo {
        operation: CHECKOUT,
        path: Some(current.to_path_buf()),
        detail: err.to_string(),
    })?;
    let worktrees = list_worktrees(repo_path).map_err(|err| Error::Git {
        operation: CHECKOUT_REFUSED,
        detail: format!("{WORKTREE_STATE_UNVERIFIED}: {err}"),
    })?;
    for worktree in worktrees {
        if worktree.branch_name.as_deref() == Some(branch_name)
            && Path::new(&worktree.path) != current.as_path()
        {
            return Ok(Some(worktree.path));
        }
    }
    Ok(None)
}

fn require_available_worktree_branch(
    repo: &Repository,
    repo_path: &str,
    branch_name: &str,
) -> Result<(), Error> {
    match other_worktree_for_branch(repo, repo_path, branch_name)? {
        Some(path) => Err(Error::Git {
            operation: CHECKOUT_REFUSED,
            detail: format!("{OCCUPIED_BRANCH}: {branch_name} ({path})"),
        }),
        None => Ok(()),
    }
}

pub(crate) fn folded_names_replaced(
    repo: &Repository,
    object: Option<&git2::Object<'_>>,
    index: Option<&Index>,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    if repo.workdir().is_none() {
        return Ok(BTreeSet::new());
    }
    let failed = |err| git_err(CHECKOUT, err);
    let current = repo.index().map_err(failed)?;
    let diff = match (index, object) {
        (Some(index), _) => repo.diff_index_to_index(&current, index, None),
        (None, object) => {
            let tree = match object {
                Some(object) => match object.peel_to_tree() {
                    Ok(tree) => tree,
                    Err(err) => {
                        return Err(crate::promisor::object_lookup_error(
                            repo,
                            object.id(),
                            CHECKOUT,
                            err,
                        )?);
                    }
                },
                None => match repo.head() {
                    Ok(head) => head.peel_to_tree().map_err(failed)?,
                    Err(err)
                        if matches!(err.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) =>
                    {
                        return Ok(BTreeSet::new());
                    }
                    Err(err) => return Err(failed(err)),
                },
            };
            let mut options = DiffOptions::new();
            options.reverse(true);
            repo.diff_tree_to_index(Some(&tree), Some(&current), Some(&mut options))
        }
    }
    .map_err(failed)?;
    replaced_by_folded_name(repo, &diff)
}

pub(crate) fn require_no_folded_names_replaced(
    repo: &Repository,
    object: Option<&git2::Object<'_>>,
    index: Option<&Index>,
    checkout: Option<&CheckoutBuilder<'_>>,
) -> Result<(), Error> {
    let mut replaced = folded_names_replaced(repo, object, index)?;
    if let Some(paths) = checkout.and_then(CheckoutBuilder::literal_paths) {
        replaced.retain(|file| {
            let file = Path::new(OsStr::from_bytes(file));
            paths.iter().any(|written| {
                let written = Path::new(OsStr::from_bytes(written.as_bytes()));
                file.starts_with(written) || written.starts_with(file)
            })
        });
    }
    if replaced.is_empty() {
        return Ok(());
    }
    let paths: Vec<_> = replaced.iter().map(|path| String::from_utf8_lossy(path)).collect();
    Err(Error::Git {
        operation: CHECKOUT_REFUSED,
        detail: format!("{paths:?}: {UNTRACKED_FILES_REPLACED}"),
    })
}

pub(crate) fn safe_checkout(
    repo: &Repository,
    object: &git2::Object<'_>,
    target: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(), Error> {
    crate::promisor::attach(repo, environment)?;
    let tree = match object.peel_to_tree() {
        Ok(tree) => tree,
        Err(err) => {
            return Err(crate::promisor::object_lookup_error(repo, object.id(), CHECKOUT, err)?);
        }
    };
    crate::promisor::prepare_checkout(repo, environment, &tree)?;
    let _change = OpenChange::begin(CHECKOUT)?;
    let index = repo.index().map_err(|err| git_err(CHECKOUT, err))?;
    let sparse = crate::status::SparsePatterns::read(repo, &index)?;
    if sparse.is_configured() && !crate::checkout_filters::requires_filters(repo, object)? {
        let from_tree = match repo.head() {
            Ok(head) => Some(head.peel_to_tree().map_err(|err| git_err(CHECKOUT, err))?),
            Err(err) if matches!(err.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
            Err(err) => return Err(git_err(CHECKOUT, err)),
        };
        let diff = repo
            .diff_tree_to_tree(from_tree.as_ref(), Some(&tree), None)
            .map_err(|err| git_err(CHECKOUT, err))?;
        let touched = crate::reset::diff_paths(&diff);
        if !crate::tree_switch::governs_attributes_outside_cone(&sparse, &touched) {
            crate::tree_switch::refuse_dirty_sparse_exclusions(
                repo,
                environment,
                &sparse,
                &touched,
            )?;
            return sparse_safe_checkout(repo, &sparse, &tree);
        }
    }
    drop(index);
    let mut paths = Vec::new();
    let mut checkout = CheckoutBuilder::new();
    checkout.safe().overwrite_ignored(false).notify_on(CheckoutNotificationType::CONFLICT);
    checkout.notify(|_, path, _, _, _| {
        if let Some(path) = path {
            paths.push(path.to_path_buf());
        }
        true
    });
    let result = match require_unfiltered_checkout(repo, Some(object), None, &checkout) {
        Err(Error::CheckoutFilterUnavailable { reason: Libgit2Checkout, .. }) => {
            return crate::checkout_filters::materialize(repo, object, environment);
        }
        result => result?,
    }
    .checkout_tree(object, Some(&mut checkout));
    drop(checkout);
    if result.is_err() && crate::checkout_filters::conflicts_are_unmodified(repo, &paths)? {
        return crate::checkout_filters::materialize(repo, object, environment);
    }
    result.map_err(|err| {
        if err.code() == ErrorCode::Conflict || !paths.is_empty() {
            Error::Git {
                operation: CHECKOUT_REFUSED,
                detail: format!("{target}: {paths:?}: {}", err.message()),
            }
        } else {
            git_err(CHECKOUT, err)
        }
    })
}

fn sparse_safe_checkout(
    repo: &Repository,
    sparse: &crate::status::SparsePatterns,
    tree: &git2::Tree<'_>,
) -> Result<(), Error> {
    let from_tree = match repo.head() {
        Ok(head) => Some(head.peel_to_tree().map_err(|err| git_err(CHECKOUT, err))?),
        Err(err) if matches!(err.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
        Err(err) => return Err(git_err(CHECKOUT, err)),
    };
    let diff = repo
        .diff_tree_to_tree(from_tree.as_ref(), Some(tree), None)
        .map_err(|err| git_err(CHECKOUT, err))?;
    let touched = crate::reset::diff_paths(&diff);
    let (included, excluded) = crate::tree_switch::sparse_split(
        sparse,
        tree,
        &touched,
        &std::collections::BTreeSet::new(),
    )?;
    crate::tree_switch::run_safe_checkout(
        repo,
        from_tree.as_ref(),
        tree,
        &included,
        true,
        crate::tree_switch::IgnoredFiles::Keep,
    )?;
    crate::tree_switch::apply_sparse_entries(repo, &excluded)?;
    Ok(())
}
