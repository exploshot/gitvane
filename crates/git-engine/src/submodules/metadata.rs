use std::io::Write;

use git2::{Index, ObjectType, Oid, Repository, Tree};
use shared_errors::Error;

use super::SUBMODULE_HEAD_TREE_OPERATION;
use super::limits::MAX_CHILD_INDEX_BYTES;
use super::safe_read::{BoundedRead, Located, OpenMode, Resolver, read_bounded};
use crate::repository::git_err;

const INDEX_FILE: &str = "index";
const MAX_COMMIT_BYTES: usize = 1_048_576;
pub(super) const MAX_TREE_BYTES: usize = 8_388_608;
pub(super) const MAX_TOTAL_TREE_BYTES: usize = 67_108_864;

pub(super) enum Head<'repo> {
    Tree(Tree<'repo>),
    Unborn,
    Unavailable,
}

pub(super) enum IndexRead {
    Available { index: Index, modified_seconds: Option<i64> },
    TooLarge,
    Unavailable,
}

pub(super) fn read_index(
    repository: &Repository,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<IndexRead, Error> {
    let mut resolver = Resolver::new(repository.path());
    let file = match resolver.locate(INDEX_FILE, OpenMode::Read) {
        Located::Opened(file) => file,
        Located::Absent => {
            return Ok(match Index::new() {
                Ok(index) => IndexRead::Available { index, modified_seconds: None },
                Err(_) => IndexRead::Unavailable,
            });
        }
        Located::Symlink | Located::Refused | Located::Unreadable => {
            return Ok(IndexRead::Unavailable);
        }
    };
    let metadata = match file.metadata() {
        Ok(metadata) if metadata.is_file() => metadata,
        Ok(_) | Err(_) => return Ok(IndexRead::Unavailable),
    };
    let bytes = match read_bounded(&file, MAX_CHILD_INDEX_BYTES, checkpoint)? {
        BoundedRead::Complete(bytes) => bytes,
        BoundedRead::TooLarge => return Ok(IndexRead::TooLarge),
        BoundedRead::Unreadable => return Ok(IndexRead::Unavailable),
    };
    let directory = match tempfile::tempdir() {
        Ok(directory) => directory,
        Err(_) => return Ok(IndexRead::Unavailable),
    };
    let snapshot = directory.path().join(INDEX_FILE);
    let mut output = match std::fs::File::create(&snapshot) {
        Ok(output) => output,
        Err(_) => return Ok(IndexRead::Unavailable),
    };
    if output.write_all(&bytes).is_err() {
        return Ok(IndexRead::Unavailable);
    }
    checkpoint()?;
    Ok(match Index::open(&snapshot) {
        Ok(index) => IndexRead::Available { index, modified_seconds: modified_seconds(&metadata) },
        Err(_) => IndexRead::Unavailable,
    })
}

#[cfg(unix)]
fn modified_seconds(metadata: &std::fs::Metadata) -> Option<i64> {
    use std::os::unix::fs::MetadataExt;
    Some(metadata.mtime())
}

#[cfg(not(unix))]
fn modified_seconds(_metadata: &std::fs::Metadata) -> Option<i64> {
    None
}

pub(super) fn tree_size(repository: &Repository, oid: Oid) -> Result<Option<usize>, Error> {
    let database =
        repository.odb().map_err(|error| git_err(SUBMODULE_HEAD_TREE_OPERATION, error))?;
    let (size, kind) =
        database.read_header(oid).map_err(|error| git_err(SUBMODULE_HEAD_TREE_OPERATION, error))?;
    if kind != ObjectType::Tree || size > MAX_TREE_BYTES {
        return Ok(None);
    }
    Ok(Some(size))
}

pub(super) fn read_head(repository: &Repository) -> Result<Head<'_>, Error> {
    let reference = match repository.head() {
        Ok(reference) => reference,
        Err(error) if error.code() == git2::ErrorCode::UnbornBranch => return Ok(Head::Unborn),
        Err(_) => return Ok(Head::Unavailable),
    };
    let Some(oid) = reference.target() else {
        return Ok(Head::Unavailable);
    };
    let Ok(database) = repository.odb() else {
        return Ok(Head::Unavailable);
    };
    match database.read_header(oid) {
        Ok((size, ObjectType::Commit)) if size <= MAX_COMMIT_BYTES => {}
        Ok(_) | Err(_) => return Ok(Head::Unavailable),
    }
    let Ok(commit) = repository.find_commit(oid) else {
        return Ok(Head::Unavailable);
    };
    let (tree_size, tree_kind) = database
        .read_header(commit.tree_id())
        .map_err(|error| git_err(SUBMODULE_HEAD_TREE_OPERATION, error))?;
    if tree_kind != ObjectType::Tree || tree_size > MAX_TREE_BYTES {
        return Ok(Head::Unavailable);
    }
    match commit.tree() {
        Ok(tree) => Ok(Head::Tree(tree)),
        Err(error) => Err(git_err(SUBMODULE_HEAD_TREE_OPERATION, error)),
    }
}
