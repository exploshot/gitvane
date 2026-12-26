use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;

use git2::{ErrorCode, Oid, Repository, RepositoryState, Status, StatusOptions};
use shared_errors::{Error, render_conflict_location};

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
const IN_THE_WAY_OPERATION: &str = "changes_in_the_way";
const IN_THE_WAY: &str = "commit or stash first: local changes are in the way";
const STAGED: Status = Status::from_bits_retain(
    Status::INDEX_NEW.bits()
        | Status::INDEX_MODIFIED.bits()
        | Status::INDEX_DELETED.bits()
        | Status::INDEX_RENAMED.bits()
        | Status::INDEX_TYPECHANGE.bits()
        | Status::CONFLICTED.bits(),
);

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

pub(crate) fn changes_in_the_way(
    repo: &Repository,
    picked: &[(Oid, usize)],
) -> Result<Option<String>, Error> {
    let failed = |error| git_err(IN_THE_WAY_OPERATION, error);
    let mut options = StatusOptions::new();
    options.include_untracked(false).exclude_submodules(true).update_index(false);
    let statuses = repo.statuses(Some(&mut options)).map_err(failed)?;
    if statuses.is_empty() {
        return Ok(None);
    }
    let mut touched = BTreeSet::new();
    for (oid, parent) in picked {
        let commit = repo.find_commit(*oid).map_err(failed)?;
        let before = match commit.parents().nth(*parent) {
            Some(parent) => Some(parent.tree().map_err(failed)?),
            None => None,
        };
        let after = commit.tree().map_err(failed)?;
        let diff = repo.diff_tree_to_tree(before.as_ref(), Some(&after), None).map_err(failed)?;
        for delta in diff.deltas() {
            let sides = [delta.old_file(), delta.new_file()];
            touched.extend(sides.iter().filter_map(|side| side.path_bytes()).map(<[u8]>::to_vec));
        }
    }
    let blocking: Vec<String> = statuses
        .iter()
        .filter(|entry| entry.status().intersects(STAGED) || touched.contains(entry.path_bytes()))
        .map(|entry| String::from_utf8_lossy(entry.path_bytes()).into_owned())
        .collect();
    Ok((!blocking.is_empty())
        .then(|| format!("{IN_THE_WAY}{}", render_conflict_location(&blocking))))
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
