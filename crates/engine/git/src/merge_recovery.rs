use std::collections::BTreeSet;
#[cfg(unix)]
use std::fs::OpenOptions;
use std::fs::{File, Metadata};
use std::io::Read;
use std::path::Path;

use git2::{Oid, Repository, RepositoryState};
#[cfg(unix)]
use sha2::{Digest, Sha256};
use shared_errors::{Error, MergeRecoveryRejection};
use shared_types::{
    DiscardOperation, MergeOutcome, MergeRecoveryState, MergeRecoveryToken, SwitchReturnOutcome,
};

use crate::conflicts::{ConflictPathsError, conflicted_index_paths};
use crate::repository::{git_err, open_repository};
use crate::sequence_state::{AbortChoice, abort_keeping, changed_by_hand};
use crate::{GitEnvironmentPolicy, StructuralPolicy};

const STATE_REVERT: &str = "revert";
const STATE_CHERRY_PICK: &str = "cherry-pick";
const STATE_BISECT: &str = "bisect";
const STATE_REBASE: &str = "rebase";
const STATE_APPLY_MAILBOX: &str = "apply mailbox";
const STATE_OTHER: &str = "another operation";
const OPERATION: &str = "merge_recovery";
const HEAD: &str = "HEAD";
const MERGE_HEAD: &str = "MERGE_HEAD";
const ORIG_HEAD: &str = "ORIG_HEAD";
const INDEX: &str = "index";
const MAX_HEAD_BYTES: u64 = 256;
const INCOMPATIBLE_MARKERS: [&str; 7] = [
    "gitvane-branch-integration.json",
    "rebase-merge",
    "rebase-apply",
    "sequencer",
    "REBASE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
];

pub fn merge_recovery_state(repo_path: &str) -> Result<MergeRecoveryState, Error> {
    let repo = open_repository(repo_path)?;
    if crate::own_head::is_borrowed(&repo) {
        return Ok(MergeRecoveryState::Idle);
    }
    if repo.state() == RepositoryState::Clean {
        if repo.index().map_err(git_error)?.has_conflicts() {
            return Err(refusal(MergeRecoveryRejection::UnsupportedState));
        }
        return Ok(MergeRecoveryState::Idle);
    }
    let session = recovery_token(&repo)?;
    let pending_conflicts = conflict_paths(&repo)?;
    if pending_conflicts.is_empty() {
        Ok(MergeRecoveryState::Ready { session })
    } else {
        Ok(MergeRecoveryState::Conflicted { session, pending_conflicts })
    }
}

pub fn resume_merge(
    repo_path: &str,
    expected: &MergeRecoveryToken,
    resolution_paths: &[String],
    message: Option<&str>,
    environment: GitEnvironmentPolicy,
    policy: StructuralPolicy,
) -> Result<MergeOutcome, Error> {
    let repo = require_session(repo_path, expected)?;
    let conflicts = conflict_paths(&repo)?;
    if !conflicts.is_empty() {
        return Err(refusal(MergeRecoveryRejection::UnresolvedConflicts { paths: conflicts }));
    }
    refuse_unrelated_staged(&repo, expected, resolution_paths)?;
    require_session(repo_path, expected)?;
    let outcome = crate::continue_merge(repo_path, message, environment, policy)?;
    let after = open_repository(repo_path)?;
    require_completed(&after, expected, &outcome)?;
    let commit = after.head().map_err(git_error)?.peel_to_commit().map_err(git_error)?;
    if commit.parent_count() != 2
        || commit.parent_id(0).map_err(git_error)?.to_string() != expected.head_oid
        || commit.parent_id(1).map_err(git_error)?.to_string() != expected.merge_head_oid
        || commit.id().to_string() != outcome.head_oid
    {
        return Err(refusal(MergeRecoveryRejection::UnsupportedState));
    }
    Ok(outcome)
}

pub fn abort_merge_recovery(
    repo_path: &str,
    expected: &MergeRecoveryToken,
    environment: GitEnvironmentPolicy,
    choice: &AbortChoice,
) -> Result<MergeOutcome, Error> {
    let mut repo = require_session(repo_path, expected)?;
    refuse_unrelated_staged(&repo, expected, &[])?;
    require_session(repo_path, expected)?;
    let changed = changed_by_hand(&mut repo, environment, false)?;
    let head = repo.head().and_then(|head| head.peel_to_tree()).map_err(git_error)?;
    let (mut outcome, discard) = abort_keeping(
        &repo,
        environment,
        choice,
        DiscardOperation::Merge,
        &changed,
        &head,
        || crate::merge::abort_merge_over(repo_path, environment, &changed),
    )?;
    outcome.discard = discard;
    let after = open_repository(repo_path)?;
    require_completed(&after, expected, &outcome)?;
    if outcome.head_oid != expected.head_oid
        || after.head().map_err(git_error)?.peel_to_commit().map_err(git_error)?.id().to_string()
            != expected.head_oid
    {
        return Err(refusal(MergeRecoveryRejection::UnsupportedState));
    }
    Ok(outcome)
}

pub fn discard_merge_recovery(
    repo_path: &str,
    expected: &MergeRecoveryToken,
    environment: GitEnvironmentPolicy,
    confirm_without_backup: bool,
    confirmed_unsaved_paths: &[String],
) -> Result<MergeOutcome, Error> {
    require_session(repo_path, expected)?;
    let outcome = crate::merge_discard::discard_merge(
        repo_path,
        environment,
        confirm_without_backup,
        confirmed_unsaved_paths,
    )?;
    let after = open_repository(repo_path)?;
    require_completed(&after, expected, &outcome)?;
    if outcome.head_oid != expected.head_oid {
        return Err(refusal(MergeRecoveryRejection::UnsupportedState));
    }
    Ok(outcome)
}

fn require_completed(
    repo: &Repository,
    expected: &MergeRecoveryToken,
    outcome: &MergeOutcome,
) -> Result<(), Error> {
    let clashing = outcome.local_changes.as_ref().is_some_and(SwitchReturnOutcome::keeps_stash);
    if repo.state() != RepositoryState::Clean
        || head_ref(repo)? != expected.head_ref
        || (!clashing && repo.index().map_err(git_error)?.has_conflicts())
    {
        return Err(refusal(MergeRecoveryRejection::UnsupportedState));
    }
    Ok(())
}

fn require_session(repo_path: &str, expected: &MergeRecoveryToken) -> Result<Repository, Error> {
    let repo = open_repository(repo_path)?;
    if repo.state() == RepositoryState::Clean {
        return Err(refusal(MergeRecoveryRejection::NotActive));
    }
    if recovery_token(&repo)? != *expected {
        return Err(refusal(MergeRecoveryRejection::Stale));
    }
    Ok(repo)
}

fn state_label(state: RepositoryState) -> &'static str {
    match state {
        RepositoryState::Revert | RepositoryState::RevertSequence => STATE_REVERT,
        RepositoryState::CherryPick | RepositoryState::CherryPickSequence => STATE_CHERRY_PICK,
        RepositoryState::Bisect => STATE_BISECT,
        RepositoryState::Rebase
        | RepositoryState::RebaseInteractive
        | RepositoryState::RebaseMerge => STATE_REBASE,
        RepositoryState::ApplyMailbox | RepositoryState::ApplyMailboxOrRebase => {
            STATE_APPLY_MAILBOX
        }
        RepositoryState::Clean | RepositoryState::Merge => STATE_OTHER,
    }
}

fn recovery_token(repo: &Repository) -> Result<MergeRecoveryToken, Error> {
    if repo.state() != RepositoryState::Merge {
        return Err(refusal(MergeRecoveryRejection::IncompatibleOperation {
            operation: state_label(repo.state()).to_owned(),
        }));
    }
    let index = repo.index().map_err(git_error)?;
    let active = index.path().ok_or_else(|| refusal(MergeRecoveryRejection::UnsupportedState))?;
    let expected = repo.path().join(INDEX);
    if active != expected {
        return Err(refusal(MergeRecoveryRejection::AlternateIndex {
            active: active.to_path_buf(),
            expected,
        }));
    }
    for marker in INCOMPATIBLE_MARKERS {
        if repo.path().join(marker).try_exists().map_err(io_error)? {
            return Err(refusal(MergeRecoveryRejection::IncompatibleOperation {
                operation: (*marker).to_owned(),
            }));
        }
    }
    let worktree_path = repo
        .workdir()
        .ok_or_else(|| refusal(MergeRecoveryRejection::UnsupportedState))?
        .canonicalize()
        .map_err(io_error)?
        .to_str()
        .ok_or_else(|| refusal(MergeRecoveryRejection::InvalidMetadata))?
        .to_owned();
    let head_oid = repo.head().map_err(git_error)?.peel_to_commit().map_err(git_error)?.id();
    let (merge_head_oid, merge_head_fingerprint) = read_head(repo, &repo.path().join(MERGE_HEAD))?;
    let (orig_head_oid, _) = read_head(repo, &repo.path().join(ORIG_HEAD))?;
    if orig_head_oid != head_oid {
        return Err(refusal(MergeRecoveryRejection::Stale));
    }
    repo.find_commit(merge_head_oid).map_err(git_error)?;
    Ok(MergeRecoveryToken {
        worktree_path,
        head_ref: head_ref(repo)?,
        head_oid: head_oid.to_string(),
        merge_head_oid: merge_head_oid.to_string(),
        orig_head_oid: orig_head_oid.to_string(),
        merge_head_fingerprint,
    })
}

fn head_ref(repo: &Repository) -> Result<Option<String>, Error> {
    if repo.head_detached().map_err(git_error)? {
        return Ok(None);
    }
    let head = repo.find_reference(HEAD).map_err(git_error)?;
    Ok(Some(
        head.symbolic_target()
            .map_err(git_error)?
            .ok_or_else(|| refusal(MergeRecoveryRejection::InvalidMetadata))?
            .to_owned(),
    ))
}

fn read_head(repo: &Repository, path: &Path) -> Result<(Oid, String), Error> {
    let mut file = open_metadata(path)?;
    let before = file.metadata().map_err(io_error)?;
    if !before.is_file() || before.len() > MAX_HEAD_BYTES {
        return Err(refusal(MergeRecoveryRejection::InvalidMetadata));
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file).take(MAX_HEAD_BYTES + 1).read_to_end(&mut bytes).map_err(io_error)?;
    let fingerprint = fingerprint(&before, &bytes)?;
    if bytes.len() as u64 > MAX_HEAD_BYTES
        || fingerprint != fingerprint_for_file(&file, &bytes)?
        || fingerprint != fingerprint_for_path(path, &bytes)?
    {
        return Err(refusal(MergeRecoveryRejection::Stale));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| refusal(MergeRecoveryRejection::InvalidMetadata))?;
    let value = text.strip_suffix('\n').map_or(text, |value| value);
    let oid = crate::validation::parse_repository_oid(repo, value)
        .map_err(|_| refusal(MergeRecoveryRejection::InvalidMetadata))?;
    if oid.to_string() != value {
        return Err(refusal(MergeRecoveryRejection::InvalidMetadata));
    }
    Ok((oid, fingerprint))
}

#[cfg(unix)]
fn open_metadata(path: &Path) -> Result<File, Error> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(io_error)
}

#[cfg(not(unix))]
fn open_metadata(_path: &Path) -> Result<File, Error> {
    Err(refusal(MergeRecoveryRejection::UnsupportedState))
}

fn fingerprint_for_file(file: &File, bytes: &[u8]) -> Result<String, Error> {
    fingerprint(&file.metadata().map_err(io_error)?, bytes)
}

fn fingerprint_for_path(path: &Path, bytes: &[u8]) -> Result<String, Error> {
    fingerprint(&std::fs::symlink_metadata(path).map_err(io_error)?, bytes)
}

#[cfg(unix)]
fn fingerprint(metadata: &Metadata, bytes: &[u8]) -> Result<String, Error> {
    use std::os::unix::fs::MetadataExt;
    if !metadata.is_file() {
        return Err(refusal(MergeRecoveryRejection::InvalidMetadata));
    }
    let mut digest = Sha256::new();
    digest.update(metadata.dev().to_le_bytes());
    digest.update(metadata.ino().to_le_bytes());
    digest.update(metadata.len().to_le_bytes());
    digest.update(metadata.mtime().to_le_bytes());
    digest.update(metadata.mtime_nsec().to_le_bytes());
    digest.update(metadata.ctime().to_le_bytes());
    digest.update(metadata.ctime_nsec().to_le_bytes());
    digest.update(bytes);
    Ok(format!("{:x}", digest.finalize()))
}

#[cfg(not(unix))]
fn fingerprint(_metadata: &Metadata, _bytes: &[u8]) -> Result<String, Error> {
    Err(refusal(MergeRecoveryRejection::UnsupportedState))
}

fn conflict_paths(repo: &Repository) -> Result<Vec<String>, Error> {
    let index = repo.index().map_err(git_error)?;
    conflicted_index_paths(&index, OPERATION).map(|paths| paths.into_iter().collect()).map_err(
        |error| match error {
            ConflictPathsError::Git { operation, detail } => Error::Git { operation, detail },
            ConflictPathsError::NonUtf8(_) => refusal(MergeRecoveryRejection::InvalidMetadata),
        },
    )
}

fn refuse_unrelated_staged(
    repo: &Repository,
    session: &MergeRecoveryToken,
    resolution_paths: &[String],
) -> Result<(), Error> {
    let head =
        crate::validation::parse_repository_oid(repo, &session.head_oid).map_err(git_error)?;
    let source = crate::validation::parse_repository_oid(repo, &session.merge_head_oid)
        .map_err(git_error)?;
    let head_commit = repo.find_commit(head).map_err(git_error)?;
    let source_commit = repo.find_commit(source).map_err(git_error)?;
    let head_tree = head_commit.tree().map_err(git_error)?;
    let merge_index = repo.merge_commits(&head_commit, &source_commit, None).map_err(git_error)?;
    let mut touched = diff_paths(
        &repo.diff_tree_to_index(Some(&head_tree), Some(&merge_index), None).map_err(git_error)?,
    )?;
    touched.extend(conflicted_index_paths(&merge_index, OPERATION).map_err(
        |error| match error {
            ConflictPathsError::Git { operation, detail } => Error::Git { operation, detail },
            ConflictPathsError::NonUtf8(_) => refusal(MergeRecoveryRejection::InvalidMetadata),
        },
    )?);
    let index = repo.index().map_err(git_error)?;
    let staged = diff_paths(
        &repo.diff_tree_to_index(Some(&head_tree), Some(&index), None).map_err(git_error)?,
    )?;
    for path in resolution_paths {
        if !staged.contains(path) {
            return Err(refusal(MergeRecoveryRejection::ResolutionPathNotStaged {
                path: path.clone(),
            }));
        }
        touched.insert(path.clone());
    }
    let paths: Vec<String> = staged.difference(&touched).cloned().collect();
    if !paths.is_empty() {
        return Err(refusal(MergeRecoveryRejection::UnrelatedStagedChanges { paths }));
    }
    Ok(())
}

fn diff_paths(diff: &git2::Diff<'_>) -> Result<BTreeSet<String>, Error> {
    let mut paths = BTreeSet::new();
    for delta in diff.deltas() {
        for file in [delta.old_file(), delta.new_file()] {
            if let Some(path) = file.path() {
                paths.insert(
                    path.to_str()
                        .ok_or_else(|| refusal(MergeRecoveryRejection::InvalidMetadata))?
                        .to_owned(),
                );
            }
        }
    }
    Ok(paths)
}

fn refusal(reason: MergeRecoveryRejection) -> Error {
    Error::MergeRecovery { reason }
}

fn git_error(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn io_error(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}
