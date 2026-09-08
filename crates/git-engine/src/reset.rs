use std::collections::BTreeSet;

use git2::{Branch, BranchType, Commit, Diff, Oid, Repository, ResetType, Sort};
use shared_errors::Error;
use shared_types::{
    CommitNode, CommitOutcome, DestructiveOperation, OperationConsequence, ResetMode, ResetRequest,
};

use crate::{
    commit_graph::commit_node,
    diff::workdir_diff,
    repository::{git_err, open_repository},
    validation::validated_oid,
    worktrees::list_worktrees,
};

const RESET: &str = "reset_branch";
const RESET_CONSEQUENCE: &str = "reset_hard_consequence";
const REF_PREFIX: &str = "refs/";
const INVALID_BRANCH: &str = "reset requires a local branch name";
const ACTIVE_OPERATION: &str = "repository has an operation in progress";
const DETACHED_HEAD: &str = "HEAD is detached; reset moves the checked-out branch only";
const NOT_CHECKED_OUT: &str =
    "branch is not checked out here; reset moves the checked-out branch only";
const CHECKED_OUT_ELSEWHERE: &str = "branch is checked out in another worktree";
const MISSING_DELTA_PATH: &str = "diff delta carries neither an old nor a new path";

pub(crate) const MAX_CONSEQUENCE_ENTRIES: usize = 5_000;

pub fn reset_branch(repo_path: &str, request: &ResetRequest) -> Result<CommitOutcome, Error> {
    validate_branch_name(&request.branch_name, &request.target_oid)?;
    let repo = open_repository(repo_path)?;
    require_clean_operation(&repo, &request.branch_name, &request.target_oid)?;
    require_checked_out_branch(&repo, repo_path, &request.branch_name, &request.target_oid)?;
    let target = resolve_commit(&repo, &request.target_oid, RESET)?;
    repo.reset(target.as_object(), reset_type(request.mode), None)
        .map_err(|err| git_err(RESET, err))?;
    Ok(CommitOutcome { commit_oid: target.id().to_string() })
}

pub fn reset_hard_consequence(
    repo_path: &str,
    branch_name: &str,
    target_oid: &str,
) -> Result<OperationConsequence, Error> {
    validate_branch_name(branch_name, target_oid)?;
    let repo = open_repository(repo_path)?;
    require_clean_operation(&repo, branch_name, target_oid)?;
    require_checked_out_branch(&repo, repo_path, branch_name, target_oid)?;
    let branch = repo
        .find_branch(branch_name, BranchType::Local)
        .map_err(|err| git_err(RESET_CONSEQUENCE, err))?;
    let tip = branch.get().peel_to_commit().map_err(|err| git_err(RESET_CONSEQUENCE, err))?.id();
    let target = resolve_commit(&repo, target_oid, RESET_CONSEQUENCE)?;
    let (discarded_commits, commits_truncated) = unreachable_commits(&repo, tip, target.id())?;
    let diff = workdir_diff(&repo, target_oid, None)?;
    let (discarded_paths, paths_truncated) = bounded_diff_paths(&diff)?;
    Ok(OperationConsequence {
        operation: DestructiveOperation::ResetHard {
            branch_name: branch_name.to_string(),
            target_oid: target.id().to_string(),
        },
        discarded_commits,
        deleted_refs: Vec::new(),
        discarded_paths,
        removed_worktree_paths: Vec::new(),
        truncated: commits_truncated || paths_truncated,
        blockers: Vec::new(),
    })
}

pub(crate) fn bounded_diff_paths(diff: &Diff<'_>) -> Result<(Vec<String>, bool), Error> {
    let mut paths = BTreeSet::new();
    let mut truncated = false;
    for delta in diff.deltas() {
        if paths.len() >= MAX_CONSEQUENCE_ENTRIES {
            truncated = true;
            break;
        }
        let old_path = delta.old_file().path();
        let new_path = delta.new_file().path();
        if old_path.is_none() && new_path.is_none() {
            return Err(Error::Diff { detail: MISSING_DELTA_PATH.to_string() });
        }
        for path in old_path.into_iter().chain(new_path) {
            paths.insert(path.to_string_lossy().into_owned());
        }
    }
    Ok((paths.into_iter().collect(), truncated))
}

pub(crate) fn resolve_commit<'repo>(
    repo: &'repo Repository,
    oid: &str,
    operation: &'static str,
) -> Result<Commit<'repo>, Error> {
    let oid = validated_oid(oid)?;
    repo.find_commit(oid).map_err(|err| git_err(operation, err))
}

const fn reset_type(mode: ResetMode) -> ResetType {
    match mode {
        ResetMode::Soft => ResetType::Soft,
        ResetMode::Mixed => ResetType::Mixed,
        ResetMode::Hard => ResetType::Hard,
    }
}

fn unreachable_commits(
    repo: &Repository,
    tip: Oid,
    target: Oid,
) -> Result<(Vec<CommitNode>, bool), Error> {
    let mut walk = repo.revwalk().map_err(|err| git_err(RESET_CONSEQUENCE, err))?;
    walk.set_sorting(Sort::TOPOLOGICAL).map_err(|err| git_err(RESET_CONSEQUENCE, err))?;
    walk.push(tip).map_err(|err| git_err(RESET_CONSEQUENCE, err))?;
    walk.hide(target).map_err(|err| git_err(RESET_CONSEQUENCE, err))?;
    let mut commits = Vec::new();
    for oid in walk {
        if commits.len() >= MAX_CONSEQUENCE_ENTRIES {
            return Ok((commits, true));
        }
        let oid = oid.map_err(|err| git_err(RESET_CONSEQUENCE, err))?;
        commits.push(commit_node(repo, oid)?);
    }
    Ok((commits, false))
}

fn validate_branch_name(branch_name: &str, target_oid: &str) -> Result<(), Error> {
    if branch_name.starts_with(REF_PREFIX)
        || !Branch::name_is_valid(branch_name).map_err(|err| git_err(RESET, err))?
    {
        return Err(refused(branch_name, target_oid, INVALID_BRANCH.to_string()));
    }
    Ok(())
}

fn require_clean_operation(
    repo: &Repository,
    branch_name: &str,
    target_oid: &str,
) -> Result<(), Error> {
    if repo.state() != git2::RepositoryState::Clean {
        return Err(refused(branch_name, target_oid, ACTIVE_OPERATION.to_string()));
    }
    Ok(())
}

fn require_checked_out_branch(
    repo: &Repository,
    repo_path: &str,
    branch_name: &str,
    target_oid: &str,
) -> Result<(), Error> {
    if repo.head_detached().map_err(|err| git_err(RESET, err))? {
        return Err(refused(branch_name, target_oid, DETACHED_HEAD.to_string()));
    }
    let head = repo.head().map_err(|err| git_err(RESET, err))?;
    let current = head.shorthand().map_err(|err| git_err(RESET, err))?;
    if current == branch_name {
        return Ok(());
    }
    Err(refused(branch_name, target_oid, occupancy_detail(repo_path, branch_name)?))
}

fn occupancy_detail(repo_path: &str, branch_name: &str) -> Result<String, Error> {
    for worktree in list_worktrees(repo_path)? {
        if worktree.branch_name.as_deref() == Some(branch_name) {
            return Ok(format!("{CHECKED_OUT_ELSEWHERE}: {}", worktree.path));
        }
    }
    Ok(NOT_CHECKED_OUT.to_string())
}

fn refused(branch_name: &str, target_oid: &str, detail: String) -> Error {
    Error::ResetRefused {
        branch_name: branch_name.to_string(),
        target_oid: target_oid.to_string(),
        detail,
    }
}
