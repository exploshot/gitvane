use git2::{Oid, Repository, RepositoryState};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::DiscardCaptureOutcome;
pub use shared_types::{MergeCleanup, MergeOutcome, MergeStatus};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use crate::StructuralPolicy;
use crate::checkout_filters::{has_filter_commands, restoring_on_failure};
use crate::command_failure::{MAX_ERROR_CHARS, bounded_failure_detail};
use crate::git_environment::{
    GitEnvironmentPolicy, capture_capped_output, select_repository_location, worktree_git_command,
};
use crate::repository::{git_err, open_repository};
use crate::sequence_state::repository_operation_in_progress;
use crate::structural_replay;

const MERGE: &str = "merge";
const NO_EDIT: &str = "--no-edit";
const NO_FF: &str = "--no-ff";
const FF_ONLY: &str = "--ff-only";
const NO_STAT: &str = "--no-stat";
const NO_OVERWRITE_IGNORE: &str = "--no-overwrite-ignore";
const ABORT: &str = "--abort";
const CONTINUE: &str = "--continue";
const MESSAGE: &str = "-m";
const COMMIT: &str = "commit";
const PRESERVE_MESSAGE_CLEANUP: &str = "--cleanup=whitespace";
const MERGE_MESSAGE_FILE: &str = "MERGE_MSG";
const MERGE_MESSAGE_PARENT: &str = "merge message path has no parent directory";
const MERGE_FAILURE_SEPARATOR: &str = "; ";
const MERGE_MESSAGE_RESTORE_FAILED: &str = "MERGE_MSG restore failed: ";
const ARGUMENT_TERMINATOR: &str = "--";
const WORKING_DIRECTORY_FLAG: &str = "-C";
const REPOSITORY_PATH_REQUIRED: &str = "merge requires a repository worktree";
const HEAD: &str = "HEAD";
const NOT_FAST_FORWARD: &str = "the current tip is not an ancestor of the target";
const INVALID_MESSAGE: &str = "merge message contains NUL";
const BLANK_MESSAGE: &str = "merge message is blank";
const INVALID_STATE: &str = "repository is not in a merge";
const MERGE_ALREADY_ACTIVE: &str = "repository already has an operation in progress";
const GIT_EDITOR: &str = "GIT_EDITOR";
const GIT_REFLOG_ACTION: &str = "GIT_REFLOG_ACTION";
const PULL_REFLOG_ACTION: &str = "pull";
const NONINTERACTIVE_EDITOR: &str = ":";
const STRUCTURAL_MERGE_RECORD: &str = "gitvane-structural-merge.json";
const MERGE_HEAD: &str = "MERGE_HEAD";
const MAX_STRUCTURAL_MERGE_RECORD_BYTES: usize = 4 * 1024 * 1024;
const MAX_MERGE_HEAD_BYTES: usize = 64 * 1024;
const MAX_MERGE_OUTPUT_BYTES: usize = 256 * 1024;
const INDEX_MERGED_STAGE: i32 = 0;
const STRUCTURAL_INDEX_ENTRY_MISSING: &str = "structurally resolved path is absent from index";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StructuralMergeRecord {
    head_oid: String,
    merge_head_oid: String,
    paths: Vec<StructuralMergePath>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StructuralMergePath {
    path: String,
    oid: String,
}

pub fn start_merge(
    repo_path: &str,
    revision: &str,
    no_ff: bool,
    message: Option<&str>,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<MergeOutcome, Error> {
    let flag = no_ff.then_some(NO_FF);
    run_merge(repo_path, revision, flag, message, environment, policy)
}

pub fn start_fast_forward_merge(
    repo_path: &str,
    revision: &str,
    message: Option<&str>,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<MergeOutcome, Error> {
    run_merge(repo_path, revision, Some(FF_ONLY), message, environment, policy)
}

fn run_merge(
    repo_path: &str,
    revision: &str,
    flag: Option<&str>,
    message: Option<&str>,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<MergeOutcome, Error> {
    if message.is_some_and(|value| value.contains('\0')) {
        return Err(Error::Validation { reason: INVALID_MESSAGE.to_owned() });
    }
    let repo = open_repository(repo_path)?;
    if repository_operation_in_progress(&repo)? {
        return Err(Error::Validation { reason: MERGE_ALREADY_ACTIVE.to_owned() });
    }
    let target = crate::revision::resolve_revision(repo_path, revision)?;
    if flag == Some(FF_ONLY) {
        refuse_diverged(repo_path, revision)?;
    }
    let before = head_oid(&repo)?;
    crate::partial_history::require_common_history(
        &repo,
        crate::validation::validated_oid(&before)?,
        crate::validation::validated_oid(&target)?,
    )?;
    let mut command = command(&repo, environment)?;
    command.arg(MERGE).arg(NO_EDIT).arg(NO_STAT);
    if let Some(flag) = flag {
        command.arg(flag);
    }
    if let Some(message) = message {
        command.arg(MESSAGE).arg(message);
    }
    command.arg(ARGUMENT_TERMINATOR).arg(revision);
    let output = capture_capped_output(
        &mut command,
        MERGE,
        Some(MAX_MERGE_OUTPUT_BYTES),
        MAX_MERGE_OUTPUT_BYTES,
    )?;
    let after = open_repository(repo_path)?;
    if !output.status.success() {
        if flag == Some(FF_ONLY) && after.state() == RepositoryState::Clean {
            refuse_diverged(repo_path, revision)?;
        }
        if after.state() == RepositoryState::Clean {
            crate::switch::check_integration_changes(
                &after,
                crate::validation::validated_oid(&target)?,
                crate::switch::IntegrationChangesMode::Merge { no_ff: flag == Some(NO_FF) },
            )?;
        }
        return paused_merge_or_error(&after, &output, policy);
    }
    let oid = head_oid(&after)?;
    let status = if after.state() == RepositoryState::Merge {
        MergeStatus::Paused
    } else if oid == before {
        MergeStatus::UpToDate
    } else {
        MergeStatus::Merged
    };
    Ok(MergeOutcome {
        local_changes: None,
        status,
        head_oid: oid,
        structurally_resolved_paths: Vec::new(),
        cleanup: MergeCleanup::default(),
        discard: DiscardCaptureOutcome::default(),
    })
}

fn refuse_diverged(repo_path: &str, revision: &str) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let target = crate::validation::parse_repository_oid(
        &repo,
        &crate::revision::resolve_revision(repo_path, revision)?,
    )
    .map_err(|error| git_err(MERGE, error))?;
    let head_ref = repo.head().map_err(|error| git_err(HEAD, error))?;
    let head = head_ref.peel_to_commit().map_err(|error| git_err(HEAD, error))?.id();
    let descends = |ancestor: Oid, descendant: Oid| {
        repo.graph_descendant_of(descendant, ancestor).map_err(|error| git_err(MERGE, error))
    };
    if head == target || descends(head, target)? || descends(target, head)? {
        return Ok(());
    }
    Err(Error::BranchFastForwardRefused {
        branch_name: head_ref.shorthand().map_err(|error| git_err(HEAD, error))?.to_owned(),
        detail: NOT_FAST_FORWARD.to_owned(),
    })
}

pub(crate) fn fast_forward_merge(
    repo_path: &str,
    branch_ref: &str,
    previous: Oid,
    target: Oid,
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    let head = repo.head().map_err(|error| git_err(MERGE, error))?;
    if head.name().map_err(|error| git_err(MERGE, error))? != branch_ref
        || head.target() != Some(previous)
    {
        return Ok(false);
    }
    let write = || -> Result<(), Error> {
        let mut command = command(&repo, environment)?;
        command
            .env(GIT_REFLOG_ACTION, PULL_REFLOG_ACTION)
            .arg(MERGE)
            .arg(FF_ONLY)
            .arg(NO_STAT)
            .arg(NO_OVERWRITE_IGNORE)
            .arg(ARGUMENT_TERMINATOR)
            .arg(target.to_string());
        let output = capture_capped_output(
            &mut command,
            MERGE,
            Some(MAX_MERGE_OUTPUT_BYTES),
            MAX_MERGE_OUTPUT_BYTES,
        )?;
        if !output.status.success() {
            return Err(output_error(&output));
        }
        Ok(())
    };
    if has_filter_commands(&repo)? {
        let tree = |oid| {
            repo.find_commit(oid)
                .and_then(|commit| commit.tree())
                .map_err(|error| git_err(MERGE, error))
        };
        let diff = repo
            .diff_tree_to_tree(Some(&tree(previous)?), Some(&tree(target)?), None)
            .map_err(|error| git_err(MERGE, error))?;
        restoring_on_failure(&repo, &diff, environment, &[], write)?;
    } else {
        write()?;
    }
    let after = open_repository(repo_path)?;
    let head = after.head().map_err(|error| git_err(MERGE, error))?;
    Ok(head.name().map_err(|error| git_err(MERGE, error))? == branch_ref
        && head.target() == Some(target))
}

pub fn continue_merge(
    repo_path: &str,
    message: Option<&str>,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<MergeOutcome, Error> {
    if message.is_some_and(|value| value.contains('\0')) {
        return Err(Error::Validation { reason: INVALID_MESSAGE.to_owned() });
    }
    if message.is_some_and(|value| value.trim().is_empty()) {
        return Err(Error::Validation { reason: BLANK_MESSAGE.to_owned() });
    }
    let repo = open_repository(repo_path)?;
    if repo.state() != RepositoryState::Merge {
        return Err(Error::Validation { reason: INVALID_STATE.to_owned() });
    }
    let mut command = command(&repo, environment)?;
    let mut backup = None;
    command.env(GIT_EDITOR, NONINTERACTIVE_EDITOR);
    if let Some(message) = message {
        let message_backup = MergeMessageBackup::capture(repo.path().join(MERGE_MESSAGE_FILE))?;
        write_file_atomically(&message_backup.path, message.as_bytes())?;
        backup = Some(message_backup);
        command.arg(COMMIT).arg(NO_EDIT).arg(PRESERVE_MESSAGE_CLEANUP);
    } else {
        command.arg(MERGE).arg(CONTINUE);
    }
    let captured = capture_capped_output(
        &mut command,
        MERGE,
        Some(MAX_MERGE_OUTPUT_BYTES),
        MAX_MERGE_OUTPUT_BYTES,
    );
    let succeeded = captured.as_ref().is_ok_and(|output| output.status.success());
    let restored = match &backup {
        Some(backup) if !succeeded => backup.restore(),
        _ => Ok(()),
    };
    let continued = captured.and_then(|output| {
        let after = open_repository(repo_path)?;
        if !output.status.success() {
            return paused_merge_or_error(&after, &output, policy);
        }
        Ok(MergeOutcome {
            local_changes: None,
            status: MergeStatus::Merged,
            head_oid: head_oid(&after)?,
            structurally_resolved_paths: Vec::new(),
            cleanup: MergeCleanup::default(),
            discard: DiscardCaptureOutcome::default(),
        })
    });
    match (continued, restored) {
        (Ok(outcome), Ok(())) => Ok(outcome),
        (Ok(_), Err(restore_failure)) => Err(restore_failure),
        (Err(failure), Ok(())) => Err(failure),
        (Err(failure), Err(restore_failure)) => Err(process_error(format!(
            "{}{MERGE_FAILURE_SEPARATOR}{MERGE_MESSAGE_RESTORE_FAILED}{}",
            failure_detail(&failure),
            failure_detail(&restore_failure)
        ))),
    }
}

fn failure_detail(error: &Error) -> String {
    match error {
        Error::Git { detail, .. } => detail.clone(),
        other => other.to_string(),
    }
}

fn write_file_atomically(path: &std::path::Path, bytes: &[u8]) -> Result<(), Error> {
    let directory = path.parent().ok_or_else(|| process_error(MERGE_MESSAGE_PARENT.to_owned()))?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)
        .map_err(|error| process_error(error.to_string()))?;
    temporary.write_all(bytes).map_err(|error| process_error(error.to_string()))?;
    temporary.as_file().sync_all().map_err(|error| process_error(error.to_string()))?;
    temporary.persist(path).map_err(|error| process_error(error.error.to_string()))?;
    Ok(())
}

struct MergeMessageBackup {
    path: PathBuf,
    original: Option<Vec<u8>>,
}

impl MergeMessageBackup {
    fn capture(path: PathBuf) -> Result<Self, Error> {
        let original = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(process_error(error.to_string())),
        };
        Ok(Self { path, original })
    }

    fn restore(&self) -> Result<(), Error> {
        match &self.original {
            Some(bytes) => write_file_atomically(&self.path, bytes),
            None => match std::fs::remove_file(&self.path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    Err(process_error(error.to_string()))
                }
                _ => Ok(()),
            },
        }
    }
}

pub fn abort_merge(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<MergeOutcome, Error> {
    let repo = open_repository(repo_path)?;
    if repo.state() != RepositoryState::Merge {
        return Err(Error::Validation { reason: INVALID_STATE.to_owned() });
    }
    let mut command = command(&repo, environment)?;
    command.arg(MERGE).arg(ABORT);
    let output = capture_capped_output(
        &mut command,
        MERGE,
        Some(MAX_MERGE_OUTPUT_BYTES),
        MAX_MERGE_OUTPUT_BYTES,
    )?;
    if !output.status.success() {
        return Err(output_error(&output));
    }
    let after = open_repository(repo_path)?;
    Ok(MergeOutcome {
        local_changes: None,
        status: MergeStatus::Aborted,
        head_oid: head_oid(&after)?,
        structurally_resolved_paths: Vec::new(),
        cleanup: MergeCleanup::default(),
        discard: DiscardCaptureOutcome::default(),
    })
}

pub(crate) fn command(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<Command, Error> {
    let mut command = worktree_git_command();
    let path = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_REQUIRED.to_owned() })?;
    command.arg(WORKING_DIRECTORY_FLAG).arg(path);
    select_repository_location(&mut command, repo, environment)?;
    command.stdin(Stdio::null());
    Ok(command)
}

fn paused_merge_or_error(
    repo: &Repository,
    output: &Output,
    policy: StructuralPolicy,
) -> Result<MergeOutcome, Error> {
    if repo.state() != RepositoryState::Merge {
        return Err(output_error(output));
    }
    let mut index = repo.index().map_err(|error| git_err(MERGE, error))?;
    if !index.has_conflicts() {
        return Err(output_error(output));
    }
    let structurally_resolved_paths = if policy.is_enabled() {
        structural_replay::resolve_merge_conflicts(repo, &mut index)?
    } else {
        Vec::new()
    };
    let head_oid = head_oid(repo)?;
    write_structural_merge_record(repo, &head_oid, &structurally_resolved_paths)?;
    let status = if index.has_conflicts() { MergeStatus::Conflicted } else { MergeStatus::Paused };
    Ok(MergeOutcome {
        local_changes: None,
        status,
        head_oid,
        structurally_resolved_paths,
        cleanup: MergeCleanup::default(),
        discard: DiscardCaptureOutcome::default(),
    })
}

pub fn structurally_resolved_merge_paths(repo_path: &str) -> Result<Vec<String>, Error> {
    let repo = open_repository(repo_path)?;
    if repo.state() != RepositoryState::Merge {
        return Ok(Vec::new());
    }
    let file = match std::fs::File::open(repo.path().join(STRUCTURAL_MERGE_RECORD)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(process_error(error.to_string())),
    };
    let mut bytes = Vec::new();
    file.take(MAX_STRUCTURAL_MERGE_RECORD_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| process_error(error.to_string()))?;
    if bytes.len() > MAX_STRUCTURAL_MERGE_RECORD_BYTES {
        return Err(process_error("structural merge record is too large".to_owned()));
    }
    let record: StructuralMergeRecord =
        serde_json::from_slice(&bytes).map_err(|error| process_error(error.to_string()))?;
    if record.head_oid != head_oid(&repo)? || record.merge_head_oid != merge_head_oid(&repo)? {
        return Ok(Vec::new());
    }
    let index = repo.index().map_err(|error| git_err(MERGE, error))?;
    Ok(record
        .paths
        .into_iter()
        .filter(|entry| {
            structural_replay::safe_path(&entry.path)
                && index
                    .get_path(std::path::Path::new(&entry.path), INDEX_MERGED_STAGE)
                    .is_some_and(|current| current.id.to_string() == entry.oid)
        })
        .map(|entry| entry.path)
        .collect())
}

pub(crate) fn remove_structural_merge_record(repo: &Repository) -> Result<(), Error> {
    match std::fs::remove_file(repo.path().join(STRUCTURAL_MERGE_RECORD)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(process_error(error.to_string())),
    }
}

fn write_structural_merge_record(
    repo: &Repository,
    head_oid: &str,
    paths: &[String],
) -> Result<(), Error> {
    if paths.is_empty() {
        return remove_structural_merge_record(repo);
    }
    let record_path = repo.path().join(STRUCTURAL_MERGE_RECORD);
    let index = repo.index().map_err(|error| git_err(MERGE, error))?;
    let resolved_paths = paths
        .iter()
        .map(|path| {
            let entry = index
                .get_path(std::path::Path::new(path), INDEX_MERGED_STAGE)
                .ok_or_else(|| process_error(STRUCTURAL_INDEX_ENTRY_MISSING.to_owned()))?;
            Ok(StructuralMergePath { path: path.clone(), oid: entry.id.to_string() })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let record = StructuralMergeRecord {
        head_oid: head_oid.to_owned(),
        merge_head_oid: merge_head_oid(repo)?,
        paths: resolved_paths,
    };
    let bytes = serde_json::to_vec(&record).map_err(|error| process_error(error.to_string()))?;
    if bytes.len() > MAX_STRUCTURAL_MERGE_RECORD_BYTES {
        return Err(process_error("structural merge record is too large".to_owned()));
    }
    let mut temporary = tempfile::NamedTempFile::new_in(repo.path())
        .map_err(|error| process_error(error.to_string()))?;
    temporary.write_all(&bytes).map_err(|error| process_error(error.to_string()))?;
    temporary.persist(record_path).map_err(|error| process_error(error.to_string()))?;
    Ok(())
}

fn merge_head_oid(repo: &Repository) -> Result<String, Error> {
    let mut bytes = Vec::with_capacity(MAX_MERGE_HEAD_BYTES);
    std::fs::File::open(repo.path().join(MERGE_HEAD))
        .map_err(|error| process_error(error.to_string()))?
        .take(MAX_MERGE_HEAD_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| process_error(error.to_string()))?;
    if bytes.len() > MAX_MERGE_HEAD_BYTES {
        return Err(Error::OutputLimitExceeded { operation: MERGE, limit: MAX_MERGE_HEAD_BYTES });
    }
    let value = String::from_utf8(bytes).map_err(|error| process_error(error.to_string()))?;
    Ok(value.trim().to_owned())
}

pub(crate) fn head_oid(repo: &Repository) -> Result<String, Error> {
    let head = repo.head().map_err(|error| git_err(HEAD, error))?;
    let commit = head.peel_to_commit().map_err(|error| git_err(HEAD, error))?;
    Ok(commit.id().to_string())
}

pub(crate) fn process_error(detail: String) -> Error {
    Error::Git { operation: MERGE, detail }
}

pub(crate) fn output_error(output: &Output) -> Error {
    process_error(bounded_failure_detail(&output.stdout, &output.stderr, MAX_ERROR_CHARS))
}
