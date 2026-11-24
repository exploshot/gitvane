use std::collections::BTreeSet;
use std::process::{Command, Output, Stdio};

use git2::{Commit, Diff, Oid, Repository, Revwalk, Sort};
use shared_errors::Error;
use shared_types::{
    CommitNode, CommitOutcome, DestructiveOperation, OperationConsequence, ResetMode, ResetRequest,
};

use crate::{
    commit_graph::commit_node,
    consequences::MAX_CONSEQUENCE_ENTRIES,
    diff::workdir_diff,
    git_environment::{GitEnvironmentPolicy, select_repository_location},
    repository::{git_err, open_repository},
    revert::has_uncommitted_changes,
    validation::{local_branch_name_is_valid, repository_operation_in_progress, validated_oid},
    worktrees::list_worktrees,
};

const RESET: &str = "reset_branch";
const RESET_CONSEQUENCE: &str = "reset_hard_consequence";
const INVALID_BRANCH: &str = "reset requires a local branch name";
const ACTIVE_OPERATION: &str = "repository has an operation in progress";
const DETACHED_HEAD: &str = "HEAD is detached; reset moves the checked-out branch only";
const NOT_CHECKED_OUT: &str =
    "branch is not checked out here; reset moves the checked-out branch only";
const CHECKED_OUT_ELSEWHERE: &str = "branch is checked out in another worktree; pass --expected-oid <current tip> to reset it there";
const STALE_TIP: &str = "branch tip is no longer the expected commit";
const DIRTY_WORKTREE: &str = "worktree has uncommitted changes";
const MISSING_DELTA_PATH: &str = "diff delta carries neither an old nor a new path";
const PUSHED_COMMIT: &str = "reset would drop a commit already on a remote-tracking ref";
const REMOTE_REFS_GLOB: &str = "refs/remotes/*";
const GIT_PROGRAM: &str = "git";
const GIT_RESET: &str = "reset";
const GIT_SOFT: &str = "--soft";
const GIT_MIXED: &str = "--mixed";
const GIT_HARD: &str = "--hard";
const RESET_TARGET_CHANGED: &str = "reset target no longer resolves to the requested commit";
const GIT_RESET_FAILED: &str = "git reset failed without diagnostic output";
const HEAD_REF: &str = "HEAD";
const MISSING_RESET_REFLOG_ENTRY: &str = "missing reset reflog entry";
const MAX_ERROR_CHARS: usize = 4096;

pub fn reset_branch(
    repo_path: &str,
    request: &ResetRequest,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    validate_branch_name(&request.branch_name, &request.target_oid)?;
    if request.expected_oid.is_some() {
        let holder = list_worktrees(repo_path)?.into_iter().find(|worktree| {
            !worktree.is_current && worktree.branch_name.as_deref() == Some(&request.branch_name)
        });
        if let Some(worktree) = holder {
            return reset_branch(&worktree.path, request, environment);
        }
    }
    let repo = open_repository(repo_path)?;
    require_clean_operation(&repo, &request.branch_name, &request.target_oid)?;
    require_checked_out_branch(&repo, repo_path, &request.branch_name, &request.target_oid)?;
    require_expected_tip_and_clean_tree(&repo, request)?;
    let target = resolve_commit(&repo, &request.target_oid, RESET)?;
    let expression = match request.target_expression.as_deref() {
        Some(expression) => {
            if expression.is_empty() || expression.starts_with('-') || expression.contains('\0') {
                return Err(refused(
                    &request.branch_name,
                    &request.target_oid,
                    RESET_TARGET_CHANGED.to_string(),
                ));
            }
            let resolved = repo
                .revparse_single(expression)
                .map_err(|err| git_err(RESET, err))?
                .peel_to_commit()
                .map_err(|err| git_err(RESET, err))?;
            if resolved.id() != target.id() {
                return Err(refused(
                    &request.branch_name,
                    &request.target_oid,
                    RESET_TARGET_CHANGED.to_string(),
                ));
            }
            expression
        }
        None => &request.target_oid,
    };
    if request.mode != ResetMode::Hard {
        require_dropped_commits_unpushed(&repo, request, target.id())?;
    }
    let mut command = Command::new(GIT_PROGRAM);
    select_repository_location(&mut command, &repo, environment)?;
    let output = command
        .arg(GIT_RESET)
        .arg(reset_flag(request.mode))
        .arg(expression)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| Error::Git { operation: RESET, detail: err.to_string() })?;
    require_reset_success(&output)?;
    let reflog = repo.reflog(HEAD_REF).map_err(|err| git_err(RESET, err))?;
    let entry = reflog.get(0).ok_or_else(|| Error::Git {
        operation: RESET,
        detail: MISSING_RESET_REFLOG_ENTRY.to_string(),
    })?;
    Ok(CommitOutcome { commit_oid: entry.id_new().to_string(), stdout: None, stderr: None })
}

fn require_expected_tip_and_clean_tree(
    repo: &Repository,
    request: &ResetRequest,
) -> Result<(), Error> {
    let Some(expected) = request.expected_oid.as_deref() else {
        return Ok(());
    };
    let tip = repo
        .head()
        .map_err(|err| git_err(RESET, err))?
        .peel_to_commit()
        .map_err(|err| git_err(RESET, err))?;
    if tip.id() != validated_oid(expected)? {
        return Err(refused(
            &request.branch_name,
            &request.target_oid,
            format!("{STALE_TIP}: {tip_id}", tip_id = tip.id()),
        ));
    }
    if has_uncommitted_changes(repo)? {
        return Err(refused(&request.branch_name, &request.target_oid, DIRTY_WORKTREE.to_string()));
    }
    Ok(())
}

fn require_dropped_commits_unpushed(
    repo: &Repository,
    request: &ResetRequest,
    target: Oid,
) -> Result<(), Error> {
    let dropped = walk_count(dropped_walk(repo, target, RESET)?)?;
    let mut unpushed = dropped_walk(repo, target, RESET)?;
    unpushed.hide_glob(REMOTE_REFS_GLOB).map_err(|err| git_err(RESET, err))?;
    if dropped == walk_count(unpushed)? {
        return Ok(());
    }
    Err(refused(&request.branch_name, &request.target_oid, PUSHED_COMMIT.to_string()))
}

fn walk_count(mut walk: Revwalk<'_>) -> Result<usize, Error> {
    walk.try_fold(0, |count, oid| oid.map(|_| count + 1)).map_err(|err| git_err(RESET, err))
}

fn require_reset_success(output: &Output) -> Result<(), Error> {
    if output.status.success() {
        return Ok(());
    }
    let detail: String =
        String::from_utf8_lossy(&output.stderr).trim().chars().take(MAX_ERROR_CHARS).collect();
    Err(Error::Git {
        operation: RESET,
        detail: if detail.is_empty() { GIT_RESET_FAILED.to_string() } else { detail },
    })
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
    let target = resolve_commit(&repo, target_oid, RESET_CONSEQUENCE)?;
    let (discarded_commits, commits_truncated) = unreachable_commits(&repo, target.id())?;
    let diff = workdir_diff(&repo, target_oid)?;
    let (discarded_paths, paths_truncated) = bounded_diff_paths(&diff)?;
    Ok(OperationConsequence {
        operation: DestructiveOperation::ResetHard {
            branch_name: branch_name.to_string(),
            target_oid: target.id().to_string(),
        },
        discarded_commits,
        deleted_refs: Vec::new(),
        discarded_paths,
        changed_paths: Vec::new(),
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

const fn reset_flag(mode: ResetMode) -> &'static str {
    match mode {
        ResetMode::Soft => GIT_SOFT,
        ResetMode::Mixed => GIT_MIXED,
        ResetMode::Hard => GIT_HARD,
    }
}

fn dropped_walk<'r>(
    repo: &'r Repository,
    target: Oid,
    operation: &'static str,
) -> Result<Revwalk<'r>, Error> {
    let mut walk = repo.revwalk().map_err(|err| git_err(operation, err))?;
    walk.push_head().map_err(|err| git_err(operation, err))?;
    walk.hide(target).map_err(|err| git_err(operation, err))?;
    Ok(walk)
}

fn unreachable_commits(repo: &Repository, target: Oid) -> Result<(Vec<CommitNode>, bool), Error> {
    let mut walk = dropped_walk(repo, target, RESET_CONSEQUENCE)?;
    walk.set_sorting(Sort::TOPOLOGICAL).map_err(|err| git_err(RESET_CONSEQUENCE, err))?;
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
    if !local_branch_name_is_valid(branch_name).map_err(|err| git_err(RESET, err))? {
        return Err(refused(branch_name, target_oid, INVALID_BRANCH.to_string()));
    }
    Ok(())
}

fn require_clean_operation(
    repo: &Repository,
    branch_name: &str,
    target_oid: &str,
) -> Result<(), Error> {
    if repository_operation_in_progress(repo) {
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
