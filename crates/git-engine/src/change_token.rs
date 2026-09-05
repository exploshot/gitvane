use std::collections::{BTreeMap, BTreeSet};
use std::fs::Metadata;
use std::path::Path;

use git2::{ErrorCode, Index, ObjectType, Oid, Reference, Repository};
use shared_errors::Error;

use crate::repository::{git_err, open_repository};
use crate::staging::SnapshotPaths;
use crate::worktrees::list_worktrees;

const CHANGE_TOKEN_OPERATION: &str = "repository_change_token";
const HEAD_REFERENCE: &str = "HEAD";
const GIT_DIRECTORY: &str = ".git";
const BRANCH_CONFIG_PREFIX: &[u8] = b"branch.";
const REMOTE_CONFIG_PREFIX: &[u8] = b"remote.";
const UPSTREAM_CONFIG_SUFFIXES: [&[u8]; 2] = [b".remote", b".merge"];
const FETCH_CONFIG_SUFFIX: &[u8] = b".fetch";
const INVALID_WORKDIR: &str = "change token requires a repository working directory";
const INVALID_NESTED: &str = "nested repository does not own the inspected working directory";
const INVALID_REFERENCE: &str = "reference has neither an object nor a symbolic target";

pub fn get_repository_change_token(repo_path: &str) -> Result<String, Error> {
    let active = open_repository(repo_path)?;
    let mut bytes = Vec::new();
    append_bytes(&mut bytes, active.path().as_os_str().as_encoded_bytes());
    let mut worktrees = list_worktrees(repo_path)?;
    worktrees.sort_by(|left, right| left.path.cmp(&right.path));
    for worktree in worktrees {
        append_bytes(&mut bytes, worktree.path.as_bytes());
        bytes.extend_from_slice(&[u8::from(worktree.locked), u8::from(worktree.prunable)]);
        if !worktree.prunable {
            let repo = open_repository(&worktree.path)?;
            append_repository(&repo, &mut bytes)?;
        }
    }
    Oid::hash_object(ObjectType::Blob, &bytes)
        .map(|oid| oid.to_string())
        .map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))
}

fn append_repository(repo: &Repository, bytes: &mut Vec<u8>) -> Result<(), Error> {
    let root = repo.workdir().ok_or_else(|| invalid_token(INVALID_WORKDIR))?;
    append_bytes(bytes, root.as_os_str().as_encoded_bytes());
    append_upstream_configuration(repo, bytes)?;
    let mut references = BTreeMap::new();
    let head =
        repo.find_reference(HEAD_REFERENCE).map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))?;
    references.insert(head.name_bytes().to_vec(), reference_target(&head)?);
    for reference in repo.references().map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))? {
        let reference = reference.map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))?;
        references.insert(reference.name_bytes().to_vec(), reference_target(&reference)?);
    }
    for (name, target) in references {
        append_bytes(bytes, &name);
        append_bytes(bytes, &target);
    }
    let mut index = repo.index().map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))?;
    index.read(true).map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))?;
    let mut tracked = SnapshotPaths::default();
    tracked.add_index(&index)?;
    append_index(&index, bytes)?;
    match repo.head() {
        Ok(head) => {
            let tree = head.peel_to_tree().map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))?;
            let mut head_index =
                Index::new().map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))?;
            head_index.read_tree(&tree).map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))?;
            tracked.add_index(&head_index)?;
        }
        Err(err) if err.code() == ErrorCode::UnbornBranch => {}
        Err(err) => return Err(git_err(CHANGE_TOKEN_OPERATION, err)),
    }
    append_directory(repo, root, root, Some(&tracked), false, bytes)
}

fn append_upstream_configuration(repo: &Repository, bytes: &mut Vec<u8>) -> Result<(), Error> {
    let mut config = repo.config().map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))?;
    let snapshot = config.snapshot().map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))?;
    let mut entries = snapshot.entries(None).map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))?;
        let name = entry.name_bytes();
        let branch_upstream = name.starts_with(BRANCH_CONFIG_PREFIX)
            && UPSTREAM_CONFIG_SUFFIXES.iter().any(|suffix| name.ends_with(suffix));
        let remote_fetch =
            name.starts_with(REMOTE_CONFIG_PREFIX) && name.ends_with(FETCH_CONFIG_SUFFIX);
        if branch_upstream || remote_fetch {
            append_bytes(bytes, name);
            bytes.push(u8::from(entry.has_value()));
            if entry.has_value() {
                append_bytes(bytes, entry.value_bytes());
            }
        }
    }
    Ok(())
}

fn reference_target(reference: &Reference<'_>) -> Result<Vec<u8>, Error> {
    if let Some(target) = reference.target() {
        let mut value = vec![b'o'];
        value.extend_from_slice(target.as_bytes());
        Ok(value)
    } else if let Some(target) = reference.symbolic_target_bytes() {
        let mut value = vec![b's'];
        value.extend_from_slice(target);
        Ok(value)
    } else {
        Err(invalid_token(INVALID_REFERENCE))
    }
}

fn append_index(index: &Index, bytes: &mut Vec<u8>) -> Result<(), Error> {
    if let Some(path) = index.path() {
        append_optional_metadata(path, bytes)?;
    }
    for entry in index.iter() {
        append_bytes(bytes, &entry.path);
        bytes.extend_from_slice(entry.id.as_bytes());
        bytes.extend_from_slice(&entry.mode.to_le_bytes());
        bytes.extend_from_slice(&entry.flags.to_le_bytes());
        bytes.extend_from_slice(&entry.flags_extended.to_le_bytes());
    }
    Ok(())
}

fn append_directory(
    repo: &Repository,
    root: &Path,
    directory: &Path,
    tracked: Option<&SnapshotPaths>,
    ignored: bool,
    bytes: &mut Vec<u8>,
) -> Result<(), Error> {
    let nested_owns_paths = match tracked {
        Some(paths) => paths.children.is_empty(),
        None => true,
    };
    if directory != root && nested_owns_paths && append_nested_repository(directory, bytes)? {
        return Ok(());
    }
    let mut names = BTreeSet::new();
    if let Some(tracked) = tracked {
        names.extend(tracked.children.keys().cloned());
    }
    if !ignored {
        for entry in std::fs::read_dir(directory).map_err(|err| token_io(directory, err))? {
            names.insert(entry.map_err(|err| token_io(directory, err))?.file_name());
        }
    }
    for name in names {
        if name == GIT_DIRECTORY {
            continue;
        }
        let path = directory.join(&name);
        let relative = path.strip_prefix(root).map_err(|_| invalid_token(INVALID_WORKDIR))?;
        let tracked_child = tracked.and_then(|paths| paths.children.get(&name));
        let ignored_child = repo
            .status_should_ignore(relative)
            .map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))?;
        if ignored_child && tracked_child.is_none() {
            continue;
        }
        append_bytes(bytes, path.as_os_str().as_encoded_bytes());
        match append_optional_metadata(&path, bytes)? {
            Some(metadata) if metadata.is_dir() && !metadata.is_symlink() => {
                append_directory(repo, root, &path, tracked_child, ignored_child, bytes)?;
            }
            Some(_) | None => {}
        }
    }
    Ok(())
}

fn append_nested_repository(directory: &Path, bytes: &mut Vec<u8>) -> Result<bool, Error> {
    match std::fs::symlink_metadata(directory.join(GIT_DIRECTORY)) {
        Ok(metadata) if metadata.is_symlink() => return Err(invalid_token(INVALID_NESTED)),
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(token_io(directory, err)),
    }
    let repo = Repository::open(directory).map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))?;
    let nested_root = repo.workdir().ok_or_else(|| invalid_token(INVALID_WORKDIR))?;
    if nested_root.canonicalize().map_err(|err| token_io(nested_root, err))?
        != directory.canonicalize().map_err(|err| token_io(directory, err))?
    {
        return Err(invalid_token(INVALID_NESTED));
    }
    bytes.push(b'g');
    append_repository(&repo, bytes)?;
    Ok(true)
}

fn append_optional_metadata(path: &Path, bytes: &mut Vec<u8>) -> Result<Option<Metadata>, Error> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            bytes.push(b'x');
            return Ok(None);
        }
        Err(err) => return Err(token_io(path, err)),
    };
    bytes.push(if metadata.is_symlink() {
        b'l'
    } else if metadata.is_dir() {
        b'd'
    } else {
        b'f'
    });
    bytes.push(u8::from(metadata.permissions().readonly()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        bytes.extend_from_slice(&metadata.mode().to_le_bytes());
    }
    if !metadata.is_dir() {
        bytes.extend_from_slice(&metadata.len().to_le_bytes());
        append_file_times(path, &metadata, bytes)?;
    }
    Ok(Some(metadata))
}

#[cfg(unix)]
fn append_file_times(_path: &Path, metadata: &Metadata, bytes: &mut Vec<u8>) -> Result<(), Error> {
    use std::os::unix::fs::MetadataExt;
    bytes.extend_from_slice(&metadata.mtime().to_le_bytes());
    bytes.extend_from_slice(&metadata.mtime_nsec().to_le_bytes());
    bytes.extend_from_slice(&metadata.ctime().to_le_bytes());
    bytes.extend_from_slice(&metadata.ctime_nsec().to_le_bytes());
    bytes.extend_from_slice(&metadata.dev().to_le_bytes());
    bytes.extend_from_slice(&metadata.ino().to_le_bytes());
    Ok(())
}

#[cfg(not(unix))]
fn append_file_times(path: &Path, metadata: &Metadata, bytes: &mut Vec<u8>) -> Result<(), Error> {
    let modified = metadata.modified().map_err(|err| token_io(path, err))?;
    let (before_epoch, duration) = match modified.duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => (false, duration),
        Err(err) => (true, err.duration()),
    };
    bytes.push(u8::from(before_epoch));
    bytes.extend_from_slice(&duration.as_secs().to_le_bytes());
    bytes.extend_from_slice(&duration.subsec_nanos().to_le_bytes());
    Ok(())
}

fn append_bytes(bytes: &mut Vec<u8>, value: &[u8]) {
    bytes.extend_from_slice(&value.len().to_le_bytes());
    bytes.extend_from_slice(value);
}

fn token_io(path: &Path, err: std::io::Error) -> Error {
    Error::Repo {
        operation: CHANGE_TOKEN_OPERATION,
        path: Some(path.to_path_buf()),
        detail: err.to_string(),
    }
}

fn invalid_token(detail: &str) -> Error {
    Error::Validation { reason: detail.to_string() }
}
