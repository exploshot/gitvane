use git2::{Repository, RepositoryState};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use std::process::{Command, Output, Stdio};

use crate::repository::{git_err, open_repository};

const GIT: &str = "git";
const MERGE: &str = "merge";
const HEAD: &str = "HEAD";
const MAX_ERROR_CHARS: usize = 4096;
const INVALID_MESSAGE: &str = "merge message contains NUL";
const INVALID_STATE: &str = "repository is not in a merge";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeOutcome {
    pub status: MergeStatus,
    pub head_oid: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeStatus {
    Merged,
    Conflicted,
    Paused,
    UpToDate,
    Aborted,
}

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
    let mut command = command(&repo);
    command.arg(MERGE).arg("--no-edit");
    if no_ff {
        command.arg("--no-ff");
    }
    if let Some(message) = message {
        command.arg("-m").arg(message);
    }
    let output = command
        .arg("--")
        .arg(resolved)
        .output()
        .map_err(|error| process_error(error.to_string()))?;
    let after = open_repository(repo_path)?;
    if !output.status.success() {
        let index = after.index().map_err(|error| git_err(MERGE, error))?;
        if after.state() == RepositoryState::Merge && index.has_conflicts() {
            return Ok(MergeOutcome {
                status: MergeStatus::Conflicted,
                head_oid: head_oid(&after)?,
            });
        }
        return Err(output_error(&output));
    }
    let oid = head_oid(&after)?;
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
    let output = command(&repo)
        .arg(MERGE)
        .arg("--continue")
        .output()
        .map_err(|error| process_error(error.to_string()))?;
    if !output.status.success() {
        return Err(output_error(&output));
    }
    let after = open_repository(repo_path)?;
    Ok(MergeOutcome { status: MergeStatus::Merged, head_oid: head_oid(&after)? })
}

pub fn abort_merge(repo_path: &str) -> Result<MergeOutcome, Error> {
    let repo = open_repository(repo_path)?;
    if repo.state() != RepositoryState::Merge {
        return Err(Error::Validation { reason: INVALID_STATE.to_owned() });
    }
    let output = command(&repo)
        .arg(MERGE)
        .arg("--abort")
        .output()
        .map_err(|error| process_error(error.to_string()))?;
    if !output.status.success() {
        return Err(output_error(&output));
    }
    let after = open_repository(repo_path)?;
    Ok(MergeOutcome { status: MergeStatus::Aborted, head_oid: head_oid(&after)? })
}

fn command(repo: &Repository) -> Command {
    let mut command = Command::new(GIT);
    let path = match repo.workdir() {
        Some(path) => path,
        None => repo.path(),
    };
    command.arg("-C").arg(path);
    command.stdin(Stdio::inherit());
    command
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
