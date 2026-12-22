use std::process::Command;

use git2::{Repository, RepositoryState, Status, StatusOptions};
use shared_errors::Error;
use shared_types::{CherryPickOutcome, CommitOutcome};

use crate::{
    git_environment::{
        GitEnvironmentPolicy, capture_capped_output, select_repository_location,
        worktree_git_command,
    },
    rebase::MERGE_PARENT_THRESHOLD,
    repository::{git_err, open_repository},
    validation::{
        PendingSequence, pending_sequence, refuse_open_sequence, repository_operation_in_progress,
        sequence_head_moved,
    },
};

pub const OPERATION: &str = "cherry_pick";
const EMPTY_REVISIONS: &str = "cherry-pick requires at least one revision";
const INVALID_REVISION: &str = "cherry-pick revision is invalid";
const MERGE_UNSUPPORTED: &str = "cherry-pick requires a non-merge commit";
const ACTIVE_OPERATION: &str = "repository has an operation in progress";
const UNBORN_HEAD: &str = "cherry-pick requires a committed HEAD";
const DIRTY_WORKTREE: &str = "cherry-pick requires a clean index and working tree";
const MISSING_WORKTREE: &str = "cherry-pick requires a worktree";
const MISSING_IDENTITY: &str = "cherry-pick requires a configured committer identity";
const NO_ACTIVE_CHERRY_PICK: &str = "no paused cherry-pick is recoverable in this repository";
const NO_OPEN_SEQUENCE: &str = "no cherry-pick or revert sequence is waiting in this repository";
const GIT_FAILURE: &str = "git cherry-pick failed without diagnostic output";
const GIT_DIRECTORY_FLAG: &str = "-C";
const GIT_CHERRY_PICK: &str = "cherry-pick";
const GIT_NO_EDIT: &str = "--no-edit";
const GIT_CONTINUE: &str = "--continue";
const GIT_ABORT: &str = "--abort";
const GIT_SKIP: &str = "--skip";
const GIT_QUIT: &str = "--quit";
const GIT_VAR: &str = "var";
const COMMITTER_IDENT: &str = "GIT_COMMITTER_IDENT";
const GIT_EDITOR: &str = "GIT_EDITOR";
const NONINTERACTIVE_EDITOR: &str = "true";
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_ERROR_CHARS: usize = 4096;

pub fn cherry_pick_commits(
    repo_path: &str,
    revisions: &[String],
    environment: GitEnvironmentPolicy,
) -> Result<CherryPickOutcome, Error> {
    if revisions.is_empty() {
        return Err(validation_error(EMPTY_REVISIONS));
    }
    let repo = open_repository(repo_path)?;
    if repository_operation_in_progress(&repo)? {
        return Err(validation_error(ACTIVE_OPERATION));
    }
    head_outcome(&repo)?;
    let commits = resolve_commits(&repo, revisions)?;
    require_clean_worktree(&repo)?;
    require_identity(&repo, environment)?;
    let mut command = git_command(&repo, environment)?;
    command.arg(GIT_CHERRY_PICK).arg(GIT_NO_EDIT).args(commits);
    run_resumable(&repo, &mut command)
}

pub fn continue_cherry_pick(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CherryPickOutcome, Error> {
    resume_control(repo_path, GIT_CONTINUE, environment)
}

pub fn abort_cherry_pick(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    let repo = open_active(repo_path)?;
    let moved = sequence_head_moved(&repo)?;
    let detail = run_control(&repo, GIT_ABORT, environment)?;
    Ok(CommitOutcome { stderr: moved.then_some(detail), ..head_outcome(&repo)? })
}

pub fn forget_sequence(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    if pending_sequence(&repo)?.is_none() {
        return Err(validation_error(NO_OPEN_SEQUENCE));
    }
    run_control(&repo, GIT_QUIT, environment)?;
    head_outcome(&repo)
}

pub fn skip_cherry_pick(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CherryPickOutcome, Error> {
    refuse_open_sequence(&open_repository(repo_path)?)?;
    resume_control(repo_path, GIT_SKIP, environment)
}

pub fn cherry_pick_in_progress(repo_path: &str) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    is_cherry_pick(&repo)
}

fn resolve_commits(repo: &Repository, revisions: &[String]) -> Result<Vec<String>, Error> {
    revisions
        .iter()
        .map(|revision| {
            if revision.is_empty()
                || revision.starts_with('-')
                || revision.chars().any(char::is_control)
            {
                return Err(validation_error(INVALID_REVISION));
            }
            let commit = repo
                .revparse_single(revision)
                .map_err(|error| git_err(OPERATION, error))?
                .peel_to_commit()
                .map_err(|error| git_err(OPERATION, error))?;
            if commit.parent_count() > MERGE_PARENT_THRESHOLD {
                return Err(validation_error(MERGE_UNSUPPORTED));
            }
            Ok(commit.id().to_string())
        })
        .collect()
}

fn open_active(repo_path: &str) -> Result<Repository, Error> {
    let repo = open_repository(repo_path)?;
    if !is_cherry_pick(&repo)? {
        return Err(validation_error(NO_ACTIVE_CHERRY_PICK));
    }
    Ok(repo)
}

fn control_command(
    repo: &Repository,
    action: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Command, Error> {
    let mut command = git_command(repo, environment)?;
    command.arg(GIT_CHERRY_PICK).arg(action);
    Ok(command)
}

fn run_control(
    repo: &Repository,
    action: &str,
    environment: GitEnvironmentPolicy,
) -> Result<String, Error> {
    let (succeeded, detail) = run_command(&mut control_command(repo, action, environment)?)?;
    if !succeeded {
        return Err(Error::Git { operation: OPERATION, detail });
    }
    Ok(detail)
}

fn resume_control(
    repo_path: &str,
    action: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CherryPickOutcome, Error> {
    let repo = open_active(repo_path)?;
    let mut command = control_command(&repo, action, environment)?;
    run_resumable(&repo, &mut command)
}

fn run_resumable(repo: &Repository, command: &mut Command) -> Result<CherryPickOutcome, Error> {
    let (succeeded, detail) = run_command(command)?;
    if succeeded {
        return Ok(CherryPickOutcome { commit: head_outcome(repo)?, conflict: None });
    }
    if !stopped_on_conflict(repo)? {
        return Err(Error::Git { operation: OPERATION, detail });
    }
    Ok(CherryPickOutcome { commit: head_outcome(repo)?, conflict: Some(detail) })
}

fn stopped_on_conflict(repo: &Repository) -> Result<bool, Error> {
    if !is_cherry_pick(repo)? {
        return Ok(false);
    }
    let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    index.read(true).map_err(|error| git_err(OPERATION, error))?;
    Ok(index.has_conflicts())
}

pub(crate) fn is_cherry_pick(repo: &Repository) -> Result<bool, Error> {
    Ok(matches!(repo.state(), RepositoryState::CherryPick | RepositoryState::CherryPickSequence)
        || pending_sequence(repo)? == Some(PendingSequence::Pick))
}

fn head_outcome(repo: &Repository) -> Result<CommitOutcome, Error> {
    let head = match repo.head() {
        Ok(head) => head,
        Err(error) if error.code() == git2::ErrorCode::UnbornBranch => {
            return Err(validation_error(UNBORN_HEAD));
        }
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let commit = head.peel_to_commit().map_err(|error| git_err(OPERATION, error))?;
    Ok(CommitOutcome { commit_oid: commit.id().to_string(), stdout: None, stderr: None })
}

fn require_clean_worktree(repo: &Repository) -> Result<(), Error> {
    let mut options = StatusOptions::new();
    options.include_untracked(false).include_ignored(false).update_index(false);
    let statuses = repo.statuses(Some(&mut options)).map_err(|error| git_err(OPERATION, error))?;
    if statuses.iter().any(|entry| entry.status() != Status::CURRENT) {
        return Err(validation_error(DIRTY_WORKTREE));
    }
    Ok(())
}

fn require_identity(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<(), Error> {
    let mut command = git_command(repo, environment)?;
    command.arg(GIT_VAR).arg(COMMITTER_IDENT);
    let output =
        capture_capped_output(&mut command, OPERATION, Some(MAX_OUTPUT_BYTES), MAX_OUTPUT_BYTES)?;
    if !output.status.success() {
        return Err(validation_error(MISSING_IDENTITY));
    }
    Ok(())
}

fn run_command(command: &mut Command) -> Result<(bool, String), Error> {
    let output =
        capture_capped_output(command, OPERATION, Some(MAX_OUTPUT_BYTES), MAX_OUTPUT_BYTES)?;
    let succeeded = output.status.success();
    let detail: String =
        String::from_utf8_lossy(&output.stderr).trim().chars().take(MAX_ERROR_CHARS).collect();
    let unexplained = !succeeded && detail.is_empty();
    Ok((succeeded, if unexplained { GIT_FAILURE.to_owned() } else { detail }))
}

fn git_command(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<Command, Error> {
    let workdir = repo.workdir().ok_or_else(|| validation_error(MISSING_WORKTREE))?;
    let mut command = worktree_git_command();
    command.arg(GIT_DIRECTORY_FLAG).arg(workdir);
    select_repository_location(&mut command, repo, environment)?;
    command.env(GIT_EDITOR, NONINTERACTIVE_EDITOR);
    Ok(command)
}

fn validation_error(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
