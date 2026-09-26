use std::{
    path::PathBuf,
    process::{Command, Output, Stdio},
};

use git2::{IndexEntry, Repository, RepositoryState};
use shared_errors::Error;
use shared_types::{CommitOutcome, RebaseExecution, RebaseRecoveryEntry};

use crate::{
    conflicts::{conflicted_index_paths, ConflictPathsError},
    git_environment::scrub_repository_location,
    rebase::{ensure_no_active_rebase_in, list_rebase_recoveries},
    repository::open_repository,
    validation::validated_oid,
};

const OPERATION: &str = "native_rebase";
const GIT_PROGRAM: &str = "git";
const DIRECTORY_FLAG: &str = "-C";
const REBASE_COMMAND: &str = "rebase";
const AUTOSTASH_FLAG: &str = "--autostash";
const CONTINUE_FLAG: &str = "--continue";
const SKIP_FLAG: &str = "--skip";
const ABORT_FLAG: &str = "--abort";
const REBASE_HEAD: &str = "REBASE_HEAD";
const EMPTY_DIAGNOSTIC: &str = "git rebase failed without diagnostic output";
const MISSING_CONFLICT_PATH: &str = "rebase conflict did not identify a path";
const SOURCE_CHANGED: &str = "the source branch or tip changed before rebase";
const NO_ACTIVE_REBASE: &str = "no paused rebase is recoverable in this repository";
const OPERATION_IN_PROGRESS: &str = "complete the current Git operation before starting a rebase";
const APPLIED_COUNT_OVERFLOW: &str = "applied rebase commit count exceeds the supported range";
const NO_STEPS_APPLIED: u32 = 0;
const MAX_ERROR_CHARS: usize = 4096;
const GIT_EDITOR: &str = "GIT_EDITOR";
const NONINTERACTIVE_EDITOR: &str = "true";

struct StagedEntry {
    path: PathBuf,
    entry: Option<IndexEntry>,
}

pub fn run_native_rebase(
    repo_path: &str,
    upstream_oid: &str,
    expected_head_oid: &str,
) -> Result<RebaseExecution, Error> {
    run_native_rebase_with_autostash(repo_path, upstream_oid, expected_head_oid, false)
}

pub(crate) fn run_native_rebase_autostash(
    repo_path: &str,
    upstream_oid: &str,
    expected_head_oid: &str,
) -> Result<RebaseExecution, Error> {
    run_native_rebase_with_autostash(repo_path, upstream_oid, expected_head_oid, true)
}

fn run_native_rebase_with_autostash(
    repo_path: &str,
    upstream_oid: &str,
    expected_head_oid: &str,
    autostash: bool,
) -> Result<RebaseExecution, Error> {
    let upstream = validated_oid(upstream_oid)?;
    let expected_head = validated_oid(expected_head_oid)?;
    let repo = open_repository(repo_path)?;
    if native_rebase_state(&repo) {
        return Err(Error::RebaseInProgress);
    }
    if repo.state() != RepositoryState::Clean {
        return Err(Error::Validation { reason: OPERATION_IN_PROGRESS.to_owned() });
    }
    let actual_head = repo
        .head()
        .map_err(|error| rebase_error(error.to_string()))?
        .peel_to_commit()
        .map_err(|error| rebase_error(error.to_string()))?
        .id();
    if actual_head != expected_head {
        return Err(rebase_error(SOURCE_CHANGED.to_owned()));
    }
    let recoveries = list_rebase_recoveries(repo_path)?;
    if recoveries.entries.iter().any(|entry| {
        matches!(entry, RebaseRecoveryEntry::Available(recovery) if recovery.can_continue || recovery.can_abort)
    }) {
        return Err(Error::RebaseInProgress);
    }
    ensure_no_active_rebase_in(&repo)?;
    let staged = if autostash { staged_entries(&repo, expected_head)? } else { Vec::new() };
    match run(&repo, repo_path, upstream_oid, autostash) {
        Err(conflict @ Error::RebaseConflict { .. }) => return Err(conflict),
        Err(error) => {
            if native_rebase_state(&repo) {
                abort_native_rebase(repo_path)?;
            }
            return Err(error);
        }
        Ok(()) => {}
    }
    if autostash {
        restore_staged_entries(&repo, staged)?;
    }
    let after = repo
        .head()
        .map_err(|error| rebase_error(error.to_string()))?
        .peel_to_commit()
        .map_err(|error| rebase_error(error.to_string()))?
        .id();
    let replayed_nothing = repo
        .graph_descendant_of(actual_head, upstream)
        .map_err(|error| rebase_error(error.to_string()))?;
    let applied_step_count = if replayed_nothing {
        NO_STEPS_APPLIED
    } else {
        let (applied, _) = repo
            .graph_ahead_behind(after, upstream)
            .map_err(|error| rebase_error(error.to_string()))?;
        u32::try_from(applied).map_err(|_| rebase_error(APPLIED_COUNT_OVERFLOW.to_owned()))?
    };
    Ok(RebaseExecution { sequencer_head_oid: head_oid(&repo)?, applied_step_count, pause: None })
}

fn staged_entries(repo: &Repository, head: git2::Oid) -> Result<Vec<StagedEntry>, Error> {
    let tree = repo
        .find_commit(head)
        .map_err(|error| rebase_error(error.to_string()))?
        .tree()
        .map_err(|error| rebase_error(error.to_string()))?;
    let index = repo.index().map_err(|error| rebase_error(error.to_string()))?;
    let diff = repo
        .diff_tree_to_index(Some(&tree), Some(&index), None)
        .map_err(|error| rebase_error(error.to_string()))?;
    let mut staged = Vec::new();
    for delta in diff.deltas() {
        for path in [delta.old_file().path(), delta.new_file().path()].into_iter().flatten() {
            if staged.iter().any(|item: &StagedEntry| item.path == path) {
                continue;
            }
            staged.push(StagedEntry { path: path.to_path_buf(), entry: index.get_path(path, 0) });
        }
    }
    Ok(staged)
}

fn restore_staged_entries(repo: &Repository, staged: Vec<StagedEntry>) -> Result<(), Error> {
    if staged.is_empty() {
        return Ok(());
    }
    let mut index = repo.index().map_err(|error| rebase_error(error.to_string()))?;
    index.read(true).map_err(|error| rebase_error(error.to_string()))?;
    for item in staged {
        match item.entry {
            Some(entry) => index.add(&entry).map_err(|error| rebase_error(error.to_string()))?,
            None => {
                index.remove_path(&item.path).map_err(|error| rebase_error(error.to_string()))?
            }
        }
    }
    index.write().map_err(|error| rebase_error(error.to_string()))
}

pub fn continue_native_rebase(repo_path: &str) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    require_native_rebase(&repo)?;
    run(&repo, repo_path, CONTINUE_FLAG, false)?;
    Ok(CommitOutcome { commit_oid: head_oid(&repo)?, stdout: String::new(), stderr: String::new() })
}

pub fn skip_native_rebase(repo_path: &str) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    require_native_rebase(&repo)?;
    run(&repo, repo_path, SKIP_FLAG, false)?;
    Ok(CommitOutcome { commit_oid: head_oid(&repo)?, stdout: String::new(), stderr: String::new() })
}

pub fn abort_native_rebase(repo_path: &str) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    require_native_rebase(&repo)?;
    run(&repo, repo_path, ABORT_FLAG, false)?;
    Ok(CommitOutcome { commit_oid: head_oid(&repo)?, stdout: String::new(), stderr: String::new() })
}

pub fn native_rebase_in_progress(repo_path: &str) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    Ok(native_rebase_state(&repo))
}

fn require_native_rebase(repo: &Repository) -> Result<(), Error> {
    if !native_rebase_state(repo) {
        return Err(Error::Validation { reason: NO_ACTIVE_REBASE.to_owned() });
    }
    Ok(())
}

pub(crate) fn native_rebase_state(repo: &Repository) -> bool {
    matches!(
        repo.state(),
        RepositoryState::Rebase
            | RepositoryState::RebaseInteractive
            | RepositoryState::RebaseMerge
            | RepositoryState::ApplyMailboxOrRebase
    )
}

fn run(repo: &Repository, repo_path: &str, argument: &str, autostash: bool) -> Result<(), Error> {
    let mut command = git_command(repo)?;
    command.arg(REBASE_COMMAND);
    if autostash {
        command.arg(AUTOSTASH_FLAG);
    }
    let output = command.arg(argument).output().map_err(|error| rebase_error(error.to_string()))?;
    if output.status.success() {
        return Ok(());
    }
    let mut index = repo.index().map_err(|error| rebase_error(error.to_string()))?;
    index.read(true).map_err(|error| rebase_error(error.to_string()))?;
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
    let detail = bounded_stderr(&output);
    Err(rebase_error(if detail.is_empty() { EMPTY_DIAGNOSTIC.to_string() } else { detail }))
}

fn git_command(repo: &Repository) -> Result<Command, Error> {
    let mut command = Command::new(GIT_PROGRAM);
    command
        .arg(DIRECTORY_FLAG)
        .arg(repo.workdir().ok_or_else(|| rebase_error("rebase requires a worktree".to_owned()))?);
    scrub_repository_location(&mut command, repo)?;
    command.env(GIT_EDITOR, NONINTERACTIVE_EDITOR);
    command.stdin(Stdio::null());
    Ok(command)
}

fn bounded_stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).trim().chars().take(MAX_ERROR_CHARS).collect()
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
    Error::Rebase { step: OPERATION.to_owned(), detail }
}
