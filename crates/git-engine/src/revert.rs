use std::process::{Command, Output, Stdio};

use git2::{Commit, Index, Repository, RepositoryState, ResetType, Status, StatusOptions};
use shared_errors::Error;
use shared_types::{
    CommitOutcome, ConsequenceBlocker, DestructiveOperation, OperationConsequence, RevertRequest,
};

use crate::{
    commit_graph::commit_node,
    conflicts::{conflicted_index_paths, ConflictPathsError, NON_UTF8_CONFLICT_PATH},
    diff::tree_diff,
    git_environment::scrub_repository_location,
    rebase::MERGE_PARENT_THRESHOLD,
    repository::{git_err, open_repository},
    reset::{bounded_diff_paths, resolve_commit},
    validation::repository_operation_in_progress,
};

const REVERT: &str = "revert_commit";
const REVERT_CONSEQUENCE: &str = "revert_commit_consequence";
const ACTIVE_OPERATION: &str = "repository has an operation in progress";
const UNBORN_HEAD: &str = "revert requires a committed HEAD";
const DIRTY_WORKTREE: &str = "revert requires a clean index and working tree";
const PARENT_COUNT_OVERFLOW: &str = "commit parent count exceeds the mainline index range";
const GIT_PROGRAM: &str = "git";
const GIT_DIRECTORY_FLAG: &str = "-C";
const GIT_REVERT: &str = "revert";
const GIT_NO_EDIT: &str = "--no-edit";
const GIT_NO_COMMIT: &str = "--no-commit";
const GIT_MAINLINE: &str = "--mainline";
const GIT_CONTINUE: &str = "--continue";
const GIT_ABORT: &str = "--abort";
const GIT_VAR: &str = "var";
const AUTHOR_IDENT: &str = "GIT_AUTHOR_IDENT";
const COMMITTER_IDENT: &str = "GIT_COMMITTER_IDENT";
const MISSING_IDENTITY: &str = "revert requires a configured author and committer identity";
const NO_ACTIVE_REVERT: &str = "no paused revert is recoverable in this repository";
const GIT_FAILURE: &str = "git revert failed without diagnostic output";
const MAX_ERROR_CHARS: usize = 4096;
const GIT_EDITOR: &str = "GIT_EDITOR";
const NONINTERACTIVE_EDITOR: &str = "true";
const FIRST_MAINLINE_INDEX: u32 = 1;
const NON_MERGE_MAINLINE: u32 = 0;

pub fn revert_commit(repo_path: &str, request: &RevertRequest) -> Result<CommitOutcome, Error> {
    run_revert(repo_path, request, false)
}

pub fn revert_no_commit(repo_path: &str, request: &RevertRequest) -> Result<CommitOutcome, Error> {
    run_revert(repo_path, request, true)
}

fn run_revert(
    repo_path: &str,
    request: &RevertRequest,
    no_commit: bool,
) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    require_clean_operation(&repo, &request.commit_oid)?;
    let target = resolve_commit(&repo, &request.commit_oid, REVERT)?;
    if request.mainline_parent_index.is_none() && target.parent_count() > MERGE_PARENT_THRESHOLD {
        return Err(Error::RevertMainlineRequired { commit_oid: target.id().to_string() });
    }
    let requested_mainline = match request.mainline_parent_index {
        Some(index) => index,
        None => FIRST_MAINLINE_INDEX,
    };
    let mainline = validated_mainline(&target, &request.commit_oid, requested_mainline)?;
    let head = head_commit(&repo, &request.commit_oid)?;
    if !no_commit {
        require_clean_worktree(&repo, &request.commit_oid)?;
        require_identity(&repo, &request.commit_oid)?;
    }
    let mut command = git_command(&repo)?;
    command.arg(GIT_REVERT).arg(GIT_NO_EDIT);
    if no_commit {
        command.arg(GIT_NO_COMMIT);
    }
    if mainline != NON_MERGE_MAINLINE {
        command.arg(GIT_MAINLINE).arg(mainline.to_string());
    }
    let output = command
        .arg(target.id().to_string())
        .output()
        .map_err(|err| Error::Git { operation: REVERT, detail: err.to_string() })?;
    if !output.status.success() {
        let mut index = match repo.index() {
            Ok(index) => index,
            Err(err) => {
                if !no_commit {
                    restore_failed_revert(&repo, &head)?;
                }
                return Err(git_err(REVERT, err));
            }
        };
        if let Err(err) = index.read(true) {
            if !no_commit {
                restore_failed_revert(&repo, &head)?;
            }
            return Err(git_err(REVERT, err));
        }
        if index.has_conflicts() {
            return Err(Error::RevertConflict {
                commit_oid: request.commit_oid.clone(),
                paths: conflict_paths(&index)?,
            });
        }
        let detail = bounded_stderr(&output);
        if !no_commit {
            restore_failed_revert(&repo, &head)?;
        }
        return Err(Error::RevertRefused {
            commit_oid: request.commit_oid.clone(),
            detail: if detail.is_empty() { GIT_FAILURE.to_string() } else { detail },
        });
    }
    let oid = repo
        .head()
        .map_err(|err| git_err(REVERT, err))?
        .peel_to_commit()
        .map_err(|err| git_err(REVERT, err))?
        .id();
    Ok(CommitOutcome { commit_oid: oid.to_string(), stdout: String::new(), stderr: String::new() })
}

pub fn revert_commit_aborting_conflicts(
    repo_path: &str,
    request: &RevertRequest,
) -> Result<CommitOutcome, Error> {
    match revert_commit(repo_path, request) {
        Err(conflict @ Error::RevertConflict { .. }) => {
            abort_revert(repo_path)?;
            Err(conflict)
        }
        result => result,
    }
}

pub fn continue_revert(repo_path: &str) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    require_revert(&repo)?;
    run_revert_control(&repo, GIT_CONTINUE)?;
    let oid = repo
        .head()
        .map_err(|err| git_err(REVERT, err))?
        .peel_to_commit()
        .map_err(|err| git_err(REVERT, err))?
        .id();
    Ok(CommitOutcome { commit_oid: oid.to_string(), stdout: String::new(), stderr: String::new() })
}

pub fn abort_revert(repo_path: &str) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    require_revert(&repo)?;
    run_revert_control(&repo, GIT_ABORT)?;
    let oid = repo
        .head()
        .map_err(|err| git_err(REVERT, err))?
        .peel_to_commit()
        .map_err(|err| git_err(REVERT, err))?
        .id();
    Ok(CommitOutcome { commit_oid: oid.to_string(), stdout: String::new(), stderr: String::new() })
}

fn require_identity(repo: &Repository, commit_oid: &str) -> Result<(), Error> {
    for identity in [AUTHOR_IDENT, COMMITTER_IDENT] {
        let output = git_command(repo)?
            .arg(GIT_VAR)
            .arg(identity)
            .output()
            .map_err(|err| Error::Git { operation: REVERT, detail: err.to_string() })?;
        if !output.status.success() {
            return Err(refused(commit_oid, MISSING_IDENTITY));
        }
    }
    Ok(())
}

fn restore_failed_revert(repo: &Repository, head: &Commit<'_>) -> Result<(), Error> {
    repo.reset(head.as_object(), ResetType::Hard, None).map_err(|err| git_err(REVERT, err))?;
    if repo.state() != RepositoryState::Clean {
        repo.cleanup_state().map_err(|err| git_err(REVERT, err))?;
    }
    Ok(())
}

fn require_revert(repo: &Repository) -> Result<(), Error> {
    if !matches!(repo.state(), RepositoryState::Revert | RepositoryState::RevertSequence) {
        return Err(Error::Validation { reason: NO_ACTIVE_REVERT.to_string() });
    }
    Ok(())
}

fn run_revert_control(repo: &Repository, action: &str) -> Result<(), Error> {
    let output = git_command(repo)?
        .arg(GIT_REVERT)
        .arg(action)
        .output()
        .map_err(|err| Error::Git { operation: REVERT, detail: err.to_string() })?;
    if output.status.success() {
        return Ok(());
    }
    let detail = bounded_stderr(&output);
    Err(Error::Git {
        operation: REVERT,
        detail: if detail.is_empty() { GIT_FAILURE.to_string() } else { detail },
    })
}

fn git_command(repo: &Repository) -> Result<Command, Error> {
    let mut command = Command::new(GIT_PROGRAM);
    let workdir = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: "revert requires a worktree".to_owned() })?;
    command.arg(GIT_DIRECTORY_FLAG).arg(workdir);
    scrub_repository_location(&mut command, repo)?;
    command.env(GIT_EDITOR, NONINTERACTIVE_EDITOR);
    command.stdin(Stdio::null());
    Ok(command)
}

fn bounded_stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().chars().take(MAX_ERROR_CHARS).collect()
}

pub fn revert_commit_consequence(
    repo_path: &str,
    commit_oid: &str,
    mainline_parent_index: u32,
) -> Result<OperationConsequence, Error> {
    let repo = open_repository(repo_path)?;
    require_clean_operation(&repo, commit_oid)?;
    let target = resolve_commit(&repo, commit_oid, REVERT_CONSEQUENCE)?;
    validated_mainline(&target, commit_oid, mainline_parent_index)?;
    let parent = mainline_parent(&target, mainline_parent_index)?;
    let diff = tree_diff(&repo, Some(&target.id().to_string()), &parent.id().to_string())?;
    let (changed_paths, truncated) = bounded_diff_paths(&diff)?;
    let blockers = if has_uncommitted_changes(&repo)? {
        vec![ConsequenceBlocker::DirtyWorktree]
    } else {
        Vec::new()
    };
    Ok(OperationConsequence {
        operation: DestructiveOperation::RevertCommit {
            commit_oid: target.id().to_string(),
            mainline_parent_index,
        },
        discarded_commits: vec![commit_node(&repo, target.id())?],
        deleted_refs: Vec::new(),
        discarded_paths: Vec::new(),
        changed_paths,
        removed_worktree_paths: Vec::new(),
        truncated,
        blockers,
    })
}

fn validated_mainline(
    target: &Commit<'_>,
    commit_oid: &str,
    mainline_parent_index: u32,
) -> Result<u32, Error> {
    let parent_count = u32::try_from(target.parent_count())
        .map_err(|_| refused(commit_oid, PARENT_COUNT_OVERFLOW))?;
    if mainline_parent_index < FIRST_MAINLINE_INDEX || mainline_parent_index > parent_count {
        return Err(Error::RevertMainlineInvalid {
            commit_oid: commit_oid.to_string(),
            mainline_parent_index,
            parent_count,
        });
    }
    if target.parent_count() > MERGE_PARENT_THRESHOLD {
        return Ok(mainline_parent_index);
    }
    Ok(NON_MERGE_MAINLINE)
}

fn mainline_parent<'repo>(
    target: &Commit<'repo>,
    mainline_parent_index: u32,
) -> Result<Commit<'repo>, Error> {
    let position = usize::try_from(mainline_parent_index - FIRST_MAINLINE_INDEX)
        .map_err(|_| refused(&target.id().to_string(), PARENT_COUNT_OVERFLOW))?;
    target.parent(position).map_err(|err| git_err(REVERT_CONSEQUENCE, err))
}

fn head_commit<'repo>(repo: &'repo Repository, commit_oid: &str) -> Result<Commit<'repo>, Error> {
    match repo.head() {
        Ok(head) => head.peel_to_commit().map_err(|err| git_err(REVERT, err)),
        Err(err) if err.code() == git2::ErrorCode::UnbornBranch => {
            Err(refused(commit_oid, UNBORN_HEAD))
        }
        Err(err) => Err(git_err(REVERT, err)),
    }
}

fn conflict_paths(index: &Index) -> Result<Vec<String>, Error> {
    let paths = conflicted_index_paths(index, REVERT).map_err(|error| match error {
        ConflictPathsError::NonUtf8(_) => {
            Error::Git { operation: REVERT, detail: NON_UTF8_CONFLICT_PATH.to_string() }
        }
        ConflictPathsError::Git { operation, detail } => Error::Git { operation, detail },
    })?;
    Ok(paths.into_iter().collect())
}

fn require_clean_operation(repo: &Repository, commit_oid: &str) -> Result<(), Error> {
    if repository_operation_in_progress(repo) {
        return Err(refused(commit_oid, ACTIVE_OPERATION));
    }
    Ok(())
}

fn require_clean_worktree(repo: &Repository, commit_oid: &str) -> Result<(), Error> {
    if has_uncommitted_changes(repo)? {
        return Err(refused(commit_oid, DIRTY_WORKTREE));
    }
    Ok(())
}

fn has_uncommitted_changes(repo: &Repository) -> Result<bool, Error> {
    let mut options = StatusOptions::new();
    options.include_untracked(false).include_ignored(false).exclude_submodules(true);
    let statuses = repo.statuses(Some(&mut options)).map_err(|err| git_err(REVERT, err))?;
    Ok(statuses.iter().any(|entry| entry.status() != Status::CURRENT))
}

fn refused(commit_oid: &str, detail: &str) -> Error {
    Error::RevertRefused { commit_oid: commit_oid.to_string(), detail: detail.to_string() }
}
