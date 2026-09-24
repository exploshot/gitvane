use std::path::{Path, PathBuf};

use git2::{
    build::CheckoutBuilder, ErrorCode, MergeOptions, Oid, Reference, Repository, RepositoryState,
    StatusOptions, WorktreeAddOptions, WorktreePruneOptions,
};
use shared_errors::{BranchIntegrationRejection, Error};
use shared_types::{
    BranchIntegrationCandidate, BranchIntegrationOperation, BranchIntegrationOutcome,
    BranchIntegrationPreview, BranchIntegrationRequest, ConflictResolution, MergeConflict,
    RebaseRecoveryEntry, RebaseRecoveryPhase,
};

use crate::{
    list_worktrees,
    rebase::{build_rebase_plan, execute_pull_rebase, list_rebase_recoveries},
    repository::{git_err, open_repository},
    validation::validated_oid,
};

const LOCAL_PREFIX: &str = "refs/heads/";
const OPERATION: &str = "branch_integration";
const REFLOG_MESSAGE: &str = "GitVane branch integration [NGG-366]";
const MAX_TARGETS: usize = 1024;
const MAX_BRANCH_REF_BYTES: usize = 1024;
const MAX_WORKTREES: usize = 1024;
const MAX_MERGE_INDEX_ENTRIES: usize = 200_000;
const MAX_CONFLICT_PATHS: usize = 256;
const MAX_REBASE_COMMITS: usize = 200_000;
const RANDOM_BYTES: usize = 12;
const TEMP_PREFIX: &str = ".gitvane-integration-";

fn refusal(reason: BranchIntegrationRejection) -> Error {
    Error::BranchIntegration { reason }
}

fn branch_name(value: &str) -> Result<&str, Error> {
    let name = value.strip_prefix(LOCAL_PREFIX).ok_or_else(|| Error::Validation {
        reason: "integration requires a local branch reference".to_owned(),
    })?;
    if name.is_empty() || value.len() > MAX_BRANCH_REF_BYTES || !Reference::is_valid_name(value) {
        return Err(Error::Validation { reason: "invalid local branch reference".to_owned() });
    }
    Ok(name)
}

fn tip(repo: &Repository, branch_ref: &str) -> Result<Oid, Error> {
    branch_name(branch_ref)?;
    repo.find_reference(branch_ref)
        .map_err(|error| git_err(OPERATION, error))?
        .peel_to_commit()
        .map_err(|error| git_err(OPERATION, error))
        .map(|commit| commit.id())
}

fn checked_out_path<'a>(
    worktrees: &'a [shared_types::Worktree],
    branch_ref: &str,
) -> Result<Option<&'a str>, Error> {
    let name = branch_name(branch_ref)?;
    Ok(worktrees
        .iter()
        .find(|tree| !tree.prunable && tree.branch_name.as_deref() == Some(name))
        .map(|tree| tree.path.as_str()))
}

fn clean_worktree(path: &str) -> Result<bool, Error> {
    let repo = open_repository(path)?;
    if repo.state() != RepositoryState::Clean {
        return Ok(false);
    }
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true);
    let statuses = repo.statuses(Some(&mut options)).map_err(|error| git_err(OPERATION, error))?;
    Ok(statuses.is_empty())
}

fn current_path(repo: &Repository) -> Result<&Path, Error> {
    repo.workdir().ok_or_else(|| Error::Validation {
        reason: "branch integration requires a working repository".to_owned(),
    })
}

fn rebase_replay_reason(
    repo: &Repository,
    source_oid: Oid,
    target_oid: Oid,
) -> Result<Option<String>, Error> {
    let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.push(source_oid).map_err(|error| git_err(OPERATION, error))?;
    walk.hide(target_oid).map_err(|error| git_err(OPERATION, error))?;
    for (index, oid) in walk.enumerate() {
        if index == MAX_REBASE_COMMITS {
            return Ok(Some("rebase commit count exceeds its bound".to_owned()));
        }
        let oid = oid.map_err(|error| git_err(OPERATION, error))?;
        let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        if commit.parent_count() > 1 {
            return Ok(Some(BranchIntegrationRejection::MergeCommitReplay.to_string()));
        }
    }
    Ok(None)
}

fn candidate(
    repo: &Repository,
    repo_path: &str,
    source_ref: &str,
    source_oid: Oid,
    target_ref: &str,
    target_oid: Oid,
    worktrees: &[shared_types::Worktree],
) -> Result<BranchIntegrationCandidate, Error> {
    if worktrees.len() > MAX_WORKTREES {
        return Err(Error::Validation {
            reason: "branch integration worktree count exceeds its bound".to_owned(),
        });
    }
    let (ahead, behind) = repo
        .graph_ahead_behind(source_oid, target_oid)
        .map_err(|error| git_err(OPERATION, error))?;
    let source_commit_count = u32::try_from(ahead).map_err(|_| Error::Validation {
        reason: "source commit count exceeds its bound".to_owned(),
    })?;
    let target_commit_count = u32::try_from(behind).map_err(|_| Error::Validation {
        reason: "target commit count exceeds its bound".to_owned(),
    })?;
    let fast_forward = source_oid != target_oid
        && repo
            .graph_descendant_of(source_oid, target_oid)
            .map_err(|error| git_err(OPERATION, error))?;
    let target_path = checked_out_path(worktrees, target_ref)?;
    let source_path = checked_out_path(worktrees, source_ref)?;
    let blocked_reason = if source_ref == target_ref {
        Some(BranchIntegrationRejection::InvalidPair.to_string())
    } else if source_commit_count == 0 {
        Some(BranchIntegrationRejection::Empty.to_string())
    } else if let Some(path) = target_path {
        if Path::new(path) != Path::new(repo_path) {
            Some(
                BranchIntegrationRejection::CheckedOutElsewhere {
                    branch_ref: target_ref.to_owned(),
                    path: path.to_owned(),
                }
                .to_string(),
            )
        } else if !clean_worktree(path)? {
            Some(BranchIntegrationRejection::DirtyTarget { path: path.to_owned() }.to_string())
        } else {
            None
        }
    } else {
        None
    };
    let source_worktree_reason = if let Some(path) = source_path {
        if Path::new(path) != Path::new(repo_path) {
            Some(
                BranchIntegrationRejection::CheckedOutElsewhere {
                    branch_ref: source_ref.to_owned(),
                    path: path.to_owned(),
                }
                .to_string(),
            )
        } else if !clean_worktree(path)? {
            Some(BranchIntegrationRejection::DirtySource { path: path.to_owned() }.to_string())
        } else {
            None
        }
    } else {
        None
    };
    let rebase_reason = if source_worktree_reason.is_some() || blocked_reason.is_some() {
        source_worktree_reason
    } else {
        rebase_replay_reason(repo, source_oid, target_oid)?
    };
    Ok(BranchIntegrationCandidate {
        target_ref: target_ref.to_owned(),
        target_oid: target_oid.to_string(),
        fast_forward,
        blocked_reason,
        rebase_reason,
        source_commit_count,
        target_commit_count,
    })
}

pub fn preview_branch_integration(
    repo_path: &str,
    source_ref: &str,
) -> Result<BranchIntegrationPreview, Error> {
    let repo = open_repository(repo_path)?;
    current_path(&repo)?;
    let source_oid = tip(&repo, source_ref)?;
    let worktrees = list_worktrees(repo_path)?;
    let mut candidates = Vec::new();
    let refs =
        repo.branches(Some(git2::BranchType::Local)).map_err(|error| git_err(OPERATION, error))?;
    for branch in refs {
        if candidates.len() == MAX_TARGETS {
            return Err(Error::Validation {
                reason: "branch integration target count exceeds its bound".to_owned(),
            });
        }
        let (branch, _) = branch.map_err(|error| git_err(OPERATION, error))?;
        let target_ref = branch.get().name().map_err(|error| git_err(OPERATION, error))?;
        let target_oid =
            branch.get().peel_to_commit().map_err(|error| git_err(OPERATION, error))?.id();
        candidates.push(candidate(
            &repo, repo_path, source_ref, source_oid, target_ref, target_oid, &worktrees,
        )?);
    }
    candidates.sort_by(|left, right| left.target_ref.cmp(&right.target_ref));
    Ok(BranchIntegrationPreview {
        source_ref: source_ref.to_owned(),
        source_oid: source_oid.to_string(),
        candidates,
    })
}

fn require_candidate(
    repo: &Repository,
    repo_path: &str,
    request: &BranchIntegrationRequest,
) -> Result<(Oid, Oid, BranchIntegrationCandidate), Error> {
    if request.source_ref == request.target_ref {
        return Err(refusal(BranchIntegrationRejection::InvalidPair));
    }
    let expected_source = validated_oid(&request.expected_source_oid)?;
    let expected_target = validated_oid(&request.expected_target_oid)?;
    let source_oid = tip(repo, &request.source_ref)?;
    let target_oid = tip(repo, &request.target_ref)?;
    if source_oid != expected_source {
        return Err(refusal(BranchIntegrationRejection::Stale {
            branch_ref: request.source_ref.clone(),
        }));
    }
    if target_oid != expected_target {
        return Err(refusal(BranchIntegrationRejection::Stale {
            branch_ref: request.target_ref.clone(),
        }));
    }
    let worktrees = list_worktrees(repo_path)?;
    let candidate = candidate(
        repo,
        repo_path,
        &request.source_ref,
        source_oid,
        &request.target_ref,
        target_oid,
        &worktrees,
    )?;
    if candidate.source_commit_count == 0 {
        return Err(refusal(BranchIntegrationRejection::Empty));
    }
    if let Some(reason) = candidate.blocked_reason.as_ref() {
        if let Some(path) = checked_out_path(&worktrees, &request.target_ref)? {
            if Path::new(path) != Path::new(repo_path) {
                return Err(refusal(BranchIntegrationRejection::CheckedOutElsewhere {
                    branch_ref: request.target_ref.clone(),
                    path: path.to_owned(),
                }));
            }
            return Err(refusal(BranchIntegrationRejection::DirtyTarget { path: path.to_owned() }));
        }
        return Err(Error::Validation { reason: reason.clone() });
    }
    if request.operation == BranchIntegrationOperation::FastForward && !candidate.fast_forward {
        return Err(refusal(BranchIntegrationRejection::NonFastForward {
            source_ref: request.source_ref.clone(),
            target_ref: request.target_ref.clone(),
        }));
    }
    if request.operation == BranchIntegrationOperation::Rebase {
        if let Some(path) = checked_out_path(&worktrees, &request.source_ref)? {
            if Path::new(path) != Path::new(repo_path) {
                return Err(refusal(BranchIntegrationRejection::CheckedOutElsewhere {
                    branch_ref: request.source_ref.clone(),
                    path: path.to_owned(),
                }));
            }
            if !clean_worktree(path)? {
                return Err(refusal(BranchIntegrationRejection::DirtySource {
                    path: path.to_owned(),
                }));
            }
        }
        if let Some(reason) = candidate.rebase_reason.as_ref() {
            if reason == &BranchIntegrationRejection::MergeCommitReplay.to_string() {
                return Err(refusal(BranchIntegrationRejection::MergeCommitReplay));
            }
            return Err(Error::Validation { reason: reason.clone() });
        }
    }
    Ok((source_oid, target_oid, candidate))
}

fn update_ref(
    repo: &Repository,
    branch_ref: &str,
    previous: Oid,
    result: Oid,
) -> Result<(), Error> {
    match repo.reference_matching(branch_ref, result, true, previous, REFLOG_MESSAGE) {
        Ok(_) => Ok(()),
        Err(error) if error.code() == ErrorCode::Locked => {
            Err(refusal(BranchIntegrationRejection::Locked { branch_ref: branch_ref.to_owned() }))
        }
        Err(error) if error.code() == ErrorCode::Modified => {
            Err(refusal(BranchIntegrationRejection::Stale { branch_ref: branch_ref.to_owned() }))
        }
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn checkout_result(repo: &Repository, result: Oid) -> Result<(), Error> {
    let object = repo.find_object(result, None).map_err(|error| git_err(OPERATION, error))?;
    let mut checkout = CheckoutBuilder::new();
    checkout.safe();
    repo.checkout_tree(&object, Some(&mut checkout)).map_err(|error| git_err(OPERATION, error))
}

fn publish_result(
    repo: &Repository,
    repo_path: &str,
    branch_ref: &str,
    previous: Oid,
    result: Oid,
) -> Result<(), Error> {
    let current = checked_out_path(&list_worktrees(repo_path)?, branch_ref)?
        .is_some_and(|path| Path::new(path) == Path::new(repo_path));
    if current {
        if tip(repo, branch_ref)? != previous {
            return Err(refusal(BranchIntegrationRejection::Stale {
                branch_ref: branch_ref.to_owned(),
            }));
        }
        checkout_result(repo, result)?;
    }
    if let Err(error) = update_ref(repo, branch_ref, previous, result) {
        if current {
            checkout_result(repo, previous)?;
        }
        return Err(error);
    }
    Ok(())
}

fn applied(
    operation: BranchIntegrationOperation,
    branch_ref: &str,
    previous: Oid,
    result: Oid,
    moved_commits: u32,
) -> BranchIntegrationOutcome {
    BranchIntegrationOutcome::Applied {
        operation,
        branch_ref: branch_ref.to_owned(),
        previous_oid: previous.to_string(),
        result_oid: result.to_string(),
        moved_commits,
        undo_ref: format!("{branch_ref}@{{1}}"),
    }
}

fn fast_forward(
    repo: &Repository,
    repo_path: &str,
    request: &BranchIntegrationRequest,
    source: Oid,
    target: Oid,
    moved: u32,
) -> Result<BranchIntegrationOutcome, Error> {
    publish_result(repo, repo_path, &request.target_ref, target, source)?;
    Ok(applied(request.operation, &request.target_ref, target, source, moved))
}

fn conflict_paths(index: &git2::Index) -> Result<Vec<String>, Error> {
    let mut paths = Vec::new();
    for conflict in index.conflicts().map_err(|error| git_err(OPERATION, error))? {
        if paths.len() == MAX_CONFLICT_PATHS {
            return Err(Error::Validation {
                reason: "integration conflict count exceeds its bound".to_owned(),
            });
        }
        let conflict = conflict.map_err(|error| git_err(OPERATION, error))?;
        let entry = conflict
            .our
            .as_ref()
            .or(conflict.their.as_ref())
            .or(conflict.ancestor.as_ref())
            .ok_or_else(|| Error::Validation { reason: "conflict has no path".to_owned() })?;
        paths.push(
            String::from_utf8(entry.path.clone()).map_err(|_| Error::Validation {
                reason: "conflict path is not UTF-8".to_owned(),
            })?,
        );
    }
    Ok(paths)
}

fn temporary_worktree(
    repo: &Repository,
    branch_ref: &str,
) -> Result<(Repository, PathBuf, String), Error> {
    let mut random = [0u8; RANDOM_BYTES];
    getrandom::fill(&mut random)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    let suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let name = format!("gitvane-integration-{suffix}");
    let root = current_path(repo)?;
    let parent = root.parent().ok_or_else(|| Error::Validation {
        reason: "repository has no parent directory".to_owned(),
    })?;
    let path = parent.join(format!("{TEMP_PREFIX}{suffix}"));
    let branch = repo.find_reference(branch_ref).map_err(|error| git_err(OPERATION, error))?;
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(&branch));
    repo.worktree(&name, &path, Some(&options)).map_err(|error| git_err(OPERATION, error))?;
    let opened = Repository::open(&path).map_err(|error| git_err(OPERATION, error))?;
    Ok((opened, path, name))
}

fn prune_temporary(repo: &Repository, name: &str) -> Result<(), Error> {
    let worktree = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
    let mut options = WorktreePruneOptions::new();
    options.valid(true).working_tree(true);
    worktree.prune(Some(&mut options)).map_err(|error| git_err(OPERATION, error))
}

fn merge(
    repo: &Repository,
    repo_path: &str,
    request: &BranchIntegrationRequest,
    source: Oid,
    target: Oid,
    moved: u32,
) -> Result<BranchIntegrationOutcome, Error> {
    if source == target {
        return Err(refusal(BranchIntegrationRejection::Empty));
    }
    let base = repo.find_commit(target).map_err(|error| git_err(OPERATION, error))?;
    let head = repo.find_commit(source).map_err(|error| git_err(OPERATION, error))?;
    let mut index = repo
        .merge_commits(&base, &head, Some(&MergeOptions::new()))
        .map_err(|error| git_err(OPERATION, error))?;
    if index.len() > MAX_MERGE_INDEX_ENTRIES {
        return Err(Error::Validation {
            reason: "branch integration merge index exceeds its bound".to_owned(),
        });
    }
    if index.has_conflicts() {
        let paths = conflict_paths(&index)?;
        let target_path =
            checked_out_path(&list_worktrees(repo_path)?, &request.target_ref)?.map(str::to_owned);
        let (worktree, path, name) = if let Some(path) = target_path {
            (open_repository(&path)?, PathBuf::from(path), None)
        } else {
            let (worktree, path, name) = temporary_worktree(repo, &request.target_ref)?;
            (worktree, path, Some(name))
        };
        let annotated =
            worktree.find_annotated_commit(source).map_err(|error| git_err(OPERATION, error))?;
        let mut checkout = CheckoutBuilder::new();
        checkout.safe();
        if let Err(error) =
            worktree.merge(&[&annotated], Some(&mut MergeOptions::new()), Some(&mut checkout))
        {
            if let Some(name) = name {
                prune_temporary(repo, &name)?;
            }
            return Err(git_err(OPERATION, error));
        }
        return Ok(BranchIntegrationOutcome::Conflicted {
            operation: request.operation,
            worktree_path: path
                .to_str()
                .ok_or_else(|| Error::Validation {
                    reason: "worktree path is not UTF-8".to_owned(),
                })?
                .to_owned(),
            source_worktree_path: None,
            paths,
        });
    }
    let tree_oid = index.write_tree_to(repo).map_err(|error| git_err(OPERATION, error))?;
    let tree = repo.find_tree(tree_oid).map_err(|error| git_err(OPERATION, error))?;
    let signature = repo.signature().map_err(|error| git_err(OPERATION, error))?;
    let message = format!("Merge {} into {}", request.source_ref, request.target_ref);
    let result = repo
        .commit(None, &signature, &signature, &message, &tree, &[&base, &head])
        .map_err(|error| git_err(OPERATION, error))?;
    publish_result(repo, repo_path, &request.target_ref, target, result)?;
    Ok(applied(request.operation, &request.target_ref, target, result, moved))
}

fn rebase(
    repo: &Repository,
    repo_path: &str,
    request: &BranchIntegrationRequest,
    source: Oid,
    target: Oid,
    moved: u32,
) -> Result<BranchIntegrationOutcome, Error> {
    if moved == 0 {
        return Err(refusal(BranchIntegrationRejection::Empty));
    }
    let current = checked_out_path(&list_worktrees(repo_path)?, &request.source_ref)?
        .is_some_and(|path| Path::new(path) == Path::new(repo_path));
    let (source_path, temporary_name) = if current {
        (repo_path.to_owned(), None)
    } else {
        let (worktree, path, name) = temporary_worktree(repo, &request.source_ref)?;
        drop(worktree);
        (
            path.to_str()
                .ok_or_else(|| Error::Validation {
                    reason: "worktree path is not UTF-8".to_owned(),
                })?
                .to_owned(),
            Some(name),
        )
    };
    let plan = build_rebase_plan(&source_path, &target.to_string(), &source.to_string())?;
    if plan.steps.is_empty() {
        if let Some(name) = temporary_name {
            prune_temporary(repo, &name)?;
        }
        return Err(refusal(BranchIntegrationRejection::Empty));
    }
    let execution = execute_pull_rebase(&source_path, &request.source_ref, plan)?;
    if let Some(pause) = execution.pause {
        let sequencer =
            Repository::open(&pause.sequencer_path).map_err(|error| git_err(OPERATION, error))?;
        let paths = conflict_paths(&sequencer.index().map_err(|error| git_err(OPERATION, error))?)?;
        return Ok(BranchIntegrationOutcome::Conflicted {
            operation: request.operation,
            worktree_path: pause.sequencer_path,
            source_worktree_path: Some(source_path),
            paths,
        });
    }
    if let Some(name) = temporary_name {
        prune_temporary(repo, &name)?;
    }
    Ok(applied(
        request.operation,
        &request.source_ref,
        source,
        Oid::from_str(&execution.sequencer_head_oid).map_err(|error| git_err(OPERATION, error))?,
        moved,
    ))
}

pub fn integrate_branches(
    repo_path: &str,
    request: &BranchIntegrationRequest,
) -> Result<BranchIntegrationOutcome, Error> {
    let repo = open_repository(repo_path)?;
    current_path(&repo)?;
    let (source, target, candidate) = require_candidate(&repo, repo_path, request)?;
    match request.operation {
        BranchIntegrationOperation::FastForward => {
            fast_forward(&repo, repo_path, request, source, target, candidate.source_commit_count)
        }
        BranchIntegrationOperation::Merge => {
            merge(&repo, repo_path, request, source, target, candidate.source_commit_count)
        }
        BranchIntegrationOperation::Rebase => {
            rebase(&repo, repo_path, request, source, target, candidate.source_commit_count)
        }
    }
}

fn require_registered_conflict(
    repo_path: &str,
    source_worktree_path: &str,
    sequencer_path: &str,
) -> Result<(), Error> {
    let worktrees = list_worktrees(repo_path)?;
    if worktrees.len() > MAX_WORKTREES {
        return Err(Error::Validation {
            reason: "branch integration worktree count exceeds its bound".to_owned(),
        });
    }
    if !worktrees.iter().any(|tree| !tree.prunable && tree.path == source_worktree_path) {
        return Err(Error::Validation {
            reason: "rebase source is not a registered worktree".to_owned(),
        });
    }
    let recoveries = list_rebase_recoveries(source_worktree_path)?;
    if !recoveries.entries.iter().any(|entry| matches!(entry,
        RebaseRecoveryEntry::Available(recovery)
            if recovery.phase == RebaseRecoveryPhase::Conflict
                && recovery.execution.pause.as_ref().is_some_and(|pause| pause.sequencer_path == sequencer_path)
    )) {
        return Err(Error::Validation { reason: "rebase conflict session is not registered".to_owned() });
    }
    Ok(())
}

pub fn get_branch_integration_conflicts(
    repo_path: &str,
    source_worktree_path: &str,
    sequencer_path: &str,
) -> Result<Vec<MergeConflict>, Error> {
    require_registered_conflict(repo_path, source_worktree_path, sequencer_path)?;
    crate::get_merge_conflicts(sequencer_path)
}

pub fn resolve_branch_integration_conflicts(
    repo_path: &str,
    source_worktree_path: &str,
    sequencer_path: &str,
    resolutions: &[ConflictResolution],
) -> Result<(), Error> {
    require_registered_conflict(repo_path, source_worktree_path, sequencer_path)?;
    crate::resolve_merge_conflicts(sequencer_path, resolutions)
}
