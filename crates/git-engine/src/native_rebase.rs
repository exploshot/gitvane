use std::{
    io::{self, Read},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
};

use git2::{DiffOptions, Oid, Repository, RepositoryState};
use shared_errors::{Error, RebaseCause, RebasedLeft};
use shared_types::{CommitOutcome, RebaseExecution, RebaseRecoveryEntry};

use crate::{
    StructuralPolicy,
    conflicts::{ConflictPathsError, conflicted_index_paths},
    git_environment::{
        GitEnvironmentPolicy, isolate_limited_process, select_repository_location, spawn_error,
        wait_within_limit, worktree_git_command,
    },
    rebase::{checkout_rebase_tree, ensure_no_active_rebase_in, list_rebase_recoveries},
    repository::open_repository,
    sequence_state::repository_operation_in_progress,
    structural_replay,
    validation::validated_oid,
};

const OPERATION: &str = "native_rebase";
const DIRECTORY_FLAG: &str = "-C";
const REBASE_COMMAND: &str = "rebase";
const AUTOSTASH_FLAG: &str = "--autostash";
const ONTO_FLAG: &str = "--onto";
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
const MAX_REBASE_STDERR_BYTES: usize = 64 * 1024;
const REBASE_OUTPUT_READ_BUFFER_BYTES: usize = 8192;
const REBASE_STDERR_PIPE_UNAVAILABLE: &str = "rebase stderr pipe is unavailable";
const REBASE_STDERR_READER_FAILED: &str = "rebase stderr reader failed";
const GIT_EDITOR: &str = "GIT_EDITOR";
const GIT_REFLOG_ACTION: &str = "GIT_REFLOG_ACTION";
const PULL_REBASE_REFLOG_ACTION: &str = "pull --rebase";
const HEAD_REFERENCE: &str = "HEAD";
const REBASE_START_REFLOG_MARKER: &str = " (start)";
const REBASE_REFLOG_ACTION_SEPARATOR: &str = ": ";
const NONINTERACTIVE_EDITOR: &str = "true";

#[derive(Clone, Copy)]
pub(crate) enum RebaseOrigin {
    Direct,
    Pull,
}

impl RebaseOrigin {
    fn reflog_action(self) -> Option<&'static str> {
        match self {
            Self::Direct => None,
            Self::Pull => Some(PULL_REBASE_REFLOG_ACTION),
        }
    }

    fn recorded_in(repo: &Repository) -> Result<Self, Error> {
        let reflog =
            repo.reflog(HEAD_REFERENCE).map_err(|error| rebase_error(error.to_string()))?;
        let start_action = reflog
            .iter()
            .find_map(|entry| match entry.message() {
                Ok(message) => {
                    message.and_then(start_entry_action).map(|action| Ok(action.to_owned()))
                }
                Err(error) => Some(Err(rebase_error(error.to_string()))),
            })
            .transpose()?;
        Ok(match start_action.as_deref() {
            Some(PULL_REBASE_REFLOG_ACTION) => Self::Pull,
            _ => Self::Direct,
        })
    }
}

fn start_entry_action(message: &str) -> Option<&str> {
    let (prefix, _) = message.split_once(REBASE_REFLOG_ACTION_SEPARATOR)?;
    prefix.strip_suffix(REBASE_START_REFLOG_MARKER)
}

#[derive(Clone, Copy)]
struct RebaseMode {
    autostash: bool,
    origin: RebaseOrigin,
}

pub(crate) struct StagedChanges {
    head: Oid,
    tree: Oid,
}

pub fn run_native_rebase(
    repo_path: &str,
    upstream_oid: &str,
    expected_head_oid: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    run_native_rebase_with_autostash(
        repo_path,
        upstream_oid,
        None,
        expected_head_oid,
        RebaseMode { autostash: false, origin: RebaseOrigin::Direct },
        environment,
        policy,
    )
}

pub fn run_native_rebase_onto(
    repo_path: &str,
    upstream_oid: &str,
    newbase_oid: &str,
    expected_head_oid: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    run_native_rebase_with_autostash(
        repo_path,
        upstream_oid,
        Some(newbase_oid),
        expected_head_oid,
        RebaseMode { autostash: false, origin: RebaseOrigin::Direct },
        environment,
        policy,
    )
}

pub(crate) fn run_native_pull_rebase(
    repo_path: &str,
    upstream_oid: &str,
    expected_head_oid: &str,
    autostash: bool,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    run_native_rebase_with_autostash(
        repo_path,
        upstream_oid,
        None,
        expected_head_oid,
        RebaseMode { autostash, origin: RebaseOrigin::Pull },
        environment,
        policy,
    )
}

fn run_native_rebase_with_autostash(
    repo_path: &str,
    upstream_oid: &str,
    newbase_oid: Option<&str>,
    expected_head_oid: &str,
    mode: RebaseMode,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<RebaseExecution, Error> {
    let RebaseMode { autostash, origin } = mode;
    let upstream = validated_oid(upstream_oid)?;
    let newbase = newbase_oid.map(validated_oid).transpose()?;
    let expected_head = validated_oid(expected_head_oid)?;
    let repo = open_repository(repo_path)?;
    if native_rebase_state(&repo) {
        return Err(Error::RebaseInProgress);
    }
    if repository_operation_in_progress(&repo)? {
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
    let staged = if autostash { staged_entries(&repo, expected_head)? } else { None };
    let newbase_text = newbase.map(|oid| oid.to_string());
    let replay_base = match newbase {
        Some(oid) => oid,
        None => upstream,
    };
    let replay_base_in_history = replay_base == expected_head
        || repo
            .graph_descendant_of(expected_head, replay_base)
            .map_err(|error| rebase_error(error.to_string()))?;
    if !replay_base_in_history {
        preflight_untracked_collision(&repo, expected_head, replay_base)?;
    }
    let arguments = match &newbase_text {
        Some(newbase) => vec![ONTO_FLAG, newbase.as_str(), upstream_oid],
        None => vec![upstream_oid],
    };
    match run_with_policy(&repo, repo_path, &arguments, autostash, origin, environment, policy) {
        Err(conflict @ Error::RebaseConflict { .. }) => return Err(conflict),
        Err(error) => {
            if native_rebase_state(&repo) {
                abort_native_rebase(repo_path, environment)?;
            }
            restore_staged_if_any(&repo, staged)?;
            return Err(error);
        }
        Ok(()) => {}
    }
    if autostash && unmerged_index(&repo)? {
        return Err(Error::RebasedLocalChanges { left: RebasedLeft::ConflictsKeptInStash });
    }
    restore_staged_if_any(&repo, staged)?;
    let after = repo
        .head()
        .map_err(|error| rebase_error(error.to_string()))?
        .peel_to_commit()
        .map_err(|error| rebase_error(error.to_string()))?
        .id();
    let replayed_nothing = after == actual_head
        || (newbase.is_none()
            && repo
                .graph_descendant_of(actual_head, upstream)
                .map_err(|error| rebase_error(error.to_string()))?);
    let applied_step_count = if replayed_nothing {
        NO_STEPS_APPLIED
    } else {
        let (applied, _) = repo
            .graph_ahead_behind(after, replay_base)
            .map_err(|error| rebase_error(error.to_string()))?;
        u32::try_from(applied).map_err(|_| rebase_error(APPLIED_COUNT_OVERFLOW.to_owned()))?
    };
    Ok(RebaseExecution { sequencer_head_oid: head_oid(&repo)?, applied_step_count, pause: None })
}

fn preflight_untracked_collision(repo: &Repository, head: Oid, target: Oid) -> Result<(), Error> {
    let head_tree = repo
        .find_commit(head)
        .and_then(|commit| commit.tree())
        .map_err(|error| rebase_error(error.to_string()))?;
    let staged = repo
        .diff_tree_to_index(Some(&head_tree), None, None)
        .map_err(|error| rebase_error(error.to_string()))?;
    let mut options = DiffOptions::new();
    options.update_index(false);
    let unstaged = repo
        .diff_index_to_workdir(None, Some(&mut options))
        .map_err(|error| rebase_error(error.to_string()))?;
    if staged.deltas().next().is_some() || unstaged.deltas().next().is_some() {
        return Ok(());
    }
    let tree = repo
        .find_object(target, None)
        .and_then(|object| object.peel_to_tree())
        .map_err(|error| rebase_error(error.to_string()))?;
    checkout_rebase_tree(repo, &tree, None, false, true)
}

pub(crate) fn staged_entries(repo: &Repository, head: Oid) -> Result<Option<StagedChanges>, Error> {
    let tree = repo
        .find_commit(head)
        .map_err(|error| rebase_error(error.to_string()))?
        .tree()
        .map_err(|error| rebase_error(error.to_string()))?;
    let index = repo.index().map_err(|error| rebase_error(error.to_string()))?;
    let diff = repo
        .diff_tree_to_index(Some(&tree), Some(&index), None)
        .map_err(|error| rebase_error(error.to_string()))?;
    if diff.deltas().next().is_none() {
        return Ok(None);
    }
    let tree = crate::commit::staged_tree(repo, |error| rebase_error(error.to_string()))?.id();
    Ok(Some(StagedChanges { head, tree }))
}

fn unmerged_index(repo: &Repository) -> Result<bool, Error> {
    let mut index = repo.index().map_err(|error| rebase_error(error.to_string()))?;
    index.read(true).map_err(|error| rebase_error(error.to_string()))?;
    Ok(index.has_conflicts())
}

pub(crate) fn restore_staged_if_any(
    repo: &Repository,
    staged: Option<StagedChanges>,
) -> Result<(), Error> {
    match staged {
        Some(staged) => restore_staged_entries(repo, staged),
        None => Ok(()),
    }
}

fn restore_staged_entries(repo: &Repository, staged: StagedChanges) -> Result<(), Error> {
    let old_tree = repo
        .find_commit(staged.head)
        .map_err(|error| rebase_error(error.to_string()))?
        .tree()
        .map_err(|error| rebase_error(error.to_string()))?;
    let rebased_tree = repo
        .head()
        .map_err(|error| rebase_error(error.to_string()))?
        .peel_to_commit()
        .map_err(|error| rebase_error(error.to_string()))?
        .tree()
        .map_err(|error| rebase_error(error.to_string()))?;
    let staged_tree =
        repo.find_tree(staged.tree).map_err(|error| rebase_error(error.to_string()))?;
    let mut merged = repo
        .merge_trees(&old_tree, &rebased_tree, &staged_tree, None)
        .map_err(|error| rebase_error(error.to_string()))?;
    if merged.has_conflicts() {
        return Err(Error::RebasedLocalChanges { left: RebasedLeft::StagingNotRestored });
    }
    let merged_tree_oid =
        merged.write_tree_to(repo).map_err(|error| rebase_error(error.to_string()))?;
    let merged_tree =
        repo.find_tree(merged_tree_oid).map_err(|error| rebase_error(error.to_string()))?;
    let diff = repo
        .diff_tree_to_tree(Some(&rebased_tree), Some(&merged_tree), None)
        .map_err(|error| rebase_error(error.to_string()))?;
    let mut paths = Vec::new();
    for delta in diff.deltas() {
        for path in [delta.old_file().path(), delta.new_file().path()].into_iter().flatten() {
            if !paths.iter().any(|item: &PathBuf| item == path) {
                paths.push(path.to_path_buf());
            }
        }
    }
    let mut index = repo.index().map_err(|error| rebase_error(error.to_string()))?;
    index.read(true).map_err(|error| rebase_error(error.to_string()))?;
    for path in paths {
        match merged.get_path(&path, 0) {
            Some(entry) => index.add(&entry).map_err(|error| rebase_error(error.to_string()))?,
            None if index.get_path(&path, 0).is_some() => {
                index.remove_path(&path).map_err(|error| rebase_error(error.to_string()))?
            }
            None => {}
        }
    }
    index.write().map_err(|error| rebase_error(error.to_string()))
}

pub fn continue_native_rebase(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<CommitOutcome, Error> {
    run_native_rebase_step(repo_path, CONTINUE_FLAG, environment, policy)
}

pub fn skip_native_rebase(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<CommitOutcome, Error> {
    run_native_rebase_step(repo_path, SKIP_FLAG, environment, policy)
}

fn run_native_rebase_step(
    repo_path: &str,
    flag: &str,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    require_native_rebase(&repo)?;
    run_with_policy(
        &repo,
        repo_path,
        &[flag],
        false,
        RebaseOrigin::recorded_in(&repo)?,
        environment,
        policy,
    )?;
    Ok(CommitOutcome { commit_oid: head_oid(&repo)?, stdout: None, stderr: None })
}

pub fn abort_native_rebase(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    let repo = open_repository(repo_path)?;
    require_native_rebase(&repo)?;
    run(&repo, repo_path, &[ABORT_FLAG], false, RebaseOrigin::Direct, environment)?;
    Ok(CommitOutcome { commit_oid: head_oid(&repo)?, stdout: None, stderr: None })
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

fn run(
    repo: &Repository,
    repo_path: &str,
    arguments: &[&str],
    autostash: bool,
    origin: RebaseOrigin,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let mut command = git_command(repo, environment)?;
    if let Some(action) = origin.reflog_action() {
        command.env(GIT_REFLOG_ACTION, action);
    }
    command.arg(REBASE_COMMAND);
    if autostash {
        command.arg(AUTOSTASH_FLAG);
    }
    command.args(arguments).stdout(Stdio::null()).stderr(Stdio::piped());
    isolate_limited_process(&mut command);
    let mut child = command.spawn().map_err(|error| spawn_error(OPERATION, &error))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| rebase_error(REBASE_STDERR_PIPE_UNAVAILABLE.to_owned()))?;
    let stderr_reader = thread::spawn(move || read_capped_stderr(stderr));
    let status = wait_within_limit(&mut child, OPERATION)?;
    let stderr = stderr_reader
        .join()
        .map_err(|_| rebase_error(REBASE_STDERR_READER_FAILED.to_owned()))?
        .map_err(|error| rebase_error(error.to_string()))?;
    if status.success() {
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
    let detail: String =
        String::from_utf8_lossy(&stderr).trim().chars().take(MAX_ERROR_CHARS).collect();
    Err(rebase_error(if detail.is_empty() { EMPTY_DIAGNOSTIC.to_string() } else { detail }))
}

fn run_with_policy(
    repo: &Repository,
    repo_path: &str,
    arguments: &[&str],
    autostash: bool,
    origin: RebaseOrigin,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<(), Error> {
    let continuation = [CONTINUE_FLAG];
    let mut continuing = false;
    loop {
        let requested = if continuing { &continuation[..] } else { arguments };
        match run(repo, repo_path, requested, autostash && !continuing, origin, environment) {
            Err(Error::RebaseConflict { commit_oid, sequencer_path, .. })
                if policy.is_enabled() =>
            {
                let mut index = repo.index().map_err(|error| rebase_error(error.to_string()))?;
                structural_replay::resolve_merge_conflicts(repo, &mut index)?;
                if index.has_conflicts() {
                    return Err(Error::RebaseConflict {
                        commit_oid,
                        sequencer_path,
                        paths: conflicted_index_paths(&index, OPERATION)
                            .map_err(|error| match error {
                                ConflictPathsError::Git { detail, .. } => rebase_error(detail),
                                ConflictPathsError::NonUtf8(error) => {
                                    rebase_error(error.to_string())
                                }
                            })?
                            .into_iter()
                            .collect(),
                    });
                }
                continuing = true;
            }
            result => return result,
        }
    }
}

fn git_command(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<Command, Error> {
    let mut command = worktree_git_command();
    command
        .arg(DIRECTORY_FLAG)
        .arg(repo.workdir().ok_or_else(|| rebase_error("rebase requires a worktree".to_owned()))?);
    select_repository_location(&mut command, repo, environment)?;
    command.env(GIT_EDITOR, NONINTERACTIVE_EDITOR);
    command.stdin(Stdio::null());
    Ok(command)
}

fn read_capped_stderr(mut reader: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(MAX_REBASE_STDERR_BYTES);
    let mut buffer = [0; REBASE_OUTPUT_READ_BUFFER_BYTES];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            return Ok(bytes);
        }
        let remaining = MAX_REBASE_STDERR_BYTES.saturating_sub(bytes.len());
        let retained = read.min(remaining);
        bytes.extend_from_slice(&buffer[..retained]);
    }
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
    Error::Rebase { step: OPERATION.to_owned(), detail, cause: RebaseCause::Other }
}
