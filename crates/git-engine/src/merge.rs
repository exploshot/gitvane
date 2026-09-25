use git2::{Repository, RepositoryState};
use shared_errors::Error;
pub use shared_types::{MergeOutcome, MergeStatus};
use std::process::{Command, Output, Stdio};

use crate::git_environment::scrub_repository_location;
use crate::repository::{git_err, open_repository};

const GIT: &str = "git";
const MERGE: &str = "merge";
const COMMIT: &str = "commit";
const NO_EDIT: &str = "--no-edit";
const NO_FF: &str = "--no-ff";
const ABORT: &str = "--abort";
const MESSAGE: &str = "-m";
const ARGUMENT_TERMINATOR: &str = "--";
const WORKING_DIRECTORY_FLAG: &str = "-C";
const REPOSITORY_PATH_REQUIRED: &str = "merge requires a repository worktree";
const TARGET_CHANGED: &str = "merge target changed after resolution";
const HEAD: &str = "HEAD";
const MAX_ERROR_CHARS: usize = 4096;
const INVALID_MESSAGE: &str = "merge message contains NUL";
const INVALID_STATE: &str = "repository is not in a merge";

pub fn start_merge(
    repo_path: &str,
    revision: &str,
    no_ff: bool,
    message: Option<&str>,
) -> Result<MergeOutcome, Error> {
    if message.is_some_and(|value| value.contains('\0')) {
        return Err(Error::Validation { reason: INVALID_MESSAGE.to_owned() });
    }
    let resolved = crate::revision::resolve_revision(repo_path, revision)?;
    let repo = open_repository(repo_path)?;
    let before = head_oid(&repo)?;
    let mut command = command(&repo)?;
    command.arg(MERGE).arg(NO_EDIT);
    if no_ff {
        command.arg(NO_FF);
    }
    if let Some(message) = message {
        command.arg(MESSAGE).arg(message);
    }
    let output = command
        .arg(ARGUMENT_TERMINATOR)
        .arg(revision)
        .output()
        .map_err(|error| process_error(error.to_string()))?;
    let after = open_repository(repo_path)?;
    if !output.status.success() {
        return paused_merge_or_error(&after, &output);
    }
    let oid = head_oid(&after)?;
    if after.state() != RepositoryState::Merge && oid != before && oid != resolved {
        let commit = after
            .head()
            .map_err(|error| git_err(MERGE, error))?
            .peel_to_commit()
            .map_err(|error| git_err(MERGE, error))?;
        if commit.parent_count() != 2
            || commit.parent_id(1).map_err(|error| git_err(MERGE, error))?.to_string() != resolved
        {
            return Err(Error::Validation { reason: TARGET_CHANGED.to_owned() });
        }
    }
    let status = if after.state() == RepositoryState::Merge {
        MergeStatus::Paused
    } else if oid == before {
        MergeStatus::UpToDate
    } else {
        MergeStatus::Merged
    };
    Ok(MergeOutcome { status, head_oid: oid })
}

pub fn continue_merge(repo_path: &str) -> Result<MergeOutcome, Error> {
    let repo = open_repository(repo_path)?;
    if repo.state() != RepositoryState::Merge {
        return Err(Error::Validation { reason: INVALID_STATE.to_owned() });
    }
    let output = command(&repo)?
        .arg(COMMIT)
        .arg(NO_EDIT)
        .output()
        .map_err(|error| process_error(error.to_string()))?;
    let after = open_repository(repo_path)?;
    if !output.status.success() {
        return paused_merge_or_error(&after, &output);
    }
    Ok(MergeOutcome { status: MergeStatus::Merged, head_oid: head_oid(&after)? })
}

pub fn abort_merge(repo_path: &str) -> Result<MergeOutcome, Error> {
    let repo = open_repository(repo_path)?;
    if repo.state() != RepositoryState::Merge {
        return Err(Error::Validation { reason: INVALID_STATE.to_owned() });
    }
    let output = command(&repo)?
        .arg(MERGE)
        .arg(ABORT)
        .output()
        .map_err(|error| process_error(error.to_string()))?;
    if !output.status.success() {
        return Err(output_error(&output));
    }
    let after = open_repository(repo_path)?;
    Ok(MergeOutcome { status: MergeStatus::Aborted, head_oid: head_oid(&after)? })
}

fn command(repo: &Repository) -> Result<Command, Error> {
    let mut command = Command::new(GIT);
    let path = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_REQUIRED.to_owned() })?;
    command.arg(WORKING_DIRECTORY_FLAG).arg(path);
    scrub_repository_location(&mut command);
    command.stdin(Stdio::inherit());
    Ok(command)
}

fn paused_merge_or_error(repo: &Repository, output: &Output) -> Result<MergeOutcome, Error> {
    if repo.state() != RepositoryState::Merge {
        return Err(output_error(output));
    }
    let index = repo.index().map_err(|error| git_err(MERGE, error))?;
    let status = if index.has_conflicts() { MergeStatus::Conflicted } else { MergeStatus::Paused };
    Ok(MergeOutcome { status, head_oid: head_oid(repo)? })
}

fn head_oid(repo: &Repository) -> Result<String, Error> {
    let head = repo.head().map_err(|error| git_err(HEAD, error))?;
    let commit = head.peel_to_commit().map_err(|error| git_err(HEAD, error))?;
    Ok(commit.id().to_string())
}

fn process_error(detail: String) -> Error {
    Error::Git { operation: MERGE, detail }
}

fn output_error(output: &Output) -> Error {
    let detail = String::from_utf8_lossy(&output.stderr);
    let bounded = detail.chars().take(MAX_ERROR_CHARS).collect();
    process_error(bounded)
}
