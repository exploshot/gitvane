use git2::{build::CheckoutBuilder, ErrorCode, Oid, Repository, RepositoryState, StatusOptions};
use shared_errors::Error;
use shared_types::{
    FetchRequest, PullOutcome, PullPolicy, PullRefusalReason, PullRequest, PullStatus,
    RebaseExecution,
};

use crate::{
    credentials::CredentialSource,
    merge::{abort_merge, fast_forward_merge, start_merge},
    native_rebase::{abort_native_rebase, run_native_rebase, run_native_rebase_autostash},
    rebase::execute_pull_fast_forward,
    ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX},
    remotes::fetch_remote_cancellable,
    repository::{git_err, open_repository},
};

const PULL: &str = "pull";
const INVALID_UPSTREAM: &str = "pull requires a named remote and a concrete branch upstream";
const INVALID_UTF8: &str = "pull reference is not UTF-8";
const APPLIED_COUNT_OVERFLOW: &str = "pull rebase applied commit count exceeds the supported range";
const PULL_REBASE_CONFIG: &str = "pull.rebase";
const BRANCH_REBASE_CONFIG_SUFFIX: &str = ".rebase";
const PULL_FF_CONFIG: &str = "pull.ff";
const FF_ONLY: &str = "only";

#[derive(PartialEq, Eq)]
enum PullFastForward {
    Default,
    Only,
    Never,
}

fn configured_pull_ff(repo: &Repository) -> Result<PullFastForward, Error> {
    let config = repo.config().map_err(|error| git_err(PULL, error))?;
    match config.get_string(PULL_FF_CONFIG) {
        Ok(value) if value == FF_ONLY => Ok(PullFastForward::Only),
        Ok(_) => {
            let enabled = config.get_bool(PULL_FF_CONFIG).map_err(|error| git_err(PULL, error))?;
            if enabled {
                Ok(PullFastForward::Default)
            } else {
                Ok(PullFastForward::Never)
            }
        }
        Err(error) if error.code() == ErrorCode::NotFound => Ok(PullFastForward::Default),
        Err(error) => Err(git_err(PULL, error)),
    }
}

pub fn configured_pull_policy(repo_path: &str) -> Result<Option<PullPolicy>, Error> {
    let repo = open_repository(repo_path)?;
    let config = repo.config().map_err(|error| git_err(PULL, error))?;
    let ff = configured_pull_ff(&repo)?;
    if ff == PullFastForward::Only {
        return Ok(Some(PullPolicy::FastForwardOnly));
    }
    let head = repo.head().map_err(|error| git_err(PULL, error))?;
    if head.is_branch() {
        let branch = head.shorthand().map_err(|_| validation(INVALID_UTF8))?;
        let key = format!("branch.{branch}{BRANCH_REBASE_CONFIG_SUFFIX}");
        match config.get_bool(&key) {
            Ok(true) => return Ok(Some(PullPolicy::Rebase)),
            Ok(false) => return Ok(Some(PullPolicy::Merge)),
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(PULL, error)),
        }
    }
    match config.get_bool(PULL_REBASE_CONFIG) {
        Ok(true) => Ok(Some(PullPolicy::Rebase)),
        Ok(false) => Ok(Some(PullPolicy::Merge)),
        Err(error) if error.code() == ErrorCode::NotFound && ff == PullFastForward::Never => {
            Ok(Some(PullPolicy::Merge))
        }
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(PULL, error)),
    }
}

pub fn pull_remote_name(repo_path: &str) -> Result<Option<String>, Error> {
    let repo = open_repository(repo_path)?;
    let head = repo.head().map_err(|err| git_err(PULL, err))?;
    if !head.is_branch() {
        return Ok(None);
    }
    let branch_ref = head.name().map_err(|_| validation(INVALID_UTF8))?;
    match repo.branch_upstream_remote(branch_ref) {
        Ok(remote) => Ok(Some(remote.as_str().map_err(|_| validation(INVALID_UTF8))?.to_owned())),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(None),
        Err(err) => Err(git_err(PULL, err)),
    }
}

pub fn pull_branch(
    repo_path: &str,
    request: &PullRequest,
    source: &dyn CredentialSource,
    cancelled: &dyn Fn() -> bool,
) -> Result<PullOutcome, Error> {
    pull_branch_with_conflict_policy(repo_path, request, source, cancelled, false)
}

pub fn pull_branch_aborting_conflicts(
    repo_path: &str,
    request: &PullRequest,
    source: &dyn CredentialSource,
    cancelled: &dyn Fn() -> bool,
) -> Result<PullOutcome, Error> {
    pull_branch_with_conflict_policy(repo_path, request, source, cancelled, true)
}

fn pull_branch_with_conflict_policy(
    repo_path: &str,
    request: &PullRequest,
    source: &dyn CredentialSource,
    cancelled: &dyn Fn() -> bool,
    abort_conflicts: bool,
) -> Result<PullOutcome, Error> {
    let repo = open_repository(repo_path)?;
    let mut outcome = PullOutcome {
        branch_name: None,
        remote_name: None,
        upstream_ref: None,
        previous_oid: None,
        target_oid: None,
        head_oid: None,
        status: PullStatus::UpToDate,
        refusal_reason: None,
        rebase: None,
    };
    if cancelled() {
        outcome.status = PullStatus::Cancelled;
        return Ok(outcome);
    }
    let head = repo.head().map_err(|err| git_err(PULL, err))?;
    let previous = head.peel_to_commit().map_err(|err| git_err(PULL, err))?.id();
    outcome.previous_oid = Some(previous.to_string());
    outcome.head_oid = outcome.previous_oid.clone();
    if !head.is_branch() {
        return Ok(refused(outcome, PullRefusalReason::DetachedHead));
    }
    let branch_ref = head.name().map_err(|_| validation(INVALID_UTF8))?.to_string();
    let branch_name = branch_ref
        .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
        .ok_or_else(|| validation(INVALID_UPSTREAM))?;
    outcome.branch_name = Some(branch_name.to_string());
    if repo.state() != RepositoryState::Clean {
        return Ok(refused(outcome, PullRefusalReason::OperationInProgress));
    }
    let remote_name = match repo.branch_upstream_remote(&branch_ref) {
        Ok(name) => name.as_str().map_err(|_| validation(INVALID_UTF8))?.to_string(),
        Err(err) if err.code() == ErrorCode::NotFound => {
            return Ok(refused(outcome, PullRefusalReason::MissingUpstream))
        }
        Err(err) => return Err(git_err(PULL, err)),
    };
    let merge_ref = match repo.branch_upstream_merge(&branch_ref) {
        Ok(name) => name.as_str().map_err(|_| validation(INVALID_UTF8))?.to_string(),
        Err(err) if err.code() == ErrorCode::NotFound => {
            return Ok(refused(outcome, PullRefusalReason::MissingUpstream))
        }
        Err(err) => return Err(git_err(PULL, err)),
    };
    if remote_name == "."
        || !merge_ref.starts_with(LOCAL_BRANCH_REF_PREFIX)
        || !git2::Reference::is_valid_name(&merge_ref)
    {
        return Err(validation(INVALID_UPSTREAM));
    }
    let remote = repo.find_remote(&remote_name).map_err(|err| git_err(PULL, err))?;
    let tracking = remote
        .refspecs()
        .filter(|spec| spec.direction() == git2::Direction::Fetch)
        .find(|spec| spec.src_matches(&merge_ref))
        .ok_or_else(|| validation(INVALID_UPSTREAM))?
        .transform(&merge_ref)
        .map_err(|err| git_err(PULL, err))?;
    let tracking = tracking.as_str().map_err(|_| validation(INVALID_UTF8))?.to_string();
    if !tracking.starts_with(REMOTE_BRANCH_REF_PREFIX) {
        return Err(validation(INVALID_UPSTREAM));
    }
    let refspecs = remote
        .refspecs()
        .filter(|spec| spec.direction() == git2::Direction::Fetch)
        .map(|spec| spec.str().map(str::to_owned).map_err(|err| git_err(PULL, err)))
        .collect::<Result<Vec<_>, _>>()?;
    outcome.remote_name = Some(remote_name.clone());
    outcome.upstream_ref = Some(tracking.clone());
    let fetch = FetchRequest { remote_name, refspecs, prune: false, download_tags: true };
    if !fetch_remote_cancellable(repo_path, &fetch, source, cancelled)? {
        outcome.status = PullStatus::Cancelled;
        return Ok(outcome);
    }
    let target = repo
        .find_reference(&tracking)
        .map_err(|err| git_err(PULL, err))?
        .peel_to_commit()
        .map_err(|err| git_err(PULL, err))?;
    outcome.target_oid = Some(target.id().to_string());
    if cancelled() {
        outcome.status = PullStatus::Cancelled;
        return Ok(outcome);
    }
    if !head_matches(&repo, &branch_ref, previous)? {
        return Ok(refused(outcome, PullRefusalReason::HeadChanged));
    }
    if repo.state() != RepositoryState::Clean {
        return Ok(refused(outcome, PullRefusalReason::OperationInProgress));
    }
    let has_local_changes = dirty(&repo)?;
    if target.id() == previous
        || repo.graph_descendant_of(previous, target.id()).map_err(|err| git_err(PULL, err))?
    {
        return Ok(outcome);
    }
    let no_ff =
        request.policy == PullPolicy::Merge && configured_pull_ff(&repo)? == PullFastForward::Never;
    if repo.graph_descendant_of(target.id(), previous).map_err(|err| git_err(PULL, err))? && !no_ff
    {
        if cancelled() {
            outcome.status = PullStatus::Cancelled;
            return Ok(outcome);
        }
        if !head_matches(&repo, &branch_ref, previous)? {
            return Ok(refused(outcome, PullRefusalReason::HeadChanged));
        }
        if has_local_changes {
            let mut checkout = CheckoutBuilder::new();
            checkout.dry_run();
            match repo.checkout_tree(target.as_object(), Some(&mut checkout)) {
                Ok(()) => {}
                Err(error)
                    if matches!(error.code(), ErrorCode::Conflict | ErrorCode::Uncommitted) =>
                {
                    return Ok(refused(outcome, PullRefusalReason::DirtyWorktree));
                }
                Err(error) => return Err(git_err(PULL, error)),
            }
            if !fast_forward_merge(repo_path, &branch_ref, previous, target.id())? {
                return Ok(refused(outcome, PullRefusalReason::HeadChanged));
            }
        } else {
            execute_pull_fast_forward(repo_path, &branch_ref, previous, target.id())?;
        }
        outcome.head_oid = outcome.target_oid.clone();
        outcome.status = PullStatus::FastForwarded;
        return Ok(outcome);
    }
    if request.policy == PullPolicy::FastForwardOnly {
        return Ok(refused(outcome, PullRefusalReason::Diverged));
    }
    match repo.merge_base(previous, target.id()) {
        Ok(_) => {}
        Err(err) if err.code() == ErrorCode::NotFound => {
            return Ok(refused(outcome, PullRefusalReason::UnrelatedHistories))
        }
        Err(err) => return Err(git_err(PULL, err)),
    }
    if cancelled() {
        outcome.status = PullStatus::Cancelled;
        return Ok(outcome);
    }
    if request.policy == PullPolicy::Merge {
        if !head_matches(&repo, &branch_ref, previous)? {
            return Ok(refused(outcome, PullRefusalReason::HeadChanged));
        }
        let merged = start_merge(repo_path, &target.id().to_string(), no_ff, None)?;
        if abort_conflicts
            && matches!(
                merged.status,
                shared_types::MergeStatus::Paused | shared_types::MergeStatus::Conflicted
            )
        {
            abort_merge(repo_path)?;
            return Err(Error::MergeConflict { head_oid: previous.to_string() });
        }
        outcome.head_oid = Some(merged.head_oid);
        outcome.status = match merged.status {
            shared_types::MergeStatus::Merged => PullStatus::Merged,
            shared_types::MergeStatus::Paused | shared_types::MergeStatus::Conflicted => {
                PullStatus::Paused
            }
            shared_types::MergeStatus::UpToDate => PullStatus::UpToDate,
            shared_types::MergeStatus::Aborted => return Err(validation(INVALID_UPSTREAM)),
        };
        return Ok(outcome);
    }
    if has_local_changes && rebase_touches_local_changes(&repo, previous, target.id())? {
        return Ok(refused(outcome, PullRefusalReason::DirtyWorktree));
    }
    let rebase = if has_local_changes { run_native_rebase_autostash } else { run_native_rebase };
    let execution = match rebase(repo_path, &target.id().to_string(), &previous.to_string()) {
        Ok(execution) => {
            outcome.status = PullStatus::Rebased;
            outcome.head_oid = Some(execution.sequencer_head_oid.clone());
            execution
        }
        Err(conflict @ Error::RebaseConflict { .. }) => {
            if abort_conflicts {
                abort_native_rebase(repo_path)?;
                return Err(conflict);
            }
            outcome.status = PullStatus::Paused;
            let paused_head = repo
                .head()
                .map_err(|err| git_err(PULL, err))?
                .peel_to_commit()
                .map_err(|err| git_err(PULL, err))?
                .id();
            let (applied, _) = repo
                .graph_ahead_behind(paused_head, target.id())
                .map_err(|err| git_err(PULL, err))?;
            let applied_step_count =
                u32::try_from(applied).map_err(|_| validation(APPLIED_COUNT_OVERFLOW))?;
            RebaseExecution {
                sequencer_head_oid: paused_head.to_string(),
                applied_step_count,
                pause: None,
            }
        }
        Err(error) => return Err(error),
    };
    outcome.rebase = Some(execution);
    Ok(outcome)
}

fn refused(mut outcome: PullOutcome, reason: PullRefusalReason) -> PullOutcome {
    outcome.status = PullStatus::Refused;
    outcome.refusal_reason = Some(reason);
    outcome
}

fn head_matches(repo: &Repository, branch_ref: &str, previous: Oid) -> Result<bool, Error> {
    let current = repo.head().map_err(|error| git_err(PULL, error))?;
    Ok(current.name().map_err(|_| validation(INVALID_UTF8))? == branch_ref
        && current.target() == Some(previous))
}

fn dirty(repo: &Repository) -> Result<bool, Error> {
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true);
    Ok(!repo.statuses(Some(&mut options)).map_err(|err| git_err(PULL, err))?.is_empty())
}

fn rebase_touches_local_changes(
    repo: &Repository,
    previous: Oid,
    target: Oid,
) -> Result<bool, Error> {
    let base = repo.merge_base(previous, target).map_err(|error| git_err(PULL, error))?;
    let base_tree = repo
        .find_commit(base)
        .map_err(|error| git_err(PULL, error))?
        .tree()
        .map_err(|error| git_err(PULL, error))?;
    let previous_tree = repo
        .find_commit(previous)
        .map_err(|error| git_err(PULL, error))?
        .tree()
        .map_err(|error| git_err(PULL, error))?;
    let target_tree = repo
        .find_commit(target)
        .map_err(|error| git_err(PULL, error))?
        .tree()
        .map_err(|error| git_err(PULL, error))?;
    let mut changed_paths = Vec::new();
    for tree in [&previous_tree, &target_tree] {
        let diff = repo
            .diff_tree_to_tree(Some(&base_tree), Some(tree), None)
            .map_err(|error| git_err(PULL, error))?;
        for delta in diff.deltas() {
            for path in
                [delta.old_file().path_bytes(), delta.new_file().path_bytes()].into_iter().flatten()
            {
                changed_paths.push(path.to_vec());
            }
        }
    }
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true);
    let statuses = repo.statuses(Some(&mut options)).map_err(|error| git_err(PULL, error))?;
    Ok(statuses.iter().any(|entry| {
        let local = entry.path_bytes();
        changed_paths.iter().any(|changed| {
            local == changed.as_slice()
                || local.strip_prefix(changed.as_slice()).is_some_and(|rest| rest.starts_with(b"/"))
                || changed.strip_prefix(local).is_some_and(|rest| rest.starts_with(b"/"))
        })
    }))
}

fn validation(reason: &str) -> Error {
    Error::Validation { reason: reason.to_string() }
}
