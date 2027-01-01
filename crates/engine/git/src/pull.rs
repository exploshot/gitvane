use std::path::Path;

use git2::{Config, ErrorCode, Oid, Repository, Status, StatusOptions, build::CheckoutBuilder};
use shared_errors::Error;
use shared_types::{
    FetchRequest, PullOutcome, PullPolicy, PullRefusalReason, PullRequest, PullStatus,
    RebaseExecution,
};

use crate::{
    checkout_filters::{require_unfiltered_checkout, requires_filters, switch_would_overwrite},
    credentials::CredentialSource,
    discard::marked_changes,
    external_filter::filtered_statuses,
    git_environment::{config_values, optional_config},
    merge::{
        PULL, abort_merge, fast_forward_merge, hook_reflog_action, run_post_merge_hook, start_merge,
    },
    native_rebase::{abort_native_rebase, run_native_pull_rebase},
    rebase::execute_pull_fast_forward,
    ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX},
    remotes::{TransportCheckpointPhase, configured_fetch_refspecs, fetch_remote_cancellable},
    repository::{git_err, open_repository},
    sequence_state::repository_operation_in_progress,
    status::SparsePatterns,
    validation::validated_oid,
    worktrees::{nested_repository_at, registered_worktree_below},
};

const INVALID_UPSTREAM: &str = "pull requires a named remote and a concrete branch upstream";
const INVALID_UTF8: &str = "pull reference is not UTF-8";
const MULTIPLE_UPSTREAMS: &str =
    "pull cannot fast-forward, merge or rebase onto multiple upstream branches";
const APPLIED_COUNT_OVERFLOW: &str = "pull rebase applied commit count exceeds the supported range";
const PULL_REBASE_CONFIG: &str = "pull.rebase";
const BRANCH_REBASE_CONFIG_SUFFIX: &str = ".rebase";
const BRANCH_REMOTE_CONFIG_SUFFIX: &str = ".remote";
const BRANCH_MERGE_CONFIG_SUFFIX: &str = ".merge";
const PULL_FF_CONFIG: &str = "pull.ff";
const FF_ONLY: &str = "only";
const REBASE_MERGES: &str = "merges";

#[derive(PartialEq, Eq)]
enum PullFastForward {
    Default,
    Only,
    Never,
}

fn configured_pull_bool(config: &Config, key: &str) -> Result<Option<bool>, Error> {
    match optional_config(config.get_string(key), PULL)? {
        Some(value) if value == REBASE_MERGES => Ok(Some(true)),
        Some(value) => git2::Config::parse_bool(value)
            .map(Some)
            .map_err(|error| Error::Git { operation: PULL, detail: format!("{key}: {error}") }),
        None => Ok(None),
    }
}

fn configured_pull_ff(config: &Config) -> Result<PullFastForward, Error> {
    match optional_config(config.get_string(PULL_FF_CONFIG), PULL)? {
        Some(value) if value == FF_ONLY => Ok(PullFastForward::Only),
        Some(value) => {
            let enabled = git2::Config::parse_bool(value).map_err(|error| Error::Git {
                operation: PULL,
                detail: format!("{PULL_FF_CONFIG}: {error}"),
            })?;
            if enabled { Ok(PullFastForward::Default) } else { Ok(PullFastForward::Never) }
        }
        None => Ok(PullFastForward::Default),
    }
}

pub fn configured_pull_policy(
    repo_path: &str,
    branch: Option<&str>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Option<PullPolicy>, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let config = repo.config().map_err(|error| git_err(PULL, error))?;
    let ff = configured_pull_ff(&config)?;
    if ff == PullFastForward::Only {
        return Ok(Some(PullPolicy::FastForwardOnly));
    }
    let branch = match branch {
        Some(branch) => Some(crate::remotes::validated_branch_name(branch)?),
        None if crate::own_head::is_borrowed(&repo) => crate::own_head::own_branch(&repo)?,
        None => {
            let head = repo.head().map_err(|error| git_err(PULL, error))?;
            if head.is_branch() {
                Some(head.shorthand().map_err(|_| validation(INVALID_UTF8))?.to_owned())
            } else {
                None
            }
        }
    };
    if let Some(branch) = branch {
        let key = format!("branch.{branch}{BRANCH_REBASE_CONFIG_SUFFIX}");
        match configured_pull_bool(&config, &key)? {
            Some(true) => return Ok(Some(PullPolicy::Rebase)),
            Some(false) => return Ok(Some(PullPolicy::Merge)),
            None => {}
        }
    }
    match configured_pull_bool(&config, PULL_REBASE_CONFIG)? {
        Some(true) => Ok(Some(PullPolicy::Rebase)),
        Some(false) => Ok(Some(PullPolicy::Merge)),
        None if optional_config(config.get_string(PULL_FF_CONFIG), PULL)?.is_some() => {
            Ok(Some(PullPolicy::Merge))
        }
        None => Ok(None),
    }
}

fn effective_pull_policy(
    repo_path: &str,
    request: &PullRequest,
    branch: Option<&str>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<PullPolicy, Error> {
    if request.target.is_some() {
        return Ok(match configured_pull_policy(repo_path, branch, environment)? {
            Some(policy) => policy,
            None => request.policy,
        });
    }
    Ok(request.policy)
}

fn pull_changes_mode(
    config: &Config,
    policy: PullPolicy,
) -> Result<crate::switch::IntegrationChangesMode, Error> {
    if policy == PullPolicy::Rebase {
        return Ok(crate::switch::IntegrationChangesMode::Rebase);
    }
    Ok(crate::switch::IntegrationChangesMode::Merge {
        no_ff: policy == PullPolicy::Merge && configured_pull_ff(config)? == PullFastForward::Never,
    })
}

pub fn pull_remote_name(
    repo_path: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Option<String>, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let config = repo.config().map_err(|error| git_err(PULL, error))?;
    let branch = if crate::own_head::is_borrowed(&repo) {
        crate::own_head::own_branch(&repo)?
    } else {
        let head = match repo.head() {
            Ok(head) => head,
            Err(err) if err.code() == ErrorCode::UnbornBranch => return Ok(None),
            Err(err) => return Err(git_err(PULL, err)),
        };
        if !head.is_branch() {
            return Ok(None);
        }
        Some(head.shorthand().map_err(|_| validation(INVALID_UTF8))?.to_owned())
    };
    let Some(branch) = branch else {
        return Ok(None);
    };
    optional_config(
        config.get_string(&format!("branch.{branch}{BRANCH_REMOTE_CONFIG_SUFFIX}")),
        PULL,
    )
}

pub(crate) fn branch_upstream_config(
    config: &Config,
    branch_name: &str,
) -> Result<Option<(String, String)>, Error> {
    let remote = optional_config(
        config.get_string(&format!("branch.{branch_name}{BRANCH_REMOTE_CONFIG_SUFFIX}")),
        PULL,
    )?;
    let merge = optional_config(
        config.get_string(&format!("branch.{branch_name}{BRANCH_MERGE_CONFIG_SUFFIX}")),
        PULL,
    )?;
    Ok(remote.zip(merge))
}

pub(crate) fn has_multiple_upstreams(config: &Config, branch_name: &str) -> Result<bool, Error> {
    let merge_key = format!("branch.{branch_name}{BRANCH_MERGE_CONFIG_SUFFIX}");
    Ok(config_values(config, &merge_key)?.len() > 1)
}

fn tracking_from_refspec(refspec: &str, merge_ref: &str) -> Option<String> {
    let spec = match refspec.strip_prefix('+') {
        Some(spec) => spec,
        None => refspec,
    };
    let (source, destination) = spec.split_once(':')?;
    if source.starts_with('^') || destination.is_empty() {
        return None;
    }
    match source.split_once('*') {
        Some((prefix, suffix)) => {
            let middle = merge_ref.strip_prefix(prefix)?.strip_suffix(suffix)?;
            let (destination_prefix, destination_suffix) = destination.split_once('*')?;
            Some(format!("{destination_prefix}{middle}{destination_suffix}"))
        }
        None if source == merge_ref => Some(destination.to_owned()),
        None => None,
    }
}

struct PullControl<'a> {
    cancelled: &'a dyn Fn() -> bool,
    checkpoint: &'a PullCheckpoint<'a>,
    abort_conflicts: bool,
    changes: Option<&'a shared_types::SwitchWithChangesRequest>,
    prompt: bool,
}

pub type PullCheckpoint<'a> = dyn Fn(TransportCheckpointPhase) -> Result<(), Error> + 'a;

pub fn pull_branch(
    repo_path: &str,
    request: &PullRequest,
    source: &dyn CredentialSource,
    cancelled: &dyn Fn() -> bool,
    environment: crate::GitEnvironmentPolicy,
    policy: crate::StructuralPolicy,
) -> Result<PullOutcome, Error> {
    pull_branch_with_conflict_policy(
        repo_path,
        request,
        source,
        PullControl {
            cancelled,
            checkpoint: &|_| Ok(()),
            abort_conflicts: false,
            changes: None,
            prompt: false,
        },
        environment,
        policy,
    )
}

pub fn pull_branch_with_checkpoint(
    repo_path: &str,
    request: &PullRequest,
    source: &dyn CredentialSource,
    cancelled: &dyn Fn() -> bool,
    checkpoint: &PullCheckpoint<'_>,
    environment: crate::GitEnvironmentPolicy,
    policy: crate::StructuralPolicy,
) -> Result<PullOutcome, Error> {
    pull_branch_with_conflict_policy(
        repo_path,
        request,
        source,
        PullControl { cancelled, checkpoint, abort_conflicts: false, changes: None, prompt: true },
        environment,
        policy,
    )
}

pub fn pull_branch_aborting_conflicts_with_checkpoint(
    repo_path: &str,
    request: &PullRequest,
    source: &dyn CredentialSource,
    cancelled: &dyn Fn() -> bool,
    checkpoint: &PullCheckpoint<'_>,
    environment: crate::GitEnvironmentPolicy,
    policy: crate::StructuralPolicy,
) -> Result<PullOutcome, Error> {
    pull_branch_with_conflict_policy(
        repo_path,
        request,
        source,
        PullControl { cancelled, checkpoint, abort_conflicts: true, changes: None, prompt: false },
        environment,
        policy,
    )
}

pub fn pull_branch_with_changes(
    repo_path: &str,
    requests: (&PullRequest, &shared_types::SwitchWithChangesRequest),
    source: &dyn CredentialSource,
    cancelled: &dyn Fn() -> bool,
    checkpoint: &PullCheckpoint<'_>,
    environment: crate::GitEnvironmentPolicy,
    policy: crate::StructuralPolicy,
) -> Result<PullOutcome, Error> {
    let (request, changes) = requests;
    pull_branch_with_conflict_policy(
        repo_path,
        request,
        source,
        PullControl {
            cancelled,
            checkpoint,
            abort_conflicts: false,
            changes: Some(changes),
            prompt: true,
        },
        environment,
        policy,
    )
}

fn pull_branch_with_conflict_policy(
    repo_path: &str,
    request: &PullRequest,
    source: &dyn CredentialSource,
    control: PullControl<'_>,
    environment: crate::GitEnvironmentPolicy,
    policy: crate::StructuralPolicy,
) -> Result<PullOutcome, Error> {
    let change = crate::open_change::OpenChange::begin(PULL)?;
    let PullControl { cancelled, checkpoint, abort_conflicts, changes, prompt } = control;
    let repo = crate::caller_config::open(repo_path, environment)?;
    let config = repo.config().map_err(|error| git_err(PULL, error))?;
    let mut outcome = PullOutcome {
        local_changes: None,
        branch_name: None,
        remote_name: None,
        upstream_ref: None,
        previous_oid: None,
        target_oid: None,
        head_oid: None,
        status: PullStatus::UpToDate,
        refusal_reason: None,
        rebase: None,
        not_in_git: Vec::new(),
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
    if request.expected_branch.as_deref().is_some_and(|expected| expected != branch_name) {
        return Ok(refused(outcome, PullRefusalReason::HeadChanged));
    }
    let pull_policy = effective_pull_policy(repo_path, request, Some(branch_name), environment)?;
    outcome.branch_name = Some(branch_name.to_string());
    if repository_operation_in_progress(&repo)? {
        return Ok(refused(outcome, PullRefusalReason::OperationInProgress));
    }
    let (remote_name, refspecs, tracking) = match &request.target {
        Some(target) => {
            let remote = crate::remotes::validated_remote_name(&target.remote_name)?;
            let branch = crate::remotes::validated_branch_name(&target.branch_name)?;
            Oid::from_str(&target.expected_oid).map_err(|error| git_err(PULL, error))?;
            let tracking = format!("{REMOTE_BRANCH_REF_PREFIX}{remote}/{branch}");
            let refspec = format!("+{LOCAL_BRANCH_REF_PREFIX}{branch}:{tracking}");
            (remote, vec![refspec], tracking)
        }
        None => {
            let Some((remote, merge_ref)) = branch_upstream_config(&config, branch_name)? else {
                return Ok(refused(outcome, PullRefusalReason::MissingUpstream));
            };
            if has_multiple_upstreams(&config, branch_name)? {
                return Err(validation(MULTIPLE_UPSTREAMS));
            }
            if remote == "." || !git2::Reference::is_valid_name(&merge_ref) {
                return Err(validation(INVALID_UPSTREAM));
            }
            let refspecs = configured_fetch_refspecs(repo_path, &remote, environment)?;
            let tracking = refspecs
                .iter()
                .find_map(|spec| tracking_from_refspec(spec, &merge_ref))
                .filter(|tracking| {
                    merge_ref.starts_with(LOCAL_BRANCH_REF_PREFIX)
                        && tracking.starts_with(REMOTE_BRANCH_REF_PREFIX)
                })
                .ok_or_else(|| validation(INVALID_UPSTREAM))?;
            (remote, refspecs, tracking)
        }
    };
    outcome.remote_name = Some(remote_name.clone());
    outcome.upstream_ref = Some(tracking.clone());
    let fetch = FetchRequest { remote_name, refspecs, prune: false, download_tags: true };
    if !fetch_remote_cancellable(repo_path, &fetch, source, cancelled, checkpoint, environment)? {
        outcome.status = PullStatus::Cancelled;
        return Ok(outcome);
    }
    checkpoint(TransportCheckpointPhase::FetchBeforeTipUpdate)?;
    let tracked = match repo.find_reference(&tracking) {
        Ok(found) => found,
        Err(err) if err.code() == ErrorCode::NotFound => {
            return Ok(refused(outcome, PullRefusalReason::UpstreamGone));
        }
        Err(err) => return Err(git_err(PULL, err)),
    };
    let target = tracked.peel_to_commit().map_err(|err| git_err(PULL, err))?;
    outcome.target_oid = Some(target.id().to_string());
    if let Some(expected) = &request.target
        && expected.expected_oid != target.id().to_string()
    {
        return Ok(refused(outcome, PullRefusalReason::RemoteChanged));
    }
    if cancelled() {
        outcome.status = PullStatus::Cancelled;
        return Ok(outcome);
    }
    if !head_matches(&repo, &branch_ref, previous)? {
        return Ok(refused(outcome, PullRefusalReason::HeadChanged));
    }
    if repository_operation_in_progress(&repo)? {
        return Ok(refused(outcome, PullRefusalReason::OperationInProgress));
    }
    if changes.is_some_and(|changes| changes.target != target.id().to_string()) {
        return Ok(refused(outcome, PullRefusalReason::RemoteChanged));
    }
    let mode = pull_changes_mode(&config, pull_policy)?;
    let integrate = || {
        let has_local_changes = dirty(&repo)?;
        if target.id() == previous
            || repo.graph_descendant_of(previous, target.id()).map_err(|err| git_err(PULL, err))?
        {
            return Ok(outcome);
        }
        let fast_forward =
            repo.graph_descendant_of(target.id(), previous).map_err(|err| git_err(PULL, err))?;
        if pull_policy == PullPolicy::FastForwardOnly && !fast_forward {
            return Ok(refused(outcome, PullRefusalReason::Diverged));
        }
        let no_ff = matches!(mode, crate::switch::IntegrationChangesMode::Merge { no_ff: true });
        if fast_forward && !no_ff {
            if cancelled() {
                outcome.status = PullStatus::Cancelled;
                return Ok(outcome);
            }
            if !head_matches(&repo, &branch_ref, previous)? {
                return Ok(refused(outcome, PullRefusalReason::HeadChanged));
            }
            let filtered = requires_filters(&repo, target.as_object())?;
            let sparse_checkout = is_sparse_checkout(&repo)?;
            if filtered || has_local_changes || sparse_checkout {
                if filtered || sparse_checkout {
                    if switch_would_overwrite(&repo, previous, target.id())? {
                        if prompt {
                            crate::switch::check_integration_changes(&repo, target.id(), mode)?;
                        }
                        return Ok(refused(outcome, PullRefusalReason::DirtyWorktree));
                    }
                } else {
                    let mut checkout = CheckoutBuilder::new();
                    checkout.dry_run().update_index(false);
                    match require_unfiltered_checkout(
                        &repo,
                        Some(target.as_object()),
                        None,
                        &checkout,
                    )?
                    .checkout_tree(target.as_object(), Some(&mut checkout))
                    {
                        Ok(()) => {}
                        Err(error)
                            if matches!(
                                error.code(),
                                ErrorCode::Conflict | ErrorCode::Uncommitted
                            ) =>
                        {
                            if prompt {
                                crate::switch::check_integration_changes(&repo, target.id(), mode)?;
                            }
                            return Ok(refused(outcome, PullRefusalReason::DirtyWorktree));
                        }
                        Err(error) => return Err(git_err(PULL, error)),
                    }
                }
                if !fast_forward_merge(repo_path, &branch_ref, previous, target.id(), environment)?
                {
                    return Ok(refused(outcome, PullRefusalReason::HeadChanged));
                }
            } else {
                let _environment = hook_reflog_action(PULL.to_owned());
                execute_pull_fast_forward(
                    repo_path,
                    &branch_ref,
                    previous,
                    target.id(),
                    environment,
                    policy,
                )?;
                run_post_merge_hook(&repo, environment, false)?;
            }
            outcome.head_oid = outcome.target_oid.clone();
            outcome.status = PullStatus::FastForwarded;
            return Ok(outcome);
        }
        crate::partial_history::require_common_history(&repo, previous, target.id())?;
        match repo.merge_base(previous, target.id()) {
            Ok(_) => {}
            Err(err) if err.code() == ErrorCode::NotFound => {
                return Ok(refused(outcome, PullRefusalReason::UnrelatedHistories));
            }
            Err(err) => return Err(git_err(PULL, err)),
        }
        if cancelled() {
            outcome.status = PullStatus::Cancelled;
            return Ok(outcome);
        }
        if abort_conflicts && tracked_changes(&repo)? {
            return Ok(refused(outcome, PullRefusalReason::DirtyWorktree));
        }
        if pull_policy == PullPolicy::Merge {
            if !head_matches(&repo, &branch_ref, previous)? {
                return Ok(refused(outcome, PullRefusalReason::HeadChanged));
            }
            let merged =
                start_merge(repo_path, &target.id().to_string(), no_ff, None, environment, policy)?;
            if abort_conflicts
                && matches!(
                    merged.status,
                    shared_types::MergeStatus::Paused | shared_types::MergeStatus::Conflicted
                )
            {
                let conflicted = crate::caller_config::open(repo_path, environment)
                    .and_then(|repo| repo.index().map_err(|error| git_err(PULL, error)))
                    .and_then(|index| crate::conflicts::conflict_paths(PULL, &index));
                abort_merge(repo_path, environment)?;
                let paths = conflicted?
                    .iter()
                    .map(|path| shared_types::text_safety::sanitize(path))
                    .collect();
                return Err(Error::PullConflict { paths });
            }
            outcome.head_oid = Some(merged.head_oid);
            outcome.local_changes = merged.local_changes;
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
        if prompt {
            crate::switch::check_rebase_changes(&repo, target.id())?;
        }
        let execution = match run_native_pull_rebase(
            repo_path,
            &target.id().to_string(),
            &previous.to_string(),
            has_local_changes && !abort_conflicts,
            environment,
            policy,
        ) {
            Ok(execution) => {
                outcome.status = PullStatus::Rebased;
                outcome.head_oid = Some(execution.sequencer_head_oid.clone());
                execution
            }
            Err(conflict @ Error::RebaseConflict { .. }) => {
                if abort_conflicts {
                    abort_native_rebase(repo_path, environment)?;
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
                    conflicted_commit_count: 0,
                    pause: None,
                }
            }
            Err(error) => return Err(error),
        };
        outcome.rebase = Some(execution);
        Ok(outcome)
    };
    let result = match changes {
        Some(changes) => crate::switch::with_integration_changes(
            repo_path,
            changes,
            mode,
            environment,
            integrate,
            |outcome| {
                matches!(
                    outcome.status,
                    PullStatus::UpToDate
                        | PullStatus::FastForwarded
                        | PullStatus::Merged
                        | PullStatus::Rebased
                )
            },
        )
        .map(|(mut outcome, local_changes)| {
            if local_changes.is_some() {
                outcome.local_changes = local_changes;
            }
            outcome
        }),
        None => integrate(),
    };
    let result = result.map_err(|mut error| {
        if let Error::SwitchMutationRefused { context, .. } = &mut error {
            context.pull_rebase = Some(pull_policy == PullPolicy::Rebase);
        }
        error
    });
    if result.is_ok() {
        change.complete();
    }
    result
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
    options.include_untracked(true).recurse_untracked_dirs(true).update_index(false);
    Ok(!filtered_statuses(repo, PULL, &mut options)?.is_empty())
}

fn is_sparse_checkout(repo: &Repository) -> Result<bool, Error> {
    let index = repo.index().map_err(|err| git_err(PULL, err))?;
    Ok(SparsePatterns::read(repo, &index)?.restricts_worktree())
}

pub fn has_tracked_changes(repo_path: &str) -> Result<bool, Error> {
    tracked_changes(&open_repository(repo_path)?)
}

pub fn disposable_worktree_folders(worktree_path: &str) -> Result<Option<Vec<String>>, Error> {
    let repo = open_repository(worktree_path)?;
    let submodules = repo.submodules().map_err(|err| git_err(PULL, err))?;
    if !submodules.is_empty()
        || tracked_changes(&repo)?
        || registered_worktree_below(&repo, Path::new(worktree_path))?.is_some()
    {
        return Ok(None);
    }
    let mut options = StatusOptions::new();
    options.include_untracked(true).include_ignored(true).update_index(false);
    let listed = filtered_statuses(&repo, PULL, &mut options)?;
    let mut folders = Vec::new();
    for entry in listed.iter() {
        let path = std::str::from_utf8(entry.path_bytes())
            .map_err(|error| Error::Git { operation: PULL, detail: error.to_string() })?;
        let Some(folder) = path.strip_suffix('/').filter(|_| entry.status() == Status::IGNORED)
        else {
            return Ok(None);
        };
        if nested_repository_at(&Path::new(worktree_path).join(folder))? {
            return Ok(None);
        }
        folders.push(folder.to_owned());
    }
    Ok(Some(folders))
}

pub fn range_has_merge(repo_path: &str, tip: &str, hidden: &str) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    let failed = |err| git_err(PULL, err);
    let mut walk = repo.revwalk().map_err(failed)?;
    walk.push(validated_oid(tip)?).map_err(failed)?;
    walk.hide(validated_oid(hidden)?).map_err(failed)?;
    for oid in walk {
        if repo.find_commit(oid.map_err(failed)?).map_err(failed)?.parent_count() > 1 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn tracked_changes(repo: &Repository) -> Result<bool, Error> {
    let mut options = StatusOptions::new();
    options.include_untracked(false).update_index(false);
    let listed = filtered_statuses(repo, PULL, &mut options)?;
    let index = repo.index().map_err(|err| git_err(PULL, err))?;
    Ok(!listed.is_empty() || !marked_changes(repo, &index)?.is_empty())
}

fn validation(reason: &str) -> Error {
    Error::Validation { reason: reason.to_string() }
}
