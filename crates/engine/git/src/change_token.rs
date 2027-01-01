use std::fs::Metadata;
use std::path::Path;

use git2::{ObjectType, Oid, Repository, RepositoryState};
use shared_errors::Error;
use shared_types::WorktreeUnavailableReason;

use crate::repository::{git_err, open_repository, with_read_repository};
use crate::watch_snapshot::head_oid;
use crate::worktrees::list_worktrees;

const CHANGE_TOKEN_OPERATION: &str = "repository_change_token";

pub(crate) const WORKTREE_ENTRIES: [&str; 15] = [
    "HEAD",
    "index",
    "ORIG_HEAD",
    "MERGE_HEAD",
    "MERGE_MSG",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "REBASE_HEAD",
    "BISECT_LOG",
    "rebase-merge",
    "rebase-apply",
    "sequencer",
    "logs/HEAD",
    "gitdir",
    "locked",
];

pub(crate) const CONFIG_ENTRIES: [&str; 2] = ["config", "info/exclude"];

pub(crate) const REF_ENTRIES: [&str; 7] =
    ["packed-refs", "shallow", "refs", "refs/heads", "refs/tags", "refs/remotes", "worktrees"];

pub fn get_repository_change_token(repo_path: &str) -> Result<String, Error> {
    with_read_repository(repo_path, |active| {
        let mut bytes = Vec::new();
        append_bytes(&mut bytes, active.path().as_os_str().as_encoded_bytes());
        let mut worktrees = list_worktrees(repo_path)?;
        worktrees.sort_by(|left, right| left.path.cmp(&right.path));
        for worktree in worktrees {
            append_bytes(&mut bytes, worktree.path.as_bytes());
            bytes.extend_from_slice(&[u8::from(worktree.locked), u8::from(worktree.prunable)]);
            append_optional_text(&mut bytes, worktree.branch_name.as_deref());
            append_optional_text(&mut bytes, worktree.head_oid.as_deref());
            append_optional_text(
                &mut bytes,
                worktree.unavailable_reason.map(|reason| match reason {
                    WorktreeUnavailableReason::PermissionDenied => "permissionDenied",
                    WorktreeUnavailableReason::Missing => "missing",
                    WorktreeUnavailableReason::InvalidRepository => "invalidRepository",
                }),
            );
            if !worktree.prunable && worktree.unavailable_reason.is_none() {
                if worktree.path == repo_path {
                    append_repository_metadata(active, &mut bytes)?;
                } else {
                    let repo = open_repository(&worktree.path)?;
                    append_repository_metadata(&repo, &mut bytes)?;
                }
            }
        }
        hash_token(&bytes)
    })
}

pub fn get_checkout_change_token(repo_path: &str) -> Result<String, Error> {
    with_read_repository(repo_path, |repo| {
        let mut bytes = Vec::new();
        append_optional_text(&mut bytes, head_oid(repo)?.as_deref());
        if repo.state() == RepositoryState::Merge {
            append_repository_metadata(repo, &mut bytes)?;
        } else {
            append_checkout_metadata(repo, &mut bytes)?;
        }
        hash_token(&bytes)
    })
}

pub fn get_watch_token(repo_path: &str) -> Result<String, Error> {
    with_read_repository(repo_path, |repo| {
        let mut bytes = Vec::new();
        append_optional_text(&mut bytes, head_oid(repo)?.as_deref());
        append_repository_metadata(repo, &mut bytes)?;
        for entry in ["refs", "worktrees"] {
            append_directories(&repo.commondir().join(entry), &mut bytes)?;
        }
        hash_token(&bytes)
    })
}

fn append_directories(directory: &Path, bytes: &mut Vec<u8>) -> Result<(), Error> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(token_io(directory, err)),
    };
    let mut children = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| token_io(directory, err))?;
        if entry.file_type().map_err(|err| token_io(directory, err))?.is_dir() {
            children.push(entry.path());
        }
    }
    children.sort();
    for child in children {
        append_bytes(bytes, child.as_os_str().as_encoded_bytes());
        append_metadata(&child, bytes)?;
        append_directories(&child, bytes)?;
    }
    Ok(())
}

fn hash_token(bytes: &[u8]) -> Result<String, Error> {
    Oid::hash_object(ObjectType::Blob, bytes)
        .map(|oid| oid.to_string())
        .map_err(|err| git_err(CHANGE_TOKEN_OPERATION, err))
}

fn append_repository_metadata(repo: &Repository, bytes: &mut Vec<u8>) -> Result<(), Error> {
    append_checkout_metadata(repo, bytes)?;
    for entry in REF_ENTRIES {
        append_entry_metadata(repo.commondir(), entry, bytes)?;
    }
    Ok(())
}

fn append_checkout_metadata(repo: &Repository, bytes: &mut Vec<u8>) -> Result<(), Error> {
    let git_dir = repo.path();
    let common_dir = repo.commondir();
    append_bytes(bytes, git_dir.as_os_str().as_encoded_bytes());
    append_bytes(bytes, common_dir.as_os_str().as_encoded_bytes());
    for entry in WORKTREE_ENTRIES {
        append_entry_metadata(git_dir, entry, bytes)?;
    }
    for entry in CONFIG_ENTRIES {
        append_entry_metadata(common_dir, entry, bytes)?;
    }
    Ok(())
}

fn append_entry_metadata(root: &Path, relative: &str, bytes: &mut Vec<u8>) -> Result<(), Error> {
    append_bytes(bytes, relative.as_bytes());
    append_metadata(&root.join(relative), bytes)
}

fn append_metadata(path: &Path, bytes: &mut Vec<u8>) -> Result<(), Error> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            bytes.push(b'x');
            return Ok(());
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
    bytes.extend_from_slice(&metadata.len().to_le_bytes());
    append_platform_stamp(path, &metadata, bytes)
}

#[cfg(unix)]
fn append_platform_stamp(
    _path: &Path,
    metadata: &Metadata,
    bytes: &mut Vec<u8>,
) -> Result<(), Error> {
    use std::os::unix::fs::MetadataExt;
    bytes.extend_from_slice(&metadata.mode().to_le_bytes());
    bytes.extend_from_slice(&metadata.mtime().to_le_bytes());
    bytes.extend_from_slice(&metadata.mtime_nsec().to_le_bytes());
    bytes.extend_from_slice(&metadata.ctime().to_le_bytes());
    bytes.extend_from_slice(&metadata.ctime_nsec().to_le_bytes());
    bytes.extend_from_slice(&metadata.dev().to_le_bytes());
    bytes.extend_from_slice(&metadata.ino().to_le_bytes());
    Ok(())
}

#[cfg(not(unix))]
fn append_platform_stamp(
    path: &Path,
    metadata: &Metadata,
    bytes: &mut Vec<u8>,
) -> Result<(), Error> {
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

fn append_optional_text(bytes: &mut Vec<u8>, value: Option<&str>) {
    match value {
        Some(value) => {
            bytes.push(b's');
            append_bytes(bytes, value.as_bytes());
        }
        None => bytes.push(b'n'),
    }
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
