use std::collections::HashMap;
use std::path::Path;

use git2::{BlameOptions, Delta, ErrorCode, ObjectType, Oid, Repository, Tree};
use shared_errors::Error;
use shared_types::{FileBlame, FileBlameLine, FileHistoryEntry};

use crate::diff::tree_diff;
use crate::repository::{git_err, open_repository};
use crate::validation::validated_diff_path;

const OPERATION: &str = "file_inspection";
const REGULAR_FILE_MODE: i32 = 0o100644;
const EXECUTABLE_FILE_MODE: i32 = 0o100755;
const MAX_FILE_BYTES: usize = 1024 * 1024;
const MAX_HISTORY_COMMITS: usize = 10_000;
const MAX_BLAME_LINES: usize = 10_000;
const MAX_REVISION_BYTES: usize = 4096;
const LARGE_FILE: &str = "file exceeds the inspection size limit";
const BINARY_FILE: &str = "binary file cannot be inspected";
const MISSING_FILE: &str = "path is absent at this revision";
const HISTORY_LIMIT: &str = "file history exceeds the commit limit";
const INVALID_TEXT: &str = "file is not UTF-8 text";
const INVALID_REVISION: &str = "revision is invalid";
const LINE_MISSING: &str = "blame line is missing";
const TOO_MANY_LINES: &str = "file has too many lines to blame";

fn refused(path: &str, reason: &'static str) -> Error {
    Error::FileInspectionRefused { path: path.to_owned(), reason }
}

fn entry<'tree>(
    tree: &'tree Tree<'_>,
    path: &Path,
) -> Result<Option<git2::TreeEntry<'tree>>, Error> {
    match tree.get_path(path) {
        Ok(entry) => Ok(Some(entry)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn text_at(
    repo: &Repository,
    tree: &Tree<'_>,
    path: &Path,
    display: &str,
) -> Result<Vec<u8>, Error> {
    let item = entry(tree, path)?.ok_or_else(|| refused(display, MISSING_FILE))?;
    if item.filemode() != REGULAR_FILE_MODE && item.filemode() != EXECUTABLE_FILE_MODE {
        return Err(refused(display, BINARY_FILE));
    }
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    let (size, kind) = odb.read_header(item.id()).map_err(|error| git_err(OPERATION, error))?;
    if kind != ObjectType::Blob {
        return Err(refused(display, BINARY_FILE));
    }
    if size > MAX_FILE_BYTES {
        return Err(refused(display, LARGE_FILE));
    }
    let blob = repo.find_blob(item.id()).map_err(|error| git_err(OPERATION, error))?;
    if blob.is_binary() || blob.content().contains(&0) {
        return Err(refused(display, BINARY_FILE));
    }
    std::str::from_utf8(blob.content()).map_err(|_| refused(display, INVALID_TEXT))?;
    Ok(blob.content().to_vec())
}

fn revision_commit<'repo>(
    repo: &'repo Repository,
    revision: Option<&str>,
) -> Result<git2::Commit<'repo>, Error> {
    let selected = match revision {
        Some(value) => value,
        None => "HEAD",
    };
    if selected.is_empty()
        || selected.len() > MAX_REVISION_BYTES
        || selected.chars().any(char::is_control)
    {
        return Err(Error::Validation { reason: INVALID_REVISION.to_owned() });
    }
    repo.revparse_single(selected)
        .and_then(|object| object.peel_to_commit())
        .map_err(|error| git_err(OPERATION, error))
}

fn parent_path(
    repo: &Repository,
    origin: &git2::Commit<'_>,
    path: &str,
) -> Result<Option<String>, Error> {
    if origin.parent_count() == 0 {
        return Ok(None);
    }
    let parent = origin.parent(0).map_err(|error| git_err(OPERATION, error))?;
    let tree = parent.tree().map_err(|error| git_err(OPERATION, error))?;
    let relative = validated_diff_path(path)?;
    if entry(&tree, &relative)?.is_some() {
        return Ok(Some(path.to_owned()));
    }
    let diff = tree_diff(repo, Some(&parent.id().to_string()), &origin.id().to_string())?;
    Ok(diff.deltas().find_map(|delta| {
        if delta.status() == Delta::Renamed
            && delta.new_file().path_bytes() == Some(relative.as_os_str().as_encoded_bytes())
        {
            delta.old_file().path_bytes().map(crate::path_identity::encode)
        } else {
            None
        }
    }))
}

pub fn file_history(
    repo_path: &str,
    path: &str,
    revision: Option<&str>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<FileHistoryEntry>, Error> {
    let mut current_path = validated_diff_path(path)?;
    checkpoint()?;
    let repo = open_repository(repo_path)?;
    let mut commit = revision_commit(&repo, revision)?;
    let mut tree = commit.tree().map_err(|error| git_err(OPERATION, error))?;
    let mut seen = entry(&tree, &current_path)?.is_some();
    if seen {
        text_at(&repo, &tree, &current_path, path)?;
    }
    let mut history = Vec::new();
    for _ in 0..MAX_HISTORY_COMMITS {
        checkpoint()?;
        let parent = if commit.parent_count() == 0 {
            None
        } else {
            Some(commit.parent(0).map_err(|error| git_err(OPERATION, error))?)
        };
        let parent_tree = parent
            .as_ref()
            .map(|value| value.tree().map_err(|error| git_err(OPERATION, error)))
            .transpose()?;
        let changed = match parent_tree.as_ref() {
            Some(previous) => {
                let old = entry(previous, &current_path)?;
                let new = entry(&tree, &current_path)?;
                old.as_ref().map(|item| (item.id(), item.filemode()))
                    != new.as_ref().map(|item| (item.id(), item.filemode()))
            }
            None => entry(&tree, &current_path)?.is_some(),
        };
        if changed {
            if !seen
                && let Some(previous) = parent_tree.as_ref()
                && entry(previous, &current_path)?.is_some()
            {
                text_at(&repo, previous, &current_path, path)?;
                seen = true;
            }
            let parent_sha = parent.as_ref().map(|value| value.id().to_string());
            let diff = tree_diff(&repo, parent_sha.as_deref(), &commit.id().to_string())?;
            let path_bytes = current_path.as_os_str().as_encoded_bytes();
            let delta = diff
                .deltas()
                .find(|delta| {
                    delta.new_file().path_bytes() == Some(path_bytes)
                        || delta.old_file().path_bytes() == Some(path_bytes)
                })
                .ok_or_else(|| refused(path, MISSING_FILE))?;
            let previous_path = if delta.status() == Delta::Renamed
                && delta.new_file().path_bytes() == Some(path_bytes)
            {
                Some(crate::path_identity::encode(
                    delta.old_file().path_bytes().ok_or_else(|| refused(path, MISSING_FILE))?,
                ))
            } else {
                None
            };
            history.push(FileHistoryEntry {
                sha: commit.id().to_string(),
                path: crate::path_identity::encode(path_bytes),
                previous_path: previous_path.clone(),
                parent_sha: parent.as_ref().map(|value| value.id().to_string()),
                summary: commit.summary().ok_or_else(|| refused(path, INVALID_TEXT))?.to_owned(),
                timestamp: commit.author().when().seconds(),
            });
            seen = true;
            if let Some(previous_path) = previous_path {
                current_path = validated_diff_path(&previous_path)?;
            }
        }
        let Some(previous) = parent else {
            return if seen { Ok(history) } else { Err(refused(path, MISSING_FILE)) };
        };
        tree = parent_tree.ok_or_else(|| refused(path, MISSING_FILE))?;
        commit = previous;
    }
    Err(refused(path, HISTORY_LIMIT))
}

pub fn file_blame(
    repo_path: &str,
    path: &str,
    revision: Option<&str>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<FileBlame, Error> {
    let relative = validated_diff_path(path)?;
    checkpoint()?;
    let repo = open_repository(repo_path)?;
    let commit = revision_commit(&repo, revision)?;
    let tree = commit.tree().map_err(|error| git_err(OPERATION, error))?;
    let bytes = text_at(&repo, &tree, &relative, path)?;
    let source = std::str::from_utf8(&bytes).map_err(|_| refused(path, INVALID_TEXT))?;
    if source.lines().count() > MAX_BLAME_LINES {
        return Err(refused(path, TOO_MANY_LINES));
    }
    let mut options = BlameOptions::new();
    options.newest_commit(commit.id());
    let blame = repo
        .blame_file(&relative, Some(&mut options))
        .map_err(|error| git_err(OPERATION, error))?;
    let mut lines = Vec::new();
    let mut parent_paths = HashMap::new();
    for (index, content) in source.lines().enumerate() {
        checkpoint()?;
        let number = index + 1;
        let hunk = blame.get_line(number).ok_or_else(|| refused(path, LINE_MISSING))?;
        let sha: Oid = hunk.final_commit_id();
        let origin = repo.find_commit(sha).map_err(|error| git_err(OPERATION, error))?;
        let original_path = hunk
            .path()
            .map(|value| crate::path_identity::encode(value.as_os_str().as_encoded_bytes()))
            .ok_or_else(|| refused(path, MISSING_FILE))?;
        let parent_key = (sha, original_path.clone());
        let previous_path = match parent_paths.get(&parent_key) {
            Some(cached) => cached.clone(),
            None => {
                let computed = parent_path(&repo, &origin, &original_path)?;
                parent_paths.insert(parent_key, computed.clone());
                computed
            }
        };
        lines.push(FileBlameLine {
            number,
            content: content.to_owned(),
            sha: sha.to_string(),
            original_path,
            original_line: hunk.orig_start_line() + number - hunk.final_start_line(),
            timestamp: origin.author().when().seconds(),
            summary: origin.summary().ok_or_else(|| refused(path, INVALID_TEXT))?.to_owned(),
            parent_sha: if origin.parent_count() == 0 {
                None
            } else {
                Some(origin.parent_id(0).map_err(|error| git_err(OPERATION, error))?.to_string())
            },
            parent_path: previous_path,
        });
    }
    Ok(FileBlame { revision: commit.id().to_string(), path: path.to_owned(), lines })
}
