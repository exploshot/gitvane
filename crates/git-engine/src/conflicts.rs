use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use git2::{build::CheckoutBuilder, IndexConflict, IndexEntry, Repository};
use shared_errors::Error;
use shared_types::{
    ConflictBlob, ConflictHunk, ConflictResolution, ConflictResolutionChoice, MergeConflict,
};

use crate::repository::{git_err, open_repository, repo_workdir};

const CONFLICT_START: &[u8] = b"<<<<<<<";
const CONFLICT_ANCESTOR: &[u8] = b"|||||||";
const CONFLICT_DIVIDER: &[u8] = b"=======";
const CONFLICT_END: &[u8] = b">>>>>>>";
const INDEX_ENTRY_STAGE_MASK: u16 = 0x3000;

pub fn get_merge_conflicts(repo_path: &str) -> Result<Vec<MergeConflict>, Error> {
    let repo = open_repository(repo_path)?;
    let index = repo.index().map_err(|err| git_err("repo_index", err))?;
    let conflicts = index.conflicts().map_err(|err| git_err("index_conflicts", err))?;
    let mut result = Vec::new();

    for conflict in conflicts {
        result.push(conflict_file(
            &repo,
            conflict.map_err(|err| git_err("index_conflict_next", err))?,
        )?);
    }

    Ok(result)
}

pub fn resolve_merge_conflicts(
    repo_path: &str,
    resolutions: &[ConflictResolution],
) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    validate_resolution_paths(&repo, resolutions)?;
    let mut index = repo.index().map_err(|err| git_err("repo_index", err))?;
    let conflicts = index.conflicts().map_err(|err| git_err("index_conflicts", err))?;
    let mut conflicts_by_path = HashMap::new();

    for conflict in conflicts {
        let conflict = conflict.map_err(|err| git_err("index_conflict_next", err))?;
        let path = conflict_path(&conflict)?;
        conflicts_by_path.insert(path, conflict);
    }

    let mut prepared = Vec::with_capacity(resolutions.len());

    for resolution in resolutions {
        let conflict = conflicts_by_path
            .get(&resolution.path)
            .ok_or_else(|| conflict_error(&resolution.path, "no conflict at path"))?;
        validate_conflict_paths(conflict, &resolution.path)?;
        prepared.push(prepare_resolution(&repo, conflict, resolution)?);
    }

    for resolution in &prepared {
        index
            .remove_path(Path::new(&resolution.path))
            .map_err(|err| conflict_err(&resolution.path, "index_remove_path", err.message()))?;
        if let Some((entry, content)) = &resolution.content {
            index.add_frombuffer(entry, content).map_err(|err| {
                conflict_err(&resolution.path, "index_add_frombuffer", err.message())
            })?;
        }
    }

    let mut checkout = CheckoutBuilder::new();
    checkout.force();
    for resolution in &prepared {
        checkout.path(literal_checkout_pathspec(&resolution.path));
    }

    repo.checkout_index(Some(&mut index), Some(&mut checkout))
        .map_err(|err| git_err("checkout_index", err))?;

    index.write().map_err(|err| git_err("index_write", err))
}

struct PreparedResolution {
    path: String,
    content: Option<(IndexEntry, Vec<u8>)>,
}

fn owned_index_entry(entry: &IndexEntry) -> IndexEntry {
    IndexEntry {
        ctime: entry.ctime,
        mtime: entry.mtime,
        dev: entry.dev,
        ino: entry.ino,
        mode: entry.mode,
        uid: entry.uid,
        gid: entry.gid,
        file_size: entry.file_size,
        id: entry.id,
        flags: entry.flags & !INDEX_ENTRY_STAGE_MASK,
        flags_extended: entry.flags_extended,
        path: entry.path.clone(),
    }
}

fn conflict_file(repo: &Repository, conflict: IndexConflict) -> Result<MergeConflict, Error> {
    let path = conflict_path(&conflict)?;
    validate_conflict_paths(&conflict, &path)?;
    let hunks = workdir_conflict_hunks(repo, &path)?;
    let ancestor = conflict_blob(repo, conflict.ancestor)?;
    let ours = conflict_blob(repo, conflict.our)?;
    let theirs = conflict_blob(repo, conflict.their)?;

    Ok(MergeConflict { path, ancestor, ours, theirs, hunks })
}

fn prepare_resolution(
    repo: &Repository,
    conflict: &IndexConflict,
    resolution: &ConflictResolution,
) -> Result<PreparedResolution, Error> {
    let selected = selected_entry(conflict, &resolution.choice, &resolution.path)?;
    let content = match (&resolution.choice, selected) {
        (ConflictResolutionChoice::Merged { content }, Some(entry)) => {
            Some((owned_index_entry(entry), content.clone()))
        }
        (ConflictResolutionChoice::Merged { .. }, None) => {
            return Err(conflict_error(&resolution.path, "merged resolution has no file mode"));
        }
        (_, Some(entry)) => {
            Some((owned_index_entry(entry), blob_content(repo, entry, &resolution.path)?))
        }
        (_, None) => None,
    };

    Ok(PreparedResolution { path: resolution.path.clone(), content })
}

fn selected_entry<'a>(
    conflict: &'a IndexConflict,
    choice: &ConflictResolutionChoice,
    path: &str,
) -> Result<Option<&'a IndexEntry>, Error> {
    match choice {
        ConflictResolutionChoice::Ours => Ok(conflict.our.as_ref()),
        ConflictResolutionChoice::Theirs => Ok(conflict.their.as_ref()),
        ConflictResolutionChoice::Merged { .. } => {
            if let Some(entry) = conflict.our.as_ref() {
                return Ok(Some(entry));
            }
            if let Some(entry) = conflict.their.as_ref() {
                return Ok(Some(entry));
            }
            if let Some(entry) = conflict.ancestor.as_ref() {
                return Ok(Some(entry));
            }
            Err(conflict_error(path, "conflict has no index stages"))
        }
    }
}

fn conflict_path(conflict: &IndexConflict) -> Result<String, Error> {
    if let Some(entry) = conflict.ancestor.as_ref() {
        return index_entry_path(entry);
    }
    if let Some(entry) = conflict.our.as_ref() {
        return index_entry_path(entry);
    }
    if let Some(entry) = conflict.their.as_ref() {
        return index_entry_path(entry);
    }
    Err(conflict_error("<unknown>", "conflict has no index stages"))
}

fn validate_conflict_paths(conflict: &IndexConflict, expected_path: &str) -> Result<(), Error> {
    validate_entry_path(conflict.ancestor.as_ref(), expected_path)?;
    validate_entry_path(conflict.our.as_ref(), expected_path)?;
    validate_entry_path(conflict.their.as_ref(), expected_path)
}

fn validate_entry_path(entry: Option<&IndexEntry>, expected_path: &str) -> Result<(), Error> {
    if let Some(entry) = entry {
        let path = index_entry_path(entry)?;
        if path != expected_path {
            return Err(conflict_error(expected_path, "conflict stages use different paths"));
        }
    }
    Ok(())
}

fn index_entry_path(entry: &IndexEntry) -> Result<String, Error> {
    let path = std::str::from_utf8(&entry.path).map_err(|err| Error::Validation {
        reason: format!("index path is not valid UTF-8: {err}"),
    })?;
    validated_path(path)?;
    Ok(path.to_string())
}

fn conflict_blob(
    repo: &Repository,
    entry: Option<IndexEntry>,
) -> Result<Option<ConflictBlob>, Error> {
    match entry {
        Some(entry) => {
            let path = index_entry_path(&entry)?;
            let content = blob_content(repo, &entry, &path)?;
            Ok(Some(ConflictBlob { oid: entry.id.to_string(), mode: entry.mode, content }))
        }
        None => Ok(None),
    }
}

fn blob_content(repo: &Repository, entry: &IndexEntry, path: &str) -> Result<Vec<u8>, Error> {
    repo.find_blob(entry.id)
        .map(|blob| blob.content().to_vec())
        .map_err(|err| conflict_err(path, "find_blob", err.message()))
}

fn workdir_conflict_hunks(repo: &Repository, path: &str) -> Result<Vec<ConflictHunk>, Error> {
    let target = validated_repo_path(repo, path)?;

    let content =
        std::fs::read(&target).map_err(|err| conflict_io_err(path, "read_conflict", err))?;
    parse_conflict_hunks(&content, path)
}

fn parse_conflict_hunks(content: &[u8], path: &str) -> Result<Vec<ConflictHunk>, Error> {
    let mut parser = ConflictHunkParser::new();

    for line in content.split_inclusive(|byte| *byte == b'\n') {
        parser.push(line, path)?;
    }

    parser.finish(path)
}

enum ConflictHunkState {
    Outside,
    Ours,
    Ancestor,
    Theirs,
}

struct ConflictHunkParser {
    state: ConflictHunkState,
    ours: Vec<u8>,
    ancestor: Vec<u8>,
    theirs: Vec<u8>,
    include_ancestor: bool,
    hunks: Vec<ConflictHunk>,
}

impl ConflictHunkParser {
    fn new() -> Self {
        Self {
            state: ConflictHunkState::Outside,
            ours: Vec::new(),
            ancestor: Vec::new(),
            theirs: Vec::new(),
            include_ancestor: false,
            hunks: Vec::new(),
        }
    }

    fn push(&mut self, line: &[u8], path: &str) -> Result<(), Error> {
        match self.state {
            ConflictHunkState::Outside => {
                if line.starts_with(CONFLICT_START) {
                    self.state = ConflictHunkState::Ours;
                }
            }
            ConflictHunkState::Ours => {
                if line.starts_with(CONFLICT_ANCESTOR) {
                    self.include_ancestor = true;
                    self.state = ConflictHunkState::Ancestor;
                } else if line.starts_with(CONFLICT_DIVIDER) {
                    self.state = ConflictHunkState::Theirs;
                } else if line.starts_with(CONFLICT_START) || line.starts_with(CONFLICT_END) {
                    return Err(conflict_error(path, "malformed conflict hunk"));
                } else {
                    self.ours.extend_from_slice(line);
                }
            }
            ConflictHunkState::Ancestor => {
                if line.starts_with(CONFLICT_DIVIDER) {
                    self.state = ConflictHunkState::Theirs;
                } else if line.starts_with(CONFLICT_START)
                    || line.starts_with(CONFLICT_ANCESTOR)
                    || line.starts_with(CONFLICT_END)
                {
                    return Err(conflict_error(path, "malformed conflict hunk"));
                } else {
                    self.ancestor.extend_from_slice(line);
                }
            }
            ConflictHunkState::Theirs => {
                if line.starts_with(CONFLICT_END) {
                    let ancestor = if self.include_ancestor {
                        Some(std::mem::take(&mut self.ancestor))
                    } else {
                        None
                    };
                    let ours = std::mem::take(&mut self.ours);
                    let theirs = std::mem::take(&mut self.theirs);
                    self.hunks.push(ConflictHunk { ancestor, ours, theirs });
                    self.include_ancestor = false;
                    self.state = ConflictHunkState::Outside;
                } else if line.starts_with(CONFLICT_START)
                    || line.starts_with(CONFLICT_ANCESTOR)
                    || line.starts_with(CONFLICT_DIVIDER)
                {
                    return Err(conflict_error(path, "malformed conflict hunk"));
                } else {
                    self.theirs.extend_from_slice(line);
                }
            }
        }
        Ok(())
    }

    fn finish(self, path: &str) -> Result<Vec<ConflictHunk>, Error> {
        match self.state {
            ConflictHunkState::Outside => Ok(self.hunks),
            _ => Err(conflict_error(path, "unterminated conflict hunk")),
        }
    }
}

fn validate_resolution_paths(
    repo: &Repository,
    resolutions: &[ConflictResolution],
) -> Result<(), Error> {
    let mut paths = HashSet::with_capacity(resolutions.len());
    for resolution in resolutions {
        validated_repo_path(repo, &resolution.path)?;
        if !paths.insert(&resolution.path) {
            return Err(conflict_error(&resolution.path, "duplicate conflict resolution path"));
        }
    }
    Ok(())
}

fn validated_path(path: &str) -> Result<PathBuf, Error> {
    if path.is_empty() || path.as_bytes().contains(&0) {
        return Err(Error::Validation {
            reason: "path must not be empty or contain NUL".to_string(),
        });
    }

    let candidate = Path::new(path);
    if candidate.is_absolute() {
        return Err(Error::Validation {
            reason: format!("path '{path}' must be relative to the repository root"),
        });
    }

    for component in candidate.components() {
        match component {
            Component::Normal(_) => {}
            _ => {
                return Err(Error::Validation {
                    reason: format!("path '{path}' contains a disallowed path component"),
                });
            }
        }
    }

    Ok(candidate.to_path_buf())
}

fn literal_checkout_pathspec(path: &str) -> String {
    let mut escaped = String::with_capacity(path.len());

    for (offset, character) in path.char_indices() {
        if matches!(character, '\\' | '*' | '?' | '[' | ']') || (offset == 0 && character == ':') {
            escaped.push('\\');
        }
        escaped.push(character);
    }

    escaped
}

fn validated_repo_path(repo: &Repository, path: &str) -> Result<PathBuf, Error> {
    let relative_path = validated_path(path)?;
    let workdir = repo_workdir(repo)?;
    let root = workdir.canonicalize().map_err(|err| Error::Validation {
        reason: format!("repository root cannot be canonicalized: {err}"),
    })?;
    let target = root.join(relative_path);
    let existing_ancestor = nearest_existing_ancestor(&target, path)?;
    let canonical_ancestor = existing_ancestor.canonicalize().map_err(|err| Error::Validation {
        reason: format!("conflict path '{path}' cannot be canonicalized: {err}"),
    })?;

    if !canonical_ancestor.starts_with(&root) {
        return Err(Error::Validation {
            reason: format!("conflict path '{path}' resolves outside the repository root"),
        });
    }

    Ok(target)
}

fn nearest_existing_ancestor(path: &Path, original_path: &str) -> Result<PathBuf, Error> {
    let mut candidate = path.to_path_buf();
    loop {
        match std::fs::symlink_metadata(&candidate) {
            Ok(_) => return Ok(candidate),
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => {
                return Err(Error::Validation {
                    reason: format!("conflict path '{original_path}' cannot be inspected: {err}"),
                });
            }
        }
        candidate = candidate.parent().map(Path::to_path_buf).ok_or_else(|| Error::Validation {
            reason: format!("conflict path '{original_path}' has no existing repository ancestor"),
        })?;
    }
}

fn conflict_error(path: &str, detail: &str) -> Error {
    Error::Conflict { path: PathBuf::from(path), detail: detail.to_string() }
}

fn conflict_err(path: &str, operation: &str, detail: &str) -> Error {
    conflict_error(path, &format!("{operation} failed: {detail}"))
}

fn conflict_io_err(path: &str, operation: &str, err: std::io::Error) -> Error {
    conflict_err(path, operation, &err.to_string())
}
