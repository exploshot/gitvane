use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use git2::{
    ApplyLocation, ApplyOptions, Delta, Diff, DiffDelta, DiffFile, DiffHunk, DiffOptions, Email,
    EmailCreateOptions, ErrorCode, FileMode, Index, Oid, Patch, Repository,
};
use shared_errors::Error;
use shared_types::{PatchApplyOutcome, PatchApplyRequest};

use crate::GitEnvironmentPolicy;
use crate::checkout_filters::restoring_on_failure;
use crate::diff::resolve_tree;
use crate::discard::index_entry;
use crate::external_filter::{FilterUse, with_clean_filters, with_filters};
use crate::repository::{FirstParentTreeError, first_parent_tree, git_err, open_repository};
use crate::validation::{
    canonical_git_directories, nearest_existing_ancestor, validated_oid, validated_repo_path,
};
use crate::worktree_update::changes as checkout_changes;

const BYTES_PER_MEBIBYTE: usize = 1024 * 1024;
const MAX_PATCH_MEBIBYTES: usize = 4;
pub const MAX_PATCH_BYTES: usize = MAX_PATCH_MEBIBYTES * BYTES_PER_MEBIBYTE;
const MAX_PATCH_DELTAS: usize = 4096;

const EXECUTE_BITS: u32 = 0o111;
const DELTA_INDEX_OFFSET: usize = 1;
const GIT_DIRECTORY_COMPONENT: &str = ".git";
const EMPTY_PATCH: &str = "patch text is empty";
const OVERSIZED_PATCH: &str = "patch text exceeds the accepted size";
const NO_DELTAS: &str = "patch describes no file change";
const TOO_MANY_DELTAS: &str = "patch describes more files than the accepted limit";
const MISSING_DELTA_PATH: &str = "patch delta names no file path";
const NON_UTF8_PATH: &str = "patch path is not valid UTF-8";
const GIT_DIRECTORY_NAMED: &str = "patch path names a git directory component";
const GIT_DIRECTORY_TARGET: &str = "patch path resolves into a repository git directory";
const SYMBOLIC_LINK_DELTA: &str = "patch changes a symbolic link";
const EXECUTABLE_DELTA: &str = "patch sets the executable bit";
const GITLINK_DELTA: &str = "patch changes a submodule gitlink";
const DIRECTORY_DELTA: &str = "patch changes a directory entry";
const UNRESOLVABLE_ANCESTOR: &str = "patch path has no resolvable repository ancestor";
const UNRESOLVABLE_GIT_DIRECTORY: &str = "repository git directory cannot be canonicalized";
const CREATE_PATCH: &str = "create_patch_from_commit";
const MERGE_PATCH_UNSUPPORTED: &str = "merge commits require a selected mainline parent";
const EMPTY_COMMIT_PATCH: &str = "commit contains no file changes";
const PATCH_NOT_UTF8: &str = "generated patch is not UTF-8";
const HUNK_NOT_IN_REVISION: &str = "hunk is not in the revision diff";
const HUNK_OF_NEW_PATH: &str =
    "the revision adds or renames this file, so a single hunk of it cannot be reverted";
const REVERT_DIFF: &str = "revert_hunk_diff";
const PATCHED_BLOBS: &str = "patched_blobs";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HunkRange {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
}

impl HunkRange {
    fn reversed(self) -> (u32, u32, u32, u32) {
        (self.new_start, self.new_lines, self.old_start, self.old_lines)
    }
}

pub fn create_patch_from_commit(repo_path: &str, commit_oid: &str) -> Result<String, Error> {
    let repo = open_repository(repo_path)?;
    let oid = validated_oid(commit_oid)?;
    let commit = repo.find_commit(oid).map_err(|err| git_err(CREATE_PATCH, err))?;
    if commit.parent_count() > 1 {
        return Err(Error::Validation { reason: MERGE_PATCH_UNSUPPORTED.into() });
    }
    let tree = commit.tree().map_err(|err| git_err(CREATE_PATCH, err))?;
    let parent_tree = first_parent_tree(&commit).map_err(|error| match error {
        FirstParentTreeError::Parent(error) | FirstParentTreeError::Tree(error) => {
            git_err(CREATE_PATCH, error)
        }
    })?;
    let diff = repo
        .diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)
        .map_err(|err| git_err(CREATE_PATCH, err))?;
    if diff.deltas().next().is_none() {
        return Err(Error::Validation { reason: EMPTY_COMMIT_PATCH.into() });
    }
    let email = Email::from_commit(&commit, &mut EmailCreateOptions::new())
        .map_err(|err| git_err(CREATE_PATCH, err))?;
    if email.as_slice().len() > MAX_PATCH_BYTES {
        return Err(Error::Validation {
            reason: format!("{OVERSIZED_PATCH} of {MAX_PATCH_BYTES} bytes"),
        });
    }
    let patch = std::str::from_utf8(email.as_slice())
        .map_err(|err| Error::Validation { reason: format!("{PATCH_NOT_UTF8}: {err}") })?;
    Ok(patch.to_string())
}

pub fn apply_patch(
    repo_path: &str,
    request: PatchApplyRequest,
) -> Result<PatchApplyOutcome, Error> {
    let patch_text = bounded_patch_text(&request.patch_text)?;
    let repo = open_repository(repo_path)?;
    let diff = Diff::from_buffer(patch_text)
        .map_err(|err| Error::PatchRejected { detail: err.message().to_string() })?;
    let delta_paths = validated_delta_paths(&repo, &diff)?;
    let environment = GitEnvironmentPolicy::ScrubInherited;
    with_filters(&repo, environment, FilterUse::Checkout, &|| Ok(()), || {
        check_applies(&repo, &diff, &delta_paths)
    })?;
    let patched = patched_blobs(&repo, &diff, &delta_paths, None)?;
    apply_filtered(&repo, &diff, &patched, || {
        repo.apply(&diff, ApplyLocation::WorkDir, None)
            .map_err(|failure| apply_failure(&failure, &delta_paths))
    })?;
    let applied_paths: BTreeSet<String> = delta_paths.into_iter().collect();
    Ok(PatchApplyOutcome {
        applied_paths: applied_paths.into_iter().collect(),
        conflicted_paths: Vec::new(),
        skipped_paths: Vec::new(),
    })
}

pub fn revert_hunk(
    repo_path: &str,
    old_sha: Option<&str>,
    new_sha: &str,
    path: &str,
    range: HunkRange,
) -> Result<PatchApplyOutcome, Error> {
    let repo = open_repository(repo_path)?;
    let old_tree = old_sha.map(|sha| resolve_tree(&repo, sha)).transpose()?;
    let new_tree = resolve_tree(&repo, new_sha)?;
    let mut diff_options = DiffOptions::new();
    diff_options
        .disable_pathspec_match(true)
        .pathspec(path)
        .map_err(|err| git_err(REVERT_DIFF, err))?;
    let diff = repo
        .diff_tree_to_tree(Some(&new_tree), old_tree.as_ref(), Some(&mut diff_options))
        .map_err(|err| git_err(REVERT_DIFF, err))?;
    let delta_paths = validated_delta_paths(&repo, &diff)?;
    let wanted = range.reversed();
    let matched = Patch::from_diff(&diff, 0)
        .and_then(|patch| patch.map(|patch| matching_hunks(&patch, wanted)).transpose())
        .map_err(|err| git_err(REVERT_DIFF, err))?;
    if delta_paths.len() != 1 || matched != Some(1) {
        let new_path = diff.deltas().any(|delta| delta.status() == Delta::Deleted);
        let detail = if new_path { HUNK_OF_NEW_PATH } else { HUNK_NOT_IN_REVISION };
        return Err(Error::PatchRejected { detail: detail.to_string() });
    }
    let mut options = ApplyOptions::new();
    options.hunk_callback(|hunk| hunk.is_some_and(|hunk| hunk_range(&hunk) == wanted));
    let patched = patched_blobs(&repo, &diff, &delta_paths, Some(&mut options))?;
    apply_filtered(&repo, &diff, &patched, || {
        repo.apply(&diff, ApplyLocation::WorkDir, Some(&mut options))
            .map_err(|failure| apply_failure(&failure, &delta_paths))
    })?;
    Ok(PatchApplyOutcome {
        applied_paths: delta_paths,
        conflicted_paths: Vec::new(),
        skipped_paths: Vec::new(),
    })
}

fn patched_blobs(
    repo: &Repository,
    diff: &Diff<'_>,
    delta_paths: &[String],
    options: Option<&mut ApplyOptions<'_>>,
) -> Result<Vec<(PathBuf, Oid)>, Error> {
    let failed = |error| git_err(PATCHED_BLOBS, error);
    let workdir = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: UNRESOLVABLE_ANCESTOR.to_owned() })?;
    let mut preimage = Index::new_ext(repo.object_format()).map_err(failed)?;
    with_clean_filters(repo, GitEnvironmentPolicy::ScrubInherited, || {
        for delta in diff.deltas().filter(|delta| delta.status() != Delta::Added) {
            let file = delta.old_file();
            let Some(path) = file.path() else {
                return Err(Error::Validation { reason: MISSING_DELTA_PATH.to_owned() });
            };
            let Some((mode, stored)) = stored_form(repo, &workdir.join(path), path, file.mode())?
            else {
                continue;
            };
            let id = repo.blob(&stored).map_err(failed)?;
            let entry = index_entry(path.as_os_str().as_bytes().to_vec(), id, u32::from(mode));
            preimage.add(&entry).map_err(failed)?;
        }
        Ok(())
    })?;
    let tree = preimage.write_tree_to(repo).and_then(|id| repo.find_tree(id)).map_err(failed)?;
    let patched = repo
        .apply_to_tree(&tree, diff, options)
        .map_err(|failure| apply_failure(&failure, delta_paths))?;
    Ok(patched
        .iter()
        .map(|entry| (PathBuf::from(OsString::from_vec(entry.path)), entry.id))
        .collect())
}

fn stored_form(
    repo: &Repository,
    file: &Path,
    relative: &Path,
    mode: FileMode,
) -> Result<Option<(FileMode, Vec<u8>)>, Error> {
    let failed = |error: std::io::Error| Error::Repo {
        operation: PATCHED_BLOBS,
        path: Some(relative.to_path_buf()),
        detail: error.to_string(),
    };
    let mode = match mode {
        FileMode::Unreadable => match std::fs::symlink_metadata(file) {
            Ok(metadata) if metadata.is_symlink() => FileMode::Link,
            Ok(metadata) if metadata.mode() & EXECUTE_BITS != 0 => FileMode::BlobExecutable,
            Ok(_) => FileMode::Blob,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failed(error)),
        },
        stated => stated,
    };
    let read = match mode {
        FileMode::Link => std::fs::read_link(file).map(|target| target.into_os_string().into_vec()),
        FileMode::Blob | FileMode::BlobExecutable | FileMode::BlobGroupWritable => {
            std::fs::read(file)
        }
        FileMode::Unreadable | FileMode::Tree | FileMode::Commit => return Ok(None),
    };
    let content = match read {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(failed(error)),
    };
    if mode == FileMode::Link {
        return Ok(Some((mode, content)));
    }
    repo.filter_to_odb(relative, &content)
        .map(|stored| Some((mode, stored)))
        .map_err(|error| git_err(PATCHED_BLOBS, error))
}

fn apply_filtered(
    repo: &Repository,
    diff: &Diff<'_>,
    patched: &[(PathBuf, Oid)],
    apply: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    let environment = GitEnvironmentPolicy::ScrubInherited;
    let changes = checkout_changes(diff)?;
    restoring_on_failure(repo, &changes, environment, patched, || {
        with_filters(repo, environment, FilterUse::Checkout, &|| Ok(()), apply)
    })
}

pub(crate) fn hunk_range(hunk: &DiffHunk<'_>) -> (u32, u32, u32, u32) {
    (hunk.old_start(), hunk.old_lines(), hunk.new_start(), hunk.new_lines())
}

pub(crate) fn matching_hunks(
    patch: &Patch<'_>,
    wanted: (u32, u32, u32, u32),
) -> Result<usize, git2::Error> {
    let mut matching = 0;
    for index in 0..patch.num_hunks() {
        matching += usize::from(hunk_range(&patch.hunk(index)?.0) == wanted);
    }
    Ok(matching)
}

fn bounded_patch_text(patch_text: &str) -> Result<&[u8], Error> {
    if patch_text.is_empty() {
        return Err(Error::PatchRejected { detail: EMPTY_PATCH.to_string() });
    }
    if patch_text.len() > MAX_PATCH_BYTES {
        return Err(Error::PatchRejected {
            detail: format!("{OVERSIZED_PATCH} of {MAX_PATCH_BYTES} bytes"),
        });
    }
    Ok(patch_text.as_bytes())
}

fn validated_delta_paths(repo: &Repository, diff: &Diff<'_>) -> Result<Vec<String>, Error> {
    let delta_count = diff.deltas().len();
    if delta_count == 0 {
        return Err(Error::PatchRejected { detail: NO_DELTAS.to_string() });
    }
    if delta_count > MAX_PATCH_DELTAS {
        return Err(Error::PatchRejected {
            detail: format!("{TOO_MANY_DELTAS} of {MAX_PATCH_DELTAS}"),
        });
    }
    let (git_directories, _) =
        canonical_git_directories(repo).map_err(|error| Error::PatchRejected {
            detail: format!(
                "{UNRESOLVABLE_GIT_DIRECTORY} '{}': {}",
                error.path().display(),
                error.source()
            ),
        })?;
    let mut delta_paths = Vec::with_capacity(delta_count);
    for delta in diff.deltas() {
        let old_file = delta.old_file();
        let new_file = delta.new_file();
        let old_path = validated_delta_path(repo, &old_file, &git_directories)?;
        let new_path = validated_delta_path(repo, &new_file, &git_directories)?;
        let target = delta_target_path(old_path, new_path)?;
        reject_unsupported_mode(&target, old_file.mode())?;
        reject_unsupported_mode(&target, new_file.mode())?;
        delta_paths.push(target);
    }
    Ok(delta_paths)
}

fn delta_target_path(old_path: Option<String>, new_path: Option<String>) -> Result<String, Error> {
    new_path
        .or(old_path)
        .ok_or_else(|| Error::PatchRejected { detail: MISSING_DELTA_PATH.to_string() })
}

fn validated_delta_path(
    repo: &Repository,
    file: &DiffFile<'_>,
    git_directories: &[PathBuf],
) -> Result<Option<String>, Error> {
    let Some(bytes) = file.path_bytes() else {
        return Ok(None);
    };
    let path = std::str::from_utf8(bytes).map_err(|err| Error::PatchPathRefused {
        path: String::from_utf8_lossy(bytes).into_owned(),
        detail: format!("{NON_UTF8_PATH}: {err}"),
    })?;
    let target = validated_repo_path(repo, path).map_err(|err| Error::PatchPathRefused {
        path: path.to_string(),
        detail: err.to_string(),
    })?;
    reject_git_directory_component(path)?;
    reject_git_directory_target(path, &target, git_directories)?;
    Ok(Some(path.to_string()))
}

fn reject_git_directory_component(path: &str) -> Result<(), Error> {
    for component in Path::new(path).components() {
        if component.as_os_str().eq_ignore_ascii_case(GIT_DIRECTORY_COMPONENT) {
            return Err(Error::PatchPathRefused {
                path: path.to_string(),
                detail: GIT_DIRECTORY_NAMED.to_string(),
            });
        }
    }
    Ok(())
}

fn reject_git_directory_target(
    path: &str,
    target: &Path,
    git_directories: &[PathBuf],
) -> Result<(), Error> {
    let ancestor = nearest_existing_ancestor(target).map_err(|err| Error::PatchPathRefused {
        path: path.to_string(),
        detail: format!("{UNRESOLVABLE_ANCESTOR}: {err}"),
    })?;
    let canonical_ancestor = ancestor.canonicalize().map_err(|err| Error::PatchPathRefused {
        path: path.to_string(),
        detail: format!("{UNRESOLVABLE_ANCESTOR}: {err}"),
    })?;
    for git_directory in git_directories {
        if canonical_ancestor.starts_with(git_directory) {
            return Err(Error::PatchPathRefused {
                path: path.to_string(),
                detail: GIT_DIRECTORY_TARGET.to_string(),
            });
        }
    }
    Ok(())
}

fn reject_unsupported_mode(path: &str, mode: FileMode) -> Result<(), Error> {
    let detail = match mode {
        FileMode::Unreadable | FileMode::Blob | FileMode::BlobGroupWritable => return Ok(()),
        FileMode::Link => SYMBOLIC_LINK_DELTA,
        FileMode::BlobExecutable => EXECUTABLE_DELTA,
        FileMode::Commit => GITLINK_DELTA,
        FileMode::Tree => DIRECTORY_DELTA,
    };
    Err(Error::PatchPathRefused { path: path.to_string(), detail: detail.to_string() })
}

fn check_applies(repo: &Repository, diff: &Diff<'_>, delta_paths: &[String]) -> Result<(), Error> {
    let mut visited_deltas: usize = 0;
    let outcome = {
        let mut options = ApplyOptions::new();
        options.check(true);
        options.delta_callback(|_delta: Option<DiffDelta<'_>>| {
            visited_deltas += 1;
            true
        });
        repo.apply(diff, ApplyLocation::WorkDir, Some(&mut options))
    };
    let Err(failure) = outcome else {
        return Ok(());
    };
    Err(apply_failure(&failure, &conflicted_delta_paths(visited_deltas, delta_paths)))
}

fn apply_failure(failure: &git2::Error, paths: &[String]) -> Error {
    match failure.code() {
        ErrorCode::ApplyFail | ErrorCode::Conflict => {
            Error::PatchConflict { paths: paths.to_vec() }
        }
        _ => Error::PatchRejected { detail: failure.message().to_string() },
    }
}

fn conflicted_delta_paths(visited_deltas: usize, delta_paths: &[String]) -> Vec<String> {
    let Some(failing_index) = visited_deltas.checked_sub(DELTA_INDEX_OFFSET) else {
        return delta_paths.to_vec();
    };
    let Some(failing_path) = delta_paths.get(failing_index) else {
        return delta_paths.to_vec();
    };
    vec![failing_path.clone()]
}
