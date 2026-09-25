use std::{path::PathBuf, process::Command};

use git2::{Repository, RepositoryState};
use shared_errors::Error;
use shared_types::{CommitOutcome, RebaseExecution};

use crate::{
    conflicts::{conflicted_index_paths, ConflictPathsError},
    repository::open_repository,
    validation::validated_oid,
};

const OPERATION: &str = "native_rebase";
const GIT_PROGRAM: &str = "git";
const DIRECTORY_FLAG: &str = "-C";
const REBASE_COMMAND: &str = "rebase";
const CONTINUE_FLAG: &str = "--continue";
const ABORT_FLAG: &str = "--abort";
const REBASE_HEAD: &str = "REBASE_HEAD";
const EMPTY_DIAGNOSTIC: &str = "git rebase failed without diagnostic output";
const MISSING_CONFLICT_PATH: &str = "rebase conflict did not identify a path";
const SOURCE_CHANGED: &str = "the source branch or tip changed before rebase";

pub fn run_native_rebase(
    repo_path: &str,
    upstream_oid: &str,
    expected_head_oid: &str,
    step_count: u32,
) -> Result<RebaseExecution, Error> {
    validated_oid(upstream_oid)?;
    let expected_head = validated_oid(expected_head_oid)?;
    let repo = open_repository(repo_path)?;
    let actual_head = repo
        .head()
        .map_err(|error| rebase_error(error.to_string()))?
        .peel_to_commit()
        .map_err(|error| rebase_error(error.to_string()))?
        .id();
    if actual_head != expected_head {
        return Err(rebase_error(SOURCE_CHANGED.to_owned()));
    }
    run(&repo, repo_path, upstream_oid)?;
    Ok(RebaseExecution {
        sequencer_head_oid: head_oid(&repo)?,
        applied_step_count: step_count,
        pause: None,
    })
}

pub fn continue_native_rebase(repo_path: &str) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    run(&repo, repo_path, CONTINUE_FLAG)?;
    Ok(CommitOutcome { commit_oid: head_oid(&repo)? })
}

pub fn abort_native_rebase(repo_path: &str) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    run(&repo, repo_path, ABORT_FLAG)?;
    Ok(CommitOutcome { commit_oid: head_oid(&repo)? })
}

pub fn native_rebase_in_progress(repo_path: &str) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    Ok(matches!(
        repo.state(),
        RepositoryState::Rebase
            | RepositoryState::RebaseInteractive
            | RepositoryState::RebaseMerge
            | RepositoryState::ApplyMailboxOrRebase
    ))
}

fn run(repo: &Repository, repo_path: &str, argument: &str) -> Result<(), Error> {
    let output = Command::new(GIT_PROGRAM)
        .arg(DIRECTORY_FLAG)
        .arg(repo_path)
        .arg(REBASE_COMMAND)
        .arg(argument)
        .output()
        .map_err(|error| rebase_error(error.to_string()))?;
    if output.status.success() {
        return Ok(());
    }
    let index = repo.index().map_err(|error| rebase_error(error.to_string()))?;
    if index.has_conflicts() {
        let paths = conflicted_index_paths(&index, OPERATION).map_err(|error| match error {
            ConflictPathsError::Git { detail, .. } => rebase_error(detail),
            ConflictPathsError::NonUtf8(error) => rebase_error(error.to_string()),
        })?;
        if paths.is_empty() {
            return Err(rebase_error(MISSING_CONFLICT_PATH.to_string()));
        }
        let commit_oid = repo
            .revparse_single(REBASE_HEAD)
            .map_err(|error| rebase_error(error.to_string()))?
            .id()
            .to_string();
        return Err(Error::RebaseConflict {
            commit_oid,
            paths: paths.into_iter().collect(),
            sequencer_path: PathBuf::from(repo_path),
        });
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(rebase_error(if detail.is_empty() { EMPTY_DIAGNOSTIC.to_string() } else { detail }))
}

fn head_oid(repo: &Repository) -> Result<String, Error> {
    Ok(repo
        .head()
        .map_err(|error| rebase_error(error.to_string()))?
        .peel_to_commit()
        .map_err(|error| rebase_error(error.to_string()))?
        .id()
        .to_string())
}

fn rebase_error(detail: String) -> Error {
    Error::Rebase { step: OPERATION, detail }
}
