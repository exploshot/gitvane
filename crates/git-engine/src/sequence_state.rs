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
