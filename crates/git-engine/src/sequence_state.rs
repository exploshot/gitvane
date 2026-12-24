use std::fs::File;
use std::io::Read;

use git2::{ErrorCode, Repository, RepositoryState};
use shared_errors::Error;

use crate::repository::git_err;
use crate::status::OpenSequence;
use crate::validation::is_absent;

const HEAD_REF: &str = "HEAD";
const READ_SEQUENCE_OPERATION: &str = "read_sequence";
const SEQUENCE_TODO_PATH: &str = "sequencer/todo";
const SEQUENCE_PICK: &str = "pick";
const SEQUENCE_REVERT: &str = "revert";
const SEQUENCE_LAST_STEP_PATH: &str = "sequencer/abort-safety";
pub(crate) const SEQUENCE_START_PATH: &str = "sequencer/head";
const MAX_SEQUENCE_START_BYTES: u64 = 80;
const MAX_RECOVERY_PATH_CHARS: usize = 200;

pub(crate) fn recovery_failure_detail(
    repo: &Repository,
    operation: &'static str,
    detail: String,
) -> Result<String, Error> {
    let paths = repo
        .index()
        .map_err(|error| git_err(operation, error))
        .and_then(|index| recovery_conflict_paths(operation, &index));
    match paths {
        Ok(paths) => Ok(recovery_paths_detail(detail, &paths)),
        Err(Error::Git { .. } | Error::GitContention { .. }) => Ok(detail),
        Err(error) => Err(error),
    }
}

pub(crate) fn recovery_conflict_paths(
    operation: &'static str,
    index: &git2::Index,
) -> Result<Vec<String>, Error> {
    let failed = |error| git_err(operation, error);
    let mut paths = std::collections::BTreeSet::new();
    for conflict in index.conflicts().map_err(failed)? {
        let conflict = conflict.map_err(failed)?;
        for entry in [conflict.ancestor, conflict.our, conflict.their].into_iter().flatten() {
            paths.insert(String::from_utf8_lossy(&entry.path).into_owned());
        }
    }
    Ok(paths.into_iter().collect())
}

pub(crate) fn recovery_paths_detail(detail: String, paths: &[String]) -> String {
    if paths.is_empty() {
        return detail;
    }
    let shown = paths
        .iter()
        .take(shared_errors::MAX_DISPLAYED_CONFLICT_PATHS)
        .map(|path| shared_types::text_safety::revealed(path, MAX_RECOVERY_PATH_CHARS, |_| false).0)
        .collect::<Vec<_>>()
        .join(", ");
    let total = paths.len();
    format!(
        "{detail}; blocking paths ({total} total, showing up to {}): {shown}; resolve and stage conflicts \
         or save local changes outside this operation, then retry continue or abort; \
         `gv conflicts list` lists unresolved conflicts",
        shared_errors::MAX_DISPLAYED_CONFLICT_PATHS
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingSequence {
    Pick,
    Revert,
}

pub(crate) fn repository_operation_in_progress(repo: &Repository) -> Result<bool, Error> {
    refuse_open_sequence(repo)?;
    Ok(repo.state() != RepositoryState::Clean)
}

pub(crate) fn refuse_open_sequence(repo: &Repository) -> Result<(), Error> {
    if pending_sequence(repo)?.is_some() {
        let path = repo.path().display();
        return Err(Error::Validation {
            reason: format!(
                "a cherry-pick or revert is still open in {path}: continue it, forget the sequence \
                 (--quit, keeps HEAD and files) or abort it first"
            ),
        });
    }
    Ok(())
}

pub(crate) fn pending_sequence(repo: &Repository) -> Result<Option<PendingSequence>, Error> {
    if repo.state() != RepositoryState::Clean {
        return Ok(None);
    }
    let Some(todo) = sequence_file_start(repo, SEQUENCE_TODO_PATH)? else {
        return Ok(None);
    };
    Ok(match todo.split_whitespace().next() {
        Some(SEQUENCE_PICK) => Some(PendingSequence::Pick),
        Some(SEQUENCE_REVERT) => Some(PendingSequence::Revert),
        _ => None,
    })
}

pub(crate) fn open_sequence(repo: &Repository) -> Result<Option<OpenSequence>, Error> {
    if pending_sequence(repo)?.is_none() {
        return Ok(None);
    }
    let Some(start) = sequence_file_start(repo, SEQUENCE_START_PATH)? else {
        return Ok(Some(OpenSequence::StartMissing));
    };
    if sequence_head_moved(repo)? {
        return Ok(Some(OpenSequence::HeadMoved));
    }
    let failed = |error| git_err(READ_SEQUENCE_OPERATION, error);
    let head = repo.head().and_then(|head| head.peel_to_commit()).map_err(failed)?;
    let tree = head.tree().map_err(failed)?;
    let staged = repo.diff_tree_to_index(Some(&tree), None, None).map_err(failed)?;
    Ok(Some(if start.trim() != head.id().to_string() || staged.deltas().len() > 0 {
        OpenSequence::AbortDiscards
    } else {
        OpenSequence::AbortKeeps
    }))
}

pub(crate) fn sequence_head_moved(repo: &Repository) -> Result<bool, Error> {
    let Some(expected) = sequence_file_start(repo, SEQUENCE_LAST_STEP_PATH)? else {
        return Ok(repo.path().join(SEQUENCE_START_PATH).exists());
    };
    match repo.refname_to_id(HEAD_REF) {
        Ok(head) => Ok(head.to_string() != expected.trim()),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(true),
        Err(error) => Err(git_err(READ_SEQUENCE_OPERATION, error)),
    }
}

pub(crate) fn sequence_file_start(repo: &Repository, name: &str) -> Result<Option<String>, Error> {
    let failed = |error: std::io::Error| Error::Git {
        operation: READ_SEQUENCE_OPERATION,
        detail: error.to_string(),
    };
    let file = match File::open(repo.path().join(name)) {
        Ok(file) => file,
        Err(error) if is_absent(&error) => return Ok(None),
        Err(error) => return Err(failed(error)),
    };
    let mut start = Vec::new();
    file.take(MAX_SEQUENCE_START_BYTES).read_to_end(&mut start).map_err(failed)?;
    Ok(Some(String::from_utf8_lossy(&start).into_owned()))
}
