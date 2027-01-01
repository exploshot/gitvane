use std::io::Write;

use git2::{FileMode, Index, ObjectType, Oid, Repository, Tree, TreeWalkMode, TreeWalkResult};
use shared_errors::Error;

use super::SUBMODULE_HEAD_TREE_OPERATION;
use super::limits::{CANCEL_CHECK_INTERVAL, MAX_CHILD_INDEX_BYTES, MAX_HEAD_TREE_DEPTH};
use super::safe_read::PATH_SEPARATOR;
use super::safe_read::{BoundedRead, Located, OpenMode, Resolver, read_bounded};
use crate::repository::{git_err, open_repository_path};
use crate::status::shared_index_name;

const INDEX_FILE: &str = "index";
const MAX_COMMIT_BYTES: usize = 1_048_576;
pub(super) const MAX_TREE_BYTES: usize = 8_388_608;
pub(super) const MAX_TOTAL_TREE_BYTES: usize = 67_108_864;

#[derive(Clone, Copy)]
pub(super) enum TreeDepthPolicy {
    Abort,
    Skip,
}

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
    let format = repository.object_format();
    let Ok(shared) = shared_index_name(&bytes, format) else {
        return Ok(IndexRead::Unavailable);
    };
    if let Some(shared) = shared {
        let Located::Opened(file) = resolver.locate(&shared, OpenMode::Read) else {
            return Ok(IndexRead::Unavailable);
        };
        let bytes = match read_bounded(&file, MAX_CHILD_INDEX_BYTES, checkpoint)? {
            BoundedRead::Complete(bytes) => bytes,
            BoundedRead::TooLarge => return Ok(IndexRead::TooLarge),
            BoundedRead::Unreadable => return Ok(IndexRead::Unavailable),
        };
        if std::fs::write(directory.path().join(&shared), bytes).is_err() {
            return Ok(IndexRead::Unavailable);
        }
    }
    checkpoint()?;
    let Ok(mut index) = Index::open_ext(&snapshot, format) else {
        return Ok(IndexRead::Unavailable);
    };
    if index.iter().any(|entry| entry.mode == u32::from(FileMode::Tree)) {
        let expanded = open_repository_path(repository.path())?.set_index(&mut index);
        if expanded.is_err() {
            return Ok(IndexRead::Unavailable);
        }
    }
    Ok(IndexRead::Available { index, modified_seconds: modified_seconds(&metadata) })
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

pub(super) fn walk_bounded_tree<F, L>(
    repository: &Repository,
    tree: &Tree<'_>,
    max_entries: usize,
    depth_policy: TreeDepthPolicy,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    collection_limit_reached: L,
    mut collect: F,
) -> Result<bool, Error>
where
    F: FnMut(&str, &git2::TreeEntry<'_>) -> Result<TreeWalkResult, Error>,
    L: Fn() -> bool,
{
    let mut visited = 0usize;
    let mut bytes = 0usize;
    let mut incomplete = false;
    let mut aborted = false;
    let mut failure = None;
    let walked = tree.walk(TreeWalkMode::PreOrder, |root, entry| {
        visited += 1;
        if visited.is_multiple_of(CANCEL_CHECK_INTERVAL)
            && let Err(error) = checkpoint()
        {
            failure = Some(error);
            return TreeWalkResult::Abort;
        }
        if visited > max_entries || collection_limit_reached() {
            incomplete = true;
            aborted = true;
            return TreeWalkResult::Abort;
        }
        if root.matches(PATH_SEPARATOR).count() >= MAX_HEAD_TREE_DEPTH {
            incomplete = true;
            return match depth_policy {
                TreeDepthPolicy::Abort => {
                    aborted = true;
                    TreeWalkResult::Abort
                }
                TreeDepthPolicy::Skip => TreeWalkResult::Skip,
            };
        }
        if entry.kind() == Some(ObjectType::Tree) {
            match tree_size(repository, entry.id()) {
                Ok(Some(size)) if size <= MAX_TOTAL_TREE_BYTES.saturating_sub(bytes) => {
                    bytes += size;
                }
                Ok(Some(_)) | Ok(None) => {
                    incomplete = true;
                    return TreeWalkResult::Skip;
                }
                Err(error) => {
                    failure = Some(error);
                    return TreeWalkResult::Abort;
                }
            }
        }
        match collect(root, entry) {
            Ok(TreeWalkResult::Ok) => TreeWalkResult::Ok,
            Ok(TreeWalkResult::Skip) => {
                incomplete = true;
                TreeWalkResult::Skip
            }
            Ok(TreeWalkResult::Abort) => {
                incomplete = true;
                aborted = true;
                TreeWalkResult::Abort
            }
            Err(error) => {
                failure = Some(error);
                TreeWalkResult::Abort
            }
        }
    });
    if let Some(error) = failure {
        return Err(error);
    }
    if aborted {
        return Ok(false);
    }
    walked.map_err(|error| git_err(SUBMODULE_HEAD_TREE_OPERATION, error))?;
    Ok(!incomplete)
}

pub(super) fn read_head(repository: &Repository) -> Result<Head<'_>, Error> {
    let target = match crate::own_head::held(repository)? {
        Some((None, _)) => return Ok(Head::Unborn),
        Some((own, _)) => own,
        None => match repository.head() {
            Ok(reference) => reference.target(),
            Err(error) if error.code() == git2::ErrorCode::UnbornBranch => return Ok(Head::Unborn),
            Err(_) => return Ok(Head::Unavailable),
        },
    };
    let Some(oid) = target else {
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
