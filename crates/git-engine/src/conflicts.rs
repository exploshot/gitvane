mod index_paths;

pub(crate) use index_paths::{
    ConflictPathsError, NON_UTF8_CONFLICT_PATH, conflicted_index_paths, first_conflict_side_entry,
};

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use git2::{
    BranchType, DiffOptions, ErrorCode, Index, IndexConflict, IndexEntry, ObjectType, Oid, Patch,
    Repository, RepositoryState,
};
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, RawMode, mkdirat, open, openat, readlinkat, renameat, statat,
    symlinkat, unlinkat,
};
use rustix::io::dup;
use shared_errors::{ConflictAgentRefusal, Error};
use shared_types::{
    ConflictAgentBundle, ConflictAgentNodeIdentity, ConflictAgentPath, ConflictAgentStages,
    ConflictBlob, ConflictEditor, ConflictEditorHunk, ConflictHunk, ConflictOutsideLine,
    ConflictResolution, ConflictResolutionChoice, ConflictSidesOnly, MergeConflict, SubmoduleSide,
};

use crate::{
    GitEnvironmentPolicy,
    external_filter::{FilterUse, commit_index, with_filters},
    open_change::IndexLock,
    repository::{
        LinkedWorktreeWriteGuard, core_symlinks_enabled, git_err, open_repository,
        with_admitted_worktree,
    },
    validation::{validated_index_entry_path, validated_path},
};

pub(crate) fn conflict_paths(operation: &'static str, index: &Index) -> Result<Vec<String>, Error> {
    let paths = conflicted_index_paths(index, operation).map_err(|error| match error {
        ConflictPathsError::NonUtf8(_) => {
            Error::Git { operation, detail: NON_UTF8_CONFLICT_PATH.to_string() }
        }
        ConflictPathsError::Git { operation, detail } => Error::Git { operation, detail },
    })?;
    Ok(paths.into_iter().collect())
}

const RESOLVE_OPERATION: &str = "resolve_merge_conflicts";
const HEAD_REF: &str = "HEAD";
const MERGE_HEAD_REF: &str = "MERGE_HEAD";
const REBASE_HEAD_REF: &str = "REBASE_HEAD";
const CHERRY_PICK_HEAD_REF: &str = "CHERRY_PICK_HEAD";
const REVERT_PARENT_REF: &str = "REVERT_HEAD^";

const CONFLICT_REVISION_LEN: usize = 7;

fn conflict_revision(repo: &Repository, revision: &str) -> Result<Option<String>, Error> {
    let commit = match repo.revparse_single(revision) {
        Ok(object) => object.peel_to_commit().map_err(|error| git_err(LIST_CONFLICTS, error))?,
        Err(error) if matches!(error.code(), ErrorCode::NotFound | ErrorCode::UnbornBranch) => {
            return Ok(None);
        }
        Err(error) => return Err(git_err(LIST_CONFLICTS, error)),
    };
    for kind in [BranchType::Local, BranchType::Remote] {
        let mut names = Vec::new();
        for branch in repo.branches(Some(kind)).map_err(|error| git_err(LIST_CONFLICTS, error))? {
            let (branch, _) = branch.map_err(|error| git_err(LIST_CONFLICTS, error))?;
            if branch.get().target() == Some(commit.id()) {
                let name = branch.name_bytes().map_err(|error| git_err(LIST_CONFLICTS, error))?;
                names.push(String::from_utf8_lossy(name).into_owned());
            }
        }
        match names.len() {
            0 => {}
            1 => return Ok(names.pop()),
            _ => break,
        }
    }
    let mut label = commit.id().to_string();
    label.truncate(CONFLICT_REVISION_LEN);
    if let Some(subject) = commit.summary_bytes() {
        label.push(' ');
        label.push_str(&String::from_utf8_lossy(subject));
    }
    Ok(Some(label))
}

fn conflict_side_labels(repo: &Repository) -> Result<[Option<String>; 2], Error> {
    let ours = match repo.head() {
        Ok(head) if head.is_branch() => {
            Some(head.shorthand().map_err(|error| git_err(LIST_CONFLICTS, error))?.to_owned())
        }
        Ok(_) => conflict_revision(repo, HEAD_REF)?,
        Err(error) if matches!(error.code(), ErrorCode::NotFound | ErrorCode::UnbornBranch) => None,
        Err(error) => return Err(git_err(LIST_CONFLICTS, error)),
    };
    let theirs = match repo.state() {
        RepositoryState::Merge => conflict_revision(repo, MERGE_HEAD_REF)?,
        RepositoryState::Rebase
        | RepositoryState::RebaseInteractive
        | RepositoryState::RebaseMerge => conflict_revision(repo, REBASE_HEAD_REF)?,
        RepositoryState::CherryPick | RepositoryState::CherryPickSequence => {
            conflict_revision(repo, CHERRY_PICK_HEAD_REF)?
        }
        RepositoryState::Revert | RepositoryState::RevertSequence => {
            conflict_revision(repo, REVERT_PARENT_REF)?
        }
        _ => None,
    };
    Ok([ours, theirs])
}

const CONFLICT_START: &[u8] = b"<<<<<<<";
const CONFLICT_ANCESTOR: &[u8] = b"|||||||";
const CONFLICT_DIVIDER: &[u8] = b"=======";
const CONFLICT_END: &[u8] = b">>>>>>>";
const INDEX_ENTRY_STAGE_MASK: u16 = 0x3000;
const CONFLICT_DIRECTORY_MODE: RawMode = 0o777;
const CONFLICT_CHECKOUT_PREFIX: &str = ".gitvane-conflict-";
const SYMLINK_MODE: u32 = 0o120000;
const GITLINK_MODE: u32 = 0o160000;
const SUBMODULE_GIT_DIR: &str = ".git";
const REGULAR_MODE: u32 = 0o100644;
const EXECUTABLE_MODE: u32 = 0o100755;
const REGULAR_PERMISSIONS: RawMode = 0o644;
const EXECUTABLE_PERMISSIONS: RawMode = 0o755;
const MAX_CONFLICT_WORKDIR_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CONFLICT_CONTENT_BYTES: usize = 64 * 1024 * 1024;
const LIST_CONFLICTS: &str = "get_merge_conflicts";
const OP_CONFLICT_REPO_CONFIG: &str = "repo_config";
const OP_CONFLICT_SYMLINKS: &str = "core_symlinks";
pub const MAX_CONFLICT_RESOLUTIONS: usize = 256;
pub const MAX_MERGED_CONFLICT_CONTENT_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_MERGED_CONFLICT_BATCH_BYTES: usize = 64 * 1024 * 1024;
const CONFLICT_SIDES_ONLY: &str = "only ours or theirs can be chosen for this conflict";
const CONFLICT_CHANGED_ON_DISK: &str =
    "the conflicted file changed on disk since it was listed; list it again and check your choice";
const CONFLICT_CHANGED_IN_INDEX: &str = "the conflict changed in the index during the resolution";
const CONFLICT_NOT_EDITABLE: &str = "conflict has no plain-text markers to compose both sides from";
const CONFLICT_MARKERS_LEFT: &str = "the merged text still contains conflict markers";
const CONFLICT_NOT_UTF8: &str = "conflict content is binary or not valid UTF-8";

pub fn get_merge_conflicts(repo_path: &str) -> Result<Vec<MergeConflict>, Error> {
    let repo = open_repository(repo_path)?;
    let side_labels = conflict_side_labels(&repo)?;
    let index = repo.index().map_err(|err| git_err("repo_index", err))?;
    let conflicts = index.conflicts().map_err(|err| git_err("index_conflicts", err))?;
    let mut result = Vec::new();
    let mut content_bytes = 0usize;

    for conflict in conflicts {
        let mut conflict = conflict_file(
            &repo,
            conflict.map_err(|err| git_err("index_conflict_next", err))?,
            &mut content_bytes,
        )?;
        conflict.side_labels = side_labels.clone();
        result.push(conflict);
    }

    Ok(result)
}

pub fn seal_conflict_agent_bundle(
    node: ConflictAgentNodeIdentity,
    expected_paths: &[String],
    conflicts: Vec<MergeConflict>,
) -> Result<ConflictAgentBundle, Error> {
    let expected: BTreeSet<&str> = expected_paths.iter().map(String::as_str).collect();
    let actual: BTreeSet<&str> = conflicts.iter().map(|conflict| conflict.path.as_str()).collect();
    if conflicts.iter().any(|conflict| conflict.sides_only.is_some())
        || expected.len() != expected_paths.len()
        || actual.len() != conflicts.len()
        || expected != actual
    {
        return Err(Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable });
    }
    let paths = conflicts
        .into_iter()
        .map(|conflict| ConflictAgentPath {
            path: conflict.path,
            stages: ConflictAgentStages {
                ancestor: conflict.ancestor,
                ours: conflict.ours,
                theirs: conflict.theirs,
            },
        })
        .collect();
    ConflictAgentBundle::seal(node, paths)
}

pub fn resolve_merge_conflicts(
    repo_path: &str,
    resolutions: &[ConflictResolution],
) -> Result<(), Error> {
    resolve_merge_conflicts_with_root(repo_path, resolutions, None)
}

pub fn resolve_merge_conflicts_pinned(
    repo_path: &str,
    worktree_pin: &std::fs::File,
    resolutions: &[ConflictResolution],
) -> Result<(), Error> {
    resolve_merge_conflicts_with_root(repo_path, resolutions, Some(worktree_pin))
}

fn resolve_merge_conflicts_with_root(
    repo_path: &str,
    resolutions: &[ConflictResolution],
    worktree_pin: Option<&std::fs::File>,
) -> Result<(), Error> {
    validate_conflict_resolutions(resolutions)?;
    with_admitted_worktree(Path::new(repo_path), RESOLVE_OPERATION, || {
        resolve_merge_conflicts_bound(repo_path, resolutions, worktree_pin)
    })
}

fn resolve_merge_conflicts_bound(
    repo_path: &str,
    resolutions: &[ConflictResolution],
    worktree_pin: Option<&std::fs::File>,
) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    if let Some(pin) = worktree_pin {
        let workdir = repo.workdir().ok_or_else(|| Error::Validation {
            reason: "repository has no working directory".to_string(),
        })?;
        let current = std::fs::metadata(workdir)
            .map_err(|error| conflict_io_err(repo_path, "inspect_conflict_root", error))?;
        let pinned = pin
            .metadata()
            .map_err(|error| conflict_io_err(repo_path, "inspect_conflict_root", error))?;
        if current.dev() != pinned.dev() || current.ino() != pinned.ino() {
            return Err(Error::Validation {
                reason: "repository worktree changed during conflict resolution".to_owned(),
            });
        }
    }
    let guard = LinkedWorktreeWriteGuard::new(&repo)?;
    if let Some(pin) = worktree_pin
        && !guard.matches_workdir_pin(pin)?
    {
        return Err(Error::Validation {
            reason: "repository worktree changed during conflict resolution".to_owned(),
        });
    }
    guard.attach_object_database(&repo)?;
    guard.attach_index(&repo)?;
    let worktree_pin = Some(guard.workdir_pin());
    validate_resolution_paths(&repo, resolutions)?;
    let mut index = repo.index().map_err(|err| git_err("repo_index", err))?;
    index.read(true).map_err(|err| git_err("index_read", err))?;
    let conflicts_by_path = conflicts_by_path(&index)?;

    let mut prepared = Vec::with_capacity(resolutions.len());
    let mut whole = Vec::new();

    for resolution in resolutions {
        let conflict = conflicts_by_path
            .get(&resolution.path)
            .ok_or_else(|| conflict_error(&resolution.path, "no conflict at path"))?;
        validate_conflict_paths(conflict, &resolution.path)?;
        verify_unchanged_conflict(&repo, resolution, worktree_pin)?;
        match chosen_whole_side(&repo, conflict, resolution, worktree_pin)? {
            Some(entry) => whole.push((resolution.path.clone(), entry)),
            None => prepared.push(prepare_resolution(&repo, conflict, resolution)?),
        }
    }
    let prepared = filtered_resolutions(&repo, prepared)?;

    let (mut index, lock) = IndexLock::take(&repo, RESOLVE_OPERATION)?;
    let locked_conflicts = self::conflicts_by_path(&index)?;
    for resolution in resolutions {
        let stages = |conflicts: &HashMap<String, IndexConflict>| {
            conflicts.get(&resolution.path).map(conflict_stages)
        };
        if stages(&conflicts_by_path) != stages(&locked_conflicts) {
            return Err(conflict_error(&resolution.path, CONFLICT_CHANGED_IN_INDEX));
        }
        verify_unchanged_conflict(&repo, resolution, worktree_pin)?;
    }
    for resolution in &prepared {
        guard.verify()?;
        index
            .remove_path(Path::new(&resolution.path))
            .map_err(|err| conflict_err(&resolution.path, "index_remove_path", err.message()))?;
        if let Some(file) = &resolution.content {
            index.add_frombuffer(&file.entry, &file.stored).map_err(|err| {
                conflict_err(&resolution.path, "index_add_frombuffer", err.message())
            })?;
        }
        guard.verify()?;
    }

    for (path, entry) in &whole {
        guard.verify()?;
        index
            .remove_path(Path::new(path))
            .map_err(|err| conflict_err(path, "index_remove_path", err.message()))?;
        if let Some(entry) = entry {
            index.add(entry).map_err(|err| conflict_err(path, "index_add", err.message()))?;
        }
        guard.verify()?;
    }

    if prepared.iter().any(|resolution| resolution.content.is_some()) {
        let (_checkout_directory, checkout_root) = checkout_staging(&guard, repo_path)?;
        for resolution in &prepared {
            if let Some(file) = &resolution.content {
                guard.verify()?;
                let staged = index.get_path(Path::new(&resolution.path), 0).ok_or_else(|| {
                    conflict_error(&resolution.path, "resolved index entry is missing")
                })?;
                stage_worktree_content(
                    &repo,
                    &checkout_root,
                    &resolution.path,
                    staged.mode,
                    &file.worktree,
                )?;
                guard.verify()?;
            }
        }
        for resolution in &prepared {
            if resolution.content.is_some() {
                guard.verify()?;
                publish_conflict_path(&repo, &checkout_root, &resolution.path, worktree_pin)?;
                guard.verify()?;
            }
        }
    }

    for resolution in &prepared {
        if resolution.content.is_none() {
            guard.verify()?;
            remove_conflict_path(&repo, &resolution.path, worktree_pin)?;
            guard.verify()?;
        }
    }

    for (path, entry) in &whole {
        guard.verify()?;
        match entry {
            Some(entry) if entry.mode == GITLINK_MODE => {}
            Some(entry) => publish_whole_side(&repo, &guard, path, entry)?,
            None => {
                let current = conflict_workdir_content(&repo, path, worktree_pin)?;
                if !matches!(current, Some(WorkdirContent::Directory)) {
                    remove_conflict_path(&repo, path, worktree_pin)?;
                }
            }
        }
        guard.verify()?;
    }

    guard.verify()?;
    commit_index(&repo, GitEnvironmentPolicy::ScrubInherited, lock)?;
    guard.verify()
}

fn conflicts_by_path(index: &Index) -> Result<HashMap<String, IndexConflict>, Error> {
    let conflicts = index.conflicts().map_err(|err| git_err("index_conflicts", err))?;
    conflicts
        .map(|conflict| {
            let conflict = conflict.map_err(|err| git_err("index_conflict_next", err))?;
            Ok((conflict_path(&conflict)?, conflict))
        })
        .collect()
}

fn conflict_stages(conflict: &IndexConflict) -> [Option<(Oid, u32)>; 3] {
    [&conflict.ancestor, &conflict.our, &conflict.their]
        .map(|stage| stage.as_ref().map(|entry| (entry.id, entry.mode)))
}

fn verify_unchanged_conflict(
    repo: &Repository,
    resolution: &ConflictResolution,
    worktree_pin: Option<&std::fs::File>,
) -> Result<(), Error> {
    let path = &resolution.path;
    let content = conflict_workdir_content(repo, path, worktree_pin)?;
    if workdir_content_oid(repo, path, content.as_ref())? != resolution.workdir_oid {
        return Err(conflict_error(path, CONFLICT_CHANGED_ON_DISK));
    }
    Ok(())
}

fn workdir_content_oid(
    repo: &Repository,
    path: &str,
    content: Option<&WorkdirContent>,
) -> Result<Option<String>, Error> {
    let bytes = match content {
        Some(WorkdirContent::File(bytes) | WorkdirContent::Symlink(bytes)) => bytes,
        Some(WorkdirContent::Large { stamp, .. }) => return Ok(Some(stamp.clone())),
        Some(WorkdirContent::Directory) | None => return Ok(None),
    };
    Oid::hash_object_ext(ObjectType::Blob, bytes, repo.object_format())
        .map(|oid| Some(oid.to_string()))
        .map_err(|err| conflict_err(path, "hash_conflict", err.message()))
}

fn has_conflict_markers(content: &[u8]) -> bool {
    content.split(|byte| *byte == b'\n').any(|line| {
        line.strip_prefix(CONFLICT_START)
            .is_some_and(|rest| rest.first().is_none_or(u8::is_ascii_whitespace))
    })
}

pub fn compose_conflict_both(conflict: &MergeConflict, ours_first: bool) -> Result<Vec<u8>, Error> {
    let editor = conflict
        .editor
        .as_ref()
        .ok_or_else(|| conflict_error(&conflict.path, CONFLICT_NOT_EDITABLE))?;
    if editor.hunks.len() != conflict.hunks.len() {
        return Err(conflict_error(&conflict.path, "conflict editor hunks do not match"));
    }
    let base = utf8_conflict_lines(&conflict.path, &editor.content)?;
    let mut text = Vec::new();
    let mut next = 0usize;
    for (hunk, range) in conflict.hunks.iter().zip(&editor.hunks) {
        if range.start_line < next
            || range.start_line > range.end_line
            || range.end_line > base.len()
        {
            return Err(conflict_error(&conflict.path, "conflict editor hunk range is invalid"));
        }
        base[next..range.start_line].iter().for_each(|line| text.extend_from_slice(line));
        let ours = &base[range.start_line..range.end_line];
        let theirs = utf8_conflict_lines(&conflict.path, &hunk.theirs)?;
        let (first, second): (&[&[u8]], &[&[u8]]) =
            if ours_first { (ours, &theirs) } else { (&theirs, ours) };
        first.iter().chain(second).for_each(|line| text.extend_from_slice(line));
        next = range.end_line;
    }
    base[next..].iter().for_each(|line| text.extend_from_slice(line));
    Ok(text)
}

fn utf8_conflict_lines<'a>(path: &str, content: &'a [u8]) -> Result<Vec<&'a [u8]>, Error> {
    std::str::from_utf8(content).map_err(|_| conflict_error(path, CONFLICT_NOT_UTF8))?;
    Ok(content.split_inclusive(|byte| *byte == b'\n').collect())
}

pub fn validate_conflict_resolutions(resolutions: &[ConflictResolution]) -> Result<(), Error> {
    if resolutions.len() > MAX_CONFLICT_RESOLUTIONS {
        return Err(Error::Validation {
            reason: format!(
                "conflict resolution batches accept at most {MAX_CONFLICT_RESOLUTIONS} entries"
            ),
        });
    }
    let mut merged_bytes = 0usize;
    for resolution in resolutions {
        if let ConflictResolutionChoice::Merged { content } = &resolution.choice {
            if content.len() > MAX_MERGED_CONFLICT_CONTENT_BYTES {
                return Err(Error::Validation {
                    reason: format!(
                        "merged conflict content exceeds {MAX_MERGED_CONFLICT_CONTENT_BYTES} bytes"
                    ),
                });
            }
            merged_bytes =
                merged_bytes.checked_add(content.len()).ok_or_else(|| Error::Validation {
                    reason: "merged conflict content batch size overflowed".to_owned(),
                })?;
            if merged_bytes > MAX_MERGED_CONFLICT_BATCH_BYTES {
                return Err(Error::Validation {
                    reason: format!(
                        "merged conflict content batches accept at most {MAX_MERGED_CONFLICT_BATCH_BYTES} bytes"
                    ),
                });
            }
        }
    }
    Ok(())
}

struct PreparedResolution {
    path: String,
    content: Option<(IndexEntry, Vec<u8>)>,
    is_worktree_form: bool,
}

struct FilteredResolution {
    path: String,
    content: Option<FilteredFile>,
}

struct FilteredFile {
    entry: IndexEntry,
    worktree: Vec<u8>,
    stored: Vec<u8>,
}

fn filtered_resolutions(
    repo: &Repository,
    prepared: Vec<PreparedResolution>,
) -> Result<Vec<FilteredResolution>, Error> {
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let smudged = with_filters(repo, environment, FilterUse::Checkout, &|| Ok(()), || {
        prepared
            .into_iter()
            .map(|PreparedResolution { path, content, is_worktree_form }| {
                let content = match content {
                    Some((entry, content)) if !is_worktree_form => {
                        let worktree = worktree_blob_content(repo, &path, &entry, &content)?;
                        Some((entry, worktree))
                    }
                    content => content,
                };
                Ok((path, content))
            })
            .collect::<Result<Vec<_>, Error>>()
    })?;
    with_filters(repo, environment, FilterUse::Add, &|| Ok(()), || {
        smudged
            .into_iter()
            .map(|(path, content)| {
                let content = content
                    .map(|(entry, worktree)| {
                        let stored = stored_blob_content(repo, &path, entry.mode, &worktree)?;
                        Ok::<_, Error>(FilteredFile { entry, worktree, stored })
                    })
                    .transpose()?;
                Ok(FilteredResolution { path, content })
            })
            .collect()
    })
}

fn stored_blob_content(
    repo: &Repository,
    path: &str,
    mode: u32,
    worktree: &[u8],
) -> Result<Vec<u8>, Error> {
    if mode == SYMLINK_MODE {
        return Ok(worktree.to_vec());
    }
    repo.filter_to_odb(&validated_path(path)?, worktree)
        .map_err(|err| conflict_err(path, "filter_conflict", err.message()))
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

fn conflict_file(
    repo: &Repository,
    conflict: IndexConflict,
    content_bytes: &mut usize,
) -> Result<MergeConflict, Error> {
    let path = conflict_path(&conflict)?;
    validate_conflict_paths(&conflict, &path)?;
    if is_submodule_conflict(&conflict) {
        let sides = ConflictSidesOnly::Submodule {
            ours: submodule_side(repo, &path, conflict.our.as_ref())?,
            theirs: submodule_side(repo, &path, conflict.their.as_ref())?,
        };
        return Ok(sides_only_conflict(path, &conflict, None, sides));
    }
    let content = conflict_workdir_content(repo, &path, None)?;
    if matches!(content, Some(WorkdirContent::Directory)) {
        return Err(not_a_conflict_file(&path));
    }
    let workdir_oid = workdir_content_oid(repo, &path, content.as_ref())?;
    if let Some(bytes) = oversize(repo, &conflict, &path, content.as_ref(), *content_bytes)? {
        let sides = ConflictSidesOnly::Large { bytes };
        return Ok(sides_only_conflict(path, &conflict, workdir_oid, sides));
    }
    let editor = match &content {
        Some(WorkdirContent::File(bytes)) => parse_conflict_hunks(bytes),
        _ => None,
    };
    let mut hunks = editor.as_ref().map_or_else(Vec::new, |(_, hunks, _)| hunks.clone());
    let hunk_bytes = hunks
        .iter()
        .map(|hunk| {
            hunk.ours.len()
                + hunk.theirs.len()
                + hunk.ancestor.as_ref().map_or(0, Vec::len)
                + hunk.ours_label.len()
                + hunk.theirs_label.len()
        })
        .sum();
    reserve_conflict_content(content_bytes, hunk_bytes)?;
    if let Some((editor, _, _)) = &editor {
        reserve_conflict_content(content_bytes, editor.content.len())?;
    }
    let ancestor = conflict_blob(repo, conflict.ancestor, content_bytes)?;
    let ours = conflict_blob(repo, conflict.our, content_bytes)?;
    let theirs = conflict_blob(repo, conflict.their, content_bytes)?;
    let editor = match editor {
        Some((editor, _, theirs_content)) => {
            let ours_hunks = side_hunk_ranges(
                ours.as_ref(),
                &editor.content,
                &editor.hunks,
                &hunks,
                |hunk| &hunk.ours,
                &path,
            )?;
            let theirs_projection_hunks = hunks
                .iter()
                .map(|hunk| ConflictEditorHunk {
                    start_line: hunk.theirs_start,
                    end_line: hunk.theirs_end,
                })
                .collect::<Vec<_>>();
            let theirs_hunks = side_hunk_ranges(
                theirs.as_ref(),
                &theirs_content,
                &theirs_projection_hunks,
                &hunks,
                |hunk| &hunk.theirs,
                &path,
            )?;
            match (ours_hunks, theirs_hunks) {
                (Some(ours_hunks), Some(theirs_hunks)) => {
                    let (ours_provenance, theirs_provenance) = side_line_provenance(
                        ours.as_ref(),
                        theirs.as_ref(),
                        &ours_hunks,
                        &theirs_hunks,
                        &path,
                    )?;
                    for ((hunk, ours_range), theirs_range) in
                        hunks.iter_mut().zip(ours_hunks).zip(theirs_hunks)
                    {
                        hunk.ours_start = ours_range.start_line;
                        hunk.ours_end = ours_range.end_line;
                        hunk.theirs_start = theirs_range.start_line;
                        hunk.theirs_end = theirs_range.end_line;
                    }
                    Some(ConflictEditor { ours_provenance, theirs_provenance, ..editor })
                }
                _ => None,
            }
        }
        None => None,
    };

    Ok(MergeConflict {
        path,
        side_labels: [None, None],
        workdir_oid,
        ancestor,
        ours,
        theirs,
        hunks,
        editor,
        sides_only: None,
    })
}

fn stage_entries(conflict: &IndexConflict) -> impl Iterator<Item = &IndexEntry> {
    [&conflict.ancestor, &conflict.our, &conflict.their].into_iter().flatten()
}

fn is_submodule_conflict(conflict: &IndexConflict) -> bool {
    stage_entries(conflict).any(|entry| entry.mode == GITLINK_MODE)
}

fn blob_sizes(repo: &Repository, conflict: &IndexConflict, path: &str) -> Result<Vec<u64>, Error> {
    let database = repo.odb().map_err(|err| git_err("conflict_blob_odb", err))?;
    stage_entries(conflict)
        .map(|entry| {
            database
                .read_header(entry.id)
                .map(|(size, _)| size as u64)
                .map_err(|err| conflict_err(path, "conflict_blob_header", err.message()))
        })
        .collect()
}

fn oversize(
    repo: &Repository,
    conflict: &IndexConflict,
    path: &str,
    content: Option<&WorkdirContent>,
    listed_bytes: usize,
) -> Result<Option<u64>, Error> {
    let worktree = match content {
        Some(WorkdirContent::File(bytes) | WorkdirContent::Symlink(bytes)) => bytes.len() as u64,
        Some(WorkdirContent::Large { bytes, .. }) => *bytes,
        Some(WorkdirContent::Directory) | None => 0,
    };
    let sizes = blob_sizes(repo, conflict, path)?;
    let largest = sizes.iter().copied().fold(worktree, u64::max);
    let needed = sizes.iter().copied().fold(listed_bytes as u64, u64::saturating_add);
    let needed = needed.saturating_add(worktree.saturating_mul(2));
    let fits = largest <= MAX_CONFLICT_WORKDIR_BYTES && needed <= MAX_CONFLICT_CONTENT_BYTES as u64;
    Ok((!fits).then_some(largest))
}

fn sides_only_conflict(
    path: String,
    conflict: &IndexConflict,
    workdir_oid: Option<String>,
    sides_only: ConflictSidesOnly,
) -> MergeConflict {
    let side = |entry: &Option<IndexEntry>| {
        entry.as_ref().map(|entry| ConflictBlob {
            oid: entry.id.to_string(),
            mode: entry.mode,
            content: Vec::new(),
        })
    };
    MergeConflict {
        path,
        side_labels: [None, None],
        workdir_oid,
        ancestor: side(&conflict.ancestor),
        ours: side(&conflict.our),
        theirs: side(&conflict.their),
        hunks: Vec::new(),
        editor: None,
        sides_only: Some(sides_only),
    }
}

fn submodule_side(
    repo: &Repository,
    path: &str,
    entry: Option<&IndexEntry>,
) -> Result<Option<SubmoduleSide>, Error> {
    let Some(entry) = entry.filter(|entry| entry.mode == GITLINK_MODE) else {
        return Ok(None);
    };
    let commit = entry.id.to_string().chars().take(CONFLICT_REVISION_LEN).collect();
    let checkout = repo.workdir().map(|workdir| workdir.join(path));
    let subject = match checkout.filter(|checkout| checkout.join(SUBMODULE_GIT_DIR).exists()) {
        Some(checkout) => {
            let checkout = checkout
                .to_str()
                .ok_or_else(|| conflict_error(path, "submodule path is not valid UTF-8"))?;
            let submodule = open_repository(checkout)?;
            match submodule.find_commit(entry.id) {
                Ok(found) => found
                    .summary()
                    .map_err(|err| conflict_err(path, "submodule_subject", err.message()))?
                    .map(str::to_owned),
                Err(err) if err.code() == ErrorCode::NotFound => None,
                Err(err) => {
                    return Err(conflict_err(path, "submodule_commit", err.message()));
                }
            }
        }
        None => None,
    };
    Ok(Some(SubmoduleSide { commit, subject }))
}

fn chosen_whole_side(
    repo: &Repository,
    conflict: &IndexConflict,
    resolution: &ConflictResolution,
    worktree_pin: Option<&std::fs::File>,
) -> Result<Option<Option<IndexEntry>>, Error> {
    let path = &resolution.path;
    let whole = is_submodule_conflict(conflict)
        || matches!(
            conflict_workdir_content(repo, path, worktree_pin)?,
            Some(WorkdirContent::Large { .. })
        )
        || blob_sizes(repo, conflict, path)?.iter().any(|size| *size > MAX_CONFLICT_WORKDIR_BYTES);
    if !whole {
        return Ok(None);
    }
    if matches!(resolution.choice, ConflictResolutionChoice::Merged { .. }) {
        return Err(conflict_error(path, CONFLICT_SIDES_ONLY));
    }
    let entry = selected_entry(conflict, &resolution.choice, path)?;
    Ok(Some(entry.map(owned_index_entry)))
}

fn checkout_staging(
    guard: &LinkedWorktreeWriteGuard,
    repo_path: &str,
) -> Result<(tempfile::TempDir, OwnedFd), Error> {
    let root = guard.checkout_path()?;
    guard.verify()?;
    let directory = tempfile::Builder::new()
        .prefix(CONFLICT_CHECKOUT_PREFIX)
        .tempdir_in(&root)
        .map_err(|err| conflict_io_err(repo_path, "create_conflict_checkout", err))?;
    let descriptor = open(
        directory.path(),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|err| conflict_io_err(repo_path, "open_conflict_checkout", err.into()))?;
    guard.confirm_checkout_path(&root)?;
    Ok((directory, descriptor))
}

fn publish_whole_side(
    repo: &Repository,
    guard: &LinkedWorktreeWriteGuard,
    path: &str,
    entry: &IndexEntry,
) -> Result<(), Error> {
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let stored = blob_content(repo, entry, path)?;
    let worktree = with_filters(repo, environment, FilterUse::Checkout, &|| Ok(()), || {
        worktree_blob_content(repo, path, entry, &stored)
    })?;
    drop(stored);
    let (_directory, checkout_root) = checkout_staging(guard, path)?;
    stage_worktree_content(repo, &checkout_root, path, entry.mode, &worktree)?;
    guard.verify()?;
    publish_conflict_path(repo, &checkout_root, path, Some(guard.workdir_pin()))?;
    guard.verify()
}

fn line_offsets(content: &[u8]) -> Vec<usize> {
    let mut offsets = vec![0];
    for line in content.split_inclusive(|byte| *byte == b'\n') {
        offsets.push(offsets[offsets.len() - 1] + line.len());
    }
    offsets
}

fn normalized_lines(content: &[u8]) -> Vec<u8> {
    content
        .split_inclusive(|byte| *byte == b'\n')
        .flat_map(|line| {
            let mut line = line.to_vec();
            while matches!(line.last(), Some(b'\r' | b'\n')) {
                line.pop();
            }
            line.push(b'\n');
            line
        })
        .collect()
}

fn side_line_provenance(
    ours: Option<&ConflictBlob>,
    theirs: Option<&ConflictBlob>,
    ours_hunks: &[ConflictEditorHunk],
    theirs_hunks: &[ConflictEditorHunk],
    path: &str,
) -> Result<(Vec<ConflictOutsideLine>, Vec<ConflictOutsideLine>), Error> {
    let ours_content = ours.map_or(&[][..], |blob| blob.content.as_slice());
    let theirs_content = theirs.map_or(&[][..], |blob| blob.content.as_slice());
    let ours_offsets = line_offsets(ours_content);
    let theirs_offsets = line_offsets(theirs_content);
    let mut ours_lines = vec![ConflictOutsideLine::Common; ours_offsets.len() - 1];
    let mut theirs_lines = vec![ConflictOutsideLine::Common; theirs_offsets.len() - 1];
    let mut ours_start = 0;
    let mut theirs_start = 0;
    for index in 0..=ours_hunks.len() {
        let ours_end = ours_hunks.get(index).map_or(ours_lines.len(), |range| range.start_line);
        let theirs_end =
            theirs_hunks.get(index).map_or(theirs_lines.len(), |range| range.start_line);
        let ours_from = ours_offsets
            .get(ours_start)
            .ok_or_else(|| conflict_error(path, "invalid ours provenance range"))?;
        let ours_to = ours_offsets
            .get(ours_end)
            .ok_or_else(|| conflict_error(path, "invalid ours provenance range"))?;
        let theirs_from = theirs_offsets
            .get(theirs_start)
            .ok_or_else(|| conflict_error(path, "invalid theirs provenance range"))?;
        let theirs_to = theirs_offsets
            .get(theirs_end)
            .ok_or_else(|| conflict_error(path, "invalid theirs provenance range"))?;
        let ours_bytes = ours_content
            .get(*ours_from..*ours_to)
            .ok_or_else(|| conflict_error(path, "invalid ours provenance range"))?;
        let theirs_bytes = theirs_content
            .get(*theirs_from..*theirs_to)
            .ok_or_else(|| conflict_error(path, "invalid theirs provenance range"))?;
        let mut options = DiffOptions::new();
        options.context_lines(0).interhunk_lines(0);
        let patch = Patch::from_buffers(ours_bytes, None, theirs_bytes, None, Some(&mut options))
            .map_err(|err| conflict_err(path, "conflict_provenance_diff", err.message()))?;
        for hunk_index in 0..patch.num_hunks() {
            let (_, line_count) = patch
                .hunk(hunk_index)
                .map_err(|err| conflict_err(path, "conflict_provenance_hunk", err.message()))?;
            for line_index in 0..line_count {
                let line = patch
                    .line_in_hunk(hunk_index, line_index)
                    .map_err(|err| conflict_err(path, "conflict_provenance_line", err.message()))?;
                match line.origin() {
                    '-' => {
                        let number = line
                            .old_lineno()
                            .ok_or_else(|| conflict_error(path, "missing ours provenance line"))?
                            as usize;
                        let position = ours_start
                            .checked_add(number)
                            .and_then(|value| value.checked_sub(1))
                            .ok_or_else(|| conflict_error(path, "invalid ours provenance line"))?;
                        if position >= ours_end {
                            return Err(conflict_error(path, "invalid ours provenance line"));
                        }
                        let slot = ours_lines
                            .get_mut(position)
                            .ok_or_else(|| conflict_error(path, "invalid ours provenance line"))?;
                        *slot = ConflictOutsideLine::Ours;
                    }
                    '+' => {
                        let number = line
                            .new_lineno()
                            .ok_or_else(|| conflict_error(path, "missing theirs provenance line"))?
                            as usize;
                        let position = theirs_start
                            .checked_add(number)
                            .and_then(|value| value.checked_sub(1))
                            .ok_or_else(|| {
                                conflict_error(path, "invalid theirs provenance line")
                            })?;
                        if position >= theirs_end {
                            return Err(conflict_error(path, "invalid theirs provenance line"));
                        }
                        let slot = theirs_lines.get_mut(position).ok_or_else(|| {
                            conflict_error(path, "invalid theirs provenance line")
                        })?;
                        *slot = ConflictOutsideLine::Theirs;
                    }
                    _ => {}
                }
            }
        }
        if let Some(range) = ours_hunks.get(index) {
            ours_start = range.end_line;
        }
        if let Some(range) = theirs_hunks.get(index) {
            theirs_start = range.end_line;
        }
    }
    Ok((ours_lines, theirs_lines))
}

fn side_hunk_ranges(
    blob: Option<&ConflictBlob>,
    projection: &[u8],
    projection_hunks: &[ConflictEditorHunk],
    hunks: &[ConflictHunk],
    content: impl Fn(&ConflictHunk) -> &[u8],
    path: &str,
) -> Result<Option<Vec<ConflictEditorHunk>>, Error> {
    let Some(blob) = blob else {
        return Ok(Some(
            hunks.iter().map(|_| ConflictEditorHunk { start_line: 0, end_line: 0 }).collect(),
        ));
    };
    if projection_hunks.len() != hunks.len() {
        return Ok(None);
    }
    let projection = normalized_lines(projection);
    let side = normalized_lines(&blob.content);
    let mut options = DiffOptions::new();
    options.context_lines(0).interhunk_lines(0);
    let patch = Patch::from_buffers(&projection, None, &side, None, Some(&mut options))
        .map_err(|err| conflict_err(path, "conflict_side_diff", err.message()))?;
    let mut changes = Vec::with_capacity(patch.num_hunks());
    for index in 0..patch.num_hunks() {
        let (change, _) = patch
            .hunk(index)
            .map_err(|err| conflict_err(path, "conflict_side_hunk", err.message()))?;
        let old_lines = change.old_lines() as usize;
        let new_lines = change.new_lines() as usize;
        let old_start = change.old_start() as usize;
        let start = if old_lines == 0 { old_start } else { old_start.saturating_sub(1) };
        changes.push((start, old_lines, new_lines));
    }
    let offsets = line_offsets(&side);
    let mut ranges = Vec::with_capacity(hunks.len());
    for (range, hunk) in projection_hunks.iter().zip(hunks) {
        let mut shift = 0isize;
        for &(start, old_lines, new_lines) in &changes {
            let end = start + old_lines;
            if end <= range.start_line {
                shift += new_lines as isize - old_lines as isize;
            } else if start < range.end_line {
                return Ok(None);
            }
        }
        let Some(start_line) = range.start_line.checked_add_signed(shift) else { return Ok(None) };
        let Some(end_line) = range.end_line.checked_add_signed(shift) else { return Ok(None) };
        let Some(start_byte) = offsets.get(start_line) else { return Ok(None) };
        let Some(end_byte) = offsets.get(end_line) else { return Ok(None) };
        if side.get(*start_byte..*end_byte) != Some(normalized_lines(content(hunk)).as_slice()) {
            return Ok(None);
        }
        ranges.push(ConflictEditorHunk { start_line, end_line });
    }
    Ok(Some(ranges))
}

fn prepare_resolution(
    repo: &Repository,
    conflict: &IndexConflict,
    resolution: &ConflictResolution,
) -> Result<PreparedResolution, Error> {
    let selected = selected_entry(conflict, &resolution.choice, &resolution.path)?;
    let content = match (&resolution.choice, selected) {
        (ConflictResolutionChoice::Merged { content }, Some(entry)) => {
            if has_conflict_markers(content) {
                return Err(conflict_error(&resolution.path, CONFLICT_MARKERS_LEFT));
            }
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

    let is_worktree_form = matches!(resolution.choice, ConflictResolutionChoice::Merged { .. });
    Ok(PreparedResolution { path: resolution.path.clone(), content, is_worktree_form })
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
    content_bytes: &mut usize,
) -> Result<Option<ConflictBlob>, Error> {
    match entry {
        Some(entry) => {
            let path = index_entry_path(&entry)?;
            let database = repo.odb().map_err(|err| git_err("conflict_blob_odb", err))?;
            let (size, kind) = database
                .read_header(entry.id)
                .map_err(|err| conflict_err(&path, "conflict_blob_header", err.message()))?;
            if kind != ObjectType::Blob {
                return Err(conflict_error(&path, "conflict index entry is not a blob"));
            }
            reserve_conflict_content(content_bytes, size)?;
            let content = blob_content(repo, &entry, &path)?;
            Ok(Some(ConflictBlob { oid: entry.id.to_string(), mode: entry.mode, content }))
        }
        None => Ok(None),
    }
}

fn reserve_conflict_content(content_bytes: &mut usize, size: usize) -> Result<(), Error> {
    let next_bytes = content_bytes.checked_add(size).ok_or(Error::OutputLimitExceeded {
        operation: LIST_CONFLICTS,
        limit: MAX_CONFLICT_CONTENT_BYTES,
    })?;
    if next_bytes > MAX_CONFLICT_CONTENT_BYTES {
        return Err(Error::OutputLimitExceeded {
            operation: LIST_CONFLICTS,
            limit: MAX_CONFLICT_CONTENT_BYTES,
        });
    }
    *content_bytes = next_bytes;
    Ok(())
}

fn blob_content(repo: &Repository, entry: &IndexEntry, path: &str) -> Result<Vec<u8>, Error> {
    repo.find_blob(entry.id)
        .map(|blob| blob.content().to_vec())
        .map_err(|err| conflict_err(path, "find_blob", err.message()))
}

enum WorkdirContent {
    File(Vec<u8>),
    Symlink(Vec<u8>),
    Large { bytes: u64, stamp: String },
    Directory,
}

fn not_a_conflict_file(path: &str) -> Error {
    Error::Validation {
        reason: format!("path '{path}' is not a regular conflict file or index symlink"),
    }
}

fn read_bounded_workdir_file(path: &str, file: std::fs::File) -> Result<WorkdirContent, Error> {
    let metadata = file.metadata().map_err(|err| conflict_io_err(path, "inspect_conflict", err))?;
    let large = |bytes| WorkdirContent::Large {
        bytes,
        stamp: format!(
            "large:{bytes}:{}:{}:{}",
            metadata.mtime(),
            metadata.mtime_nsec(),
            metadata.ino()
        ),
    };
    if metadata.len() > MAX_CONFLICT_WORKDIR_BYTES {
        return Ok(large(metadata.len()));
    }
    let mut content = Vec::new();
    file.take(MAX_CONFLICT_WORKDIR_BYTES + 1)
        .read_to_end(&mut content)
        .map_err(|err| conflict_io_err(path, "read_conflict", err))?;
    if content.len() as u64 > MAX_CONFLICT_WORKDIR_BYTES {
        return Ok(large(content.len() as u64));
    }
    Ok(WorkdirContent::File(content))
}

fn conflict_workdir_content(
    repo: &Repository,
    path: &str,
    worktree_pin: Option<&std::fs::File>,
) -> Result<Option<WorkdirContent>, Error> {
    let Some((parent, name)) = conflict_parent(repo, path, worktree_pin)? else {
        return Ok(None);
    };
    let info = match statat(&parent, &name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(info) => info,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(err) => return Err(conflict_io_err(path, "inspect_conflict", err.into())),
    };
    let kind = FileType::from_raw_mode(info.st_mode);
    if kind == FileType::Symlink {
        let target = readlinkat(&parent, &name, Vec::new())
            .map_err(|err| conflict_io_err(path, "read_conflict_symlink", err.into()))?;
        return Ok(Some(WorkdirContent::Symlink(target.into_bytes())));
    }
    if kind == FileType::Directory {
        return Ok(Some(WorkdirContent::Directory));
    }
    if kind != FileType::RegularFile {
        return Err(not_a_conflict_file(path));
    }
    let descriptor = openat(
        &parent,
        &name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|err| conflict_io_err(path, "open_conflict", err.into()))?;
    let file = std::fs::File::from(descriptor);
    if !file.metadata().map_err(|err| conflict_io_err(path, "inspect_conflict", err))?.is_file() {
        return Err(Error::Validation {
            reason: format!("path '{path}' is not a regular conflict file"),
        });
    }
    read_bounded_workdir_file(path, file).map(Some)
}

pub(crate) fn worktree_blob_content(
    repo: &Repository,
    path: &str,
    entry: &IndexEntry,
    content: &[u8],
) -> Result<Vec<u8>, Error> {
    if entry.mode == SYMLINK_MODE {
        return Ok(content.to_vec());
    }
    let relative = validated_path(path)?;
    let blob = repo
        .find_blob(entry.id)
        .map_err(|err| conflict_err(path, "find_resolved_blob", err.message()))?;
    repo.filter_to_worktree(&relative, &blob)
        .map_err(|err| conflict_err(path, "filter_conflict", err.message()))
}

pub(crate) fn stage_worktree_content(
    repo: &Repository,
    checkout_root: &OwnedFd,
    path: &str,
    mode: u32,
    bytes: &[u8],
) -> Result<(), Error> {
    let relative = validated_path(path)?;
    let (parent, name) = anchored_conflict_parent_fd(checkout_root, &relative, path, true)?
        .ok_or_else(|| conflict_error(path, "conflict path has no parent directory"))?;
    let permissions = match mode {
        SYMLINK_MODE
            if core_symlinks_enabled(repo, OP_CONFLICT_REPO_CONFIG, OP_CONFLICT_SYMLINKS)? =>
        {
            return symlinkat(OsStr::from_bytes(bytes), &parent, &name)
                .map_err(|err| conflict_io_err(path, "create_conflict_symlink", err.into()));
        }
        SYMLINK_MODE | REGULAR_MODE => REGULAR_PERMISSIONS,
        EXECUTABLE_MODE => EXECUTABLE_PERMISSIONS,
        _ => return Err(conflict_error(path, "unsupported conflict file mode")),
    };
    let descriptor = openat(
        &parent,
        &name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(permissions),
    )
    .map_err(|err| conflict_io_err(path, "create_conflict_file", err.into()))?;
    let mut file = std::fs::File::from(descriptor);
    file.write_all(bytes).map_err(|err| conflict_io_err(path, "write_conflict_file", err))
}

pub(crate) fn conflict_parent(
    repo: &Repository,
    path: &str,
    worktree_pin: Option<&std::fs::File>,
) -> Result<Option<(OwnedFd, OsString)>, Error> {
    validated_index_entry_path(repo, path)?;
    let relative = validated_path(path)?;
    if let Some(pin) = worktree_pin {
        let root =
            dup(pin).map_err(|err| conflict_io_err(path, "duplicate_conflict_root", err.into()))?;
        return anchored_conflict_parent_fd(&root, &relative, path, false);
    }
    let root = repo.workdir().ok_or_else(|| Error::Validation {
        reason: "repository has no working directory".to_string(),
    })?;
    let root = root.canonicalize().map_err(|err| Error::Validation {
        reason: format!("repository root cannot be canonicalized: {err}"),
    })?;
    anchored_conflict_parent(&root, &relative, path, false)
}

pub(crate) fn anchored_conflict_parent(
    root: &Path,
    relative: &Path,
    path: &str,
    create: bool,
) -> Result<Option<(OwnedFd, OsString)>, Error> {
    let root_flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let root = open(root, root_flags, Mode::empty())
        .map_err(|err| conflict_io_err(path, "open_conflict_root", err.into()))?;
    anchored_conflict_parent_fd(&root, relative, path, create)
}

fn anchored_conflict_parent_fd(
    root: &OwnedFd,
    relative: &Path,
    path: &str,
    create: bool,
) -> Result<Option<(OwnedFd, OsString)>, Error> {
    let mut components = relative.components().peekable();
    let root_flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut parent =
        dup(root).map_err(|err| conflict_io_err(path, "duplicate_conflict_root", err.into()))?;
    while let Some(component) = components.next() {
        if components.peek().is_none() {
            return Ok(Some((parent, component.as_os_str().to_os_string())));
        }
        let name = component.as_os_str();
        parent = match openat(&parent, name, root_flags, Mode::empty()) {
            Ok(directory) => directory,
            Err(rustix::io::Errno::NOENT) if create => {
                mkdirat(&parent, name, Mode::from_raw_mode(CONFLICT_DIRECTORY_MODE))
                    .map_err(|err| conflict_io_err(path, "create_conflict_parent", err.into()))?;
                openat(&parent, name, root_flags, Mode::empty())
                    .map_err(|err| conflict_io_err(path, "open_conflict_parent", err.into()))?
            }
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(err) => return Err(conflict_io_err(path, "open_conflict_parent", err.into())),
        };
    }
    Err(conflict_error(path, "conflict path has no file name"))
}

fn publish_conflict_path(
    repo: &Repository,
    checkout_root: &OwnedFd,
    path: &str,
    worktree_pin: Option<&std::fs::File>,
) -> Result<(), Error> {
    let relative = validated_path(path)?;
    let (source_parent, source_name) =
        anchored_conflict_parent_fd(checkout_root, &relative, path, false)?
            .ok_or_else(|| conflict_error(path, "checkout did not create a parent directory"))?;
    let destination = match worktree_pin {
        Some(pin) => {
            let root = dup(pin)
                .map_err(|err| conflict_io_err(path, "duplicate_conflict_root", err.into()))?;
            anchored_conflict_parent_fd(&root, &relative, path, true)?
        }
        None => {
            let root = repo.workdir().ok_or_else(|| Error::Validation {
                reason: "repository has no working directory".to_string(),
            })?;
            anchored_conflict_parent(root, &relative, path, true)?
        }
    };
    let (destination_parent, destination_name) =
        destination.ok_or_else(|| conflict_error(path, "conflict path has no parent directory"))?;
    renameat(&source_parent, &source_name, &destination_parent, &destination_name)
        .map_err(|err| conflict_io_err(path, "publish_conflict", err.into()))
}

fn remove_conflict_path(
    repo: &Repository,
    path: &str,
    worktree_pin: Option<&std::fs::File>,
) -> Result<(), Error> {
    let Some((parent, name)) = conflict_parent(repo, path, worktree_pin)? else {
        return Ok(());
    };
    match unlinkat(&parent, &name, AtFlags::empty()) {
        Ok(()) | Err(rustix::io::Errno::NOENT) => Ok(()),
        Err(err) => Err(conflict_io_err(path, "remove_conflict", err.into())),
    }
}

fn parse_conflict_hunks(content: &[u8]) -> Option<(ConflictEditor, Vec<ConflictHunk>, Vec<u8>)> {
    let mut parser = ConflictHunkParser::new();

    for line in content.split_inclusive(|byte| *byte == b'\n') {
        if !parser.push(line) {
            return None;
        }
    }

    parser.finish()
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
    editor_content: Vec<u8>,
    theirs_content: Vec<u8>,
    editor_hunks: Vec<ConflictEditorHunk>,
    ours_line: usize,
    theirs_line: usize,
    ours_start: usize,
    theirs_start: usize,
    file_line: usize,
    marker_start_line: usize,
    ours_label: String,
}

fn marker_label(line: &[u8], marker: &[u8]) -> String {
    String::from_utf8_lossy(&line[marker.len()..]).trim().to_owned()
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
            editor_content: Vec::new(),
            theirs_content: Vec::new(),
            editor_hunks: Vec::new(),
            ours_line: 0,
            theirs_line: 0,
            ours_start: 0,
            theirs_start: 0,
            file_line: 0,
            marker_start_line: 0,
            ours_label: String::new(),
        }
    }

    fn push(&mut self, line: &[u8]) -> bool {
        self.file_line += 1;
        match self.state {
            ConflictHunkState::Outside => {
                if line.starts_with(CONFLICT_START) {
                    self.ours_start = self.ours_line;
                    self.theirs_start = self.theirs_line;
                    self.marker_start_line = self.file_line;
                    self.ours_label = marker_label(line, CONFLICT_START);
                    self.state = ConflictHunkState::Ours;
                } else {
                    self.editor_content.extend_from_slice(line);
                    self.theirs_content.extend_from_slice(line);
                    self.ours_line += 1;
                    self.theirs_line += 1;
                }
            }
            ConflictHunkState::Ours => {
                if line.starts_with(CONFLICT_ANCESTOR) {
                    self.include_ancestor = true;
                    self.state = ConflictHunkState::Ancestor;
                } else if line.starts_with(CONFLICT_DIVIDER) {
                    self.state = ConflictHunkState::Theirs;
                } else if line.starts_with(CONFLICT_START) || line.starts_with(CONFLICT_END) {
                    return false;
                } else {
                    self.ours.extend_from_slice(line);
                    self.editor_content.extend_from_slice(line);
                    self.ours_line += 1;
                }
            }
            ConflictHunkState::Ancestor => {
                if line.starts_with(CONFLICT_DIVIDER) {
                    self.state = ConflictHunkState::Theirs;
                } else if line.starts_with(CONFLICT_START)
                    || line.starts_with(CONFLICT_ANCESTOR)
                    || line.starts_with(CONFLICT_END)
                {
                    return false;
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
                    self.hunks.push(ConflictHunk {
                        ancestor,
                        ours,
                        theirs,
                        ours_start: self.ours_start,
                        ours_end: self.ours_line,
                        theirs_start: self.theirs_start,
                        theirs_end: self.theirs_line,
                        marker_start_line: self.marker_start_line,
                        marker_end_line: self.file_line,
                        ours_label: std::mem::take(&mut self.ours_label),
                        theirs_label: marker_label(line, CONFLICT_END),
                    });
                    self.editor_hunks.push(ConflictEditorHunk {
                        start_line: self.ours_start,
                        end_line: self.ours_line,
                    });
                    self.include_ancestor = false;
                    self.state = ConflictHunkState::Outside;
                } else if line.starts_with(CONFLICT_START)
                    || line.starts_with(CONFLICT_ANCESTOR)
                    || line.starts_with(CONFLICT_DIVIDER)
                {
                    return false;
                } else {
                    self.theirs.extend_from_slice(line);
                    self.theirs_content.extend_from_slice(line);
                    self.theirs_line += 1;
                }
            }
        }
        true
    }

    fn finish(self) -> Option<(ConflictEditor, Vec<ConflictHunk>, Vec<u8>)> {
        match self.state {
            ConflictHunkState::Outside => Some((
                ConflictEditor {
                    content: self.editor_content,
                    hunks: self.editor_hunks,
                    ours_provenance: Vec::new(),
                    theirs_provenance: Vec::new(),
                },
                self.hunks,
                self.theirs_content,
            )),
            _ => None,
        }
    }
}

fn validate_resolution_paths(
    repo: &Repository,
    resolutions: &[ConflictResolution],
) -> Result<(), Error> {
    let mut paths = HashSet::with_capacity(resolutions.len());
    for resolution in resolutions {
        validated_index_entry_path(repo, &resolution.path)?;
        if !paths.insert(&resolution.path) {
            return Err(conflict_error(&resolution.path, "duplicate conflict resolution path"));
        }
    }
    Ok(())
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
