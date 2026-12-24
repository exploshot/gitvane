use std::collections::BTreeSet;

use git2::{ErrorCode, Oid, Repository, Tree};
use rustix::fs::{AtFlags, Mode, OFlags, open, renameat, unlinkat};
use shared_errors::{Error, RevertFileRefusal as Refusal};
use shared_types::{DiscardOperation, PatchApplyOutcome};

use crate::checkout_filters::recovery_path;
use crate::conflicts::{
    anchored_conflict_parent, conflict_parent, stage_worktree_content, worktree_blob_content,
};
use crate::diff::resolve_tree;
use crate::discard::{DiscardRequest, Files, capture_around, index_entry};
use crate::external_filter::with_clean_filters;
use crate::git_environment::GitEnvironmentPolicy;
use crate::lfs_pointer::{PointerContent, is_lfs_pointer, resolve_pointer_content};
use crate::repository::{core_symlinks_enabled, git_err, open_repository};
use crate::validation::validated_path;
use crate::working_file::{
    WorkingFileInspection, WorkingImageInspection, inspect_working_blob_at, working_root,
};

const OPERATION: &str = "revert_file";
const FILE_MODE: u32 = 0o100644;
const EXECUTABLE_MODE: u32 = 0o100755;
const LINK_MODE: u32 = 0o120000;
const EXECUTE_BITS: u32 = 0o111;
const MAX_FILE_BYTES: usize = crate::discard::DISCARD_MAX_FILE_BYTES as usize;
const STAGES: [i32; 3] = [1, 2, 3];

type Entry = (Oid, u32);

fn refused(path: &str, reason: Refusal) -> Error {
    Error::RevertFileRefused { path: path.to_owned(), reason }
}

fn git(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn io(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}

fn entry(tree: Option<&Tree<'_>>, path: &str) -> Result<Option<Entry>, Error> {
    let Some(tree) = tree else { return Ok(None) };
    match tree.get_path(&validated_path(path)?) {
        Ok(entry) => Ok(Some((entry.id(), entry.filemode() as u32))),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git(error)),
    }
}

fn check_path(repo: &Repository, path: &str) -> Result<std::path::PathBuf, Error> {
    recovery_path(repo, path).map_err(|_| refused(path, Refusal::UnsafePath))
}

fn check_index(repo: &Repository, paths: &[&str]) -> Result<(), Error> {
    let head = match repo.head() {
        Ok(head) => Some(head.peel_to_tree().map_err(git)?),
        Err(error) if error.code() == ErrorCode::UnbornBranch => None,
        Err(error) => return Err(git(error)),
    };
    let mut index = repo.index().map_err(git)?;
    index.read(true).map_err(git)?;
    for path in paths {
        let relative = validated_path(path)?;
        let staged = index.get_path(&relative, 0);
        if STAGES.iter().any(|stage| index.get_path(&relative, *stage).is_some())
            || staged.as_ref().is_some_and(crate::commit::is_intent_to_add)
            || staged.map(|entry| (entry.id, entry.mode)) != entry(head.as_ref(), path)?
        {
            return Err(refused(path, Refusal::StagedChanges));
        }
    }
    Ok(())
}

fn inspect(repo: &Repository, path: &str) -> Result<WorkingFileInspection, Error> {
    match inspect_working_blob_at(&working_root(repo)?, path, MAX_FILE_BYTES)? {
        WorkingImageInspection::Ready(inspection) => Ok(inspection),
        WorkingImageInspection::TooLarge { .. } => Err(refused(path, Refusal::TooLarge)),
        WorkingImageInspection::Unavailable(_) => Err(refused(path, Refusal::LocalChanges)),
    }
}

fn check_worktree(repo: &Repository, path: &str, expected: Option<Entry>) -> Result<(), Error> {
    let target = check_path(repo, path)?;
    let metadata = match std::fs::symlink_metadata(&target) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(io(error)),
    };
    let Some((oid, mode)) = expected else {
        return match metadata {
            None => Ok(()),
            Some(_) => Err(refused(path, Refusal::Occupied)),
        };
    };
    let metadata = metadata.ok_or_else(|| refused(path, Refusal::LocalChanges))?;
    let matches = if mode == LINK_MODE {
        if metadata.is_symlink() {
            let content = std::fs::read_link(&target).map_err(io)?;
            let blob = repo.find_blob(oid).map_err(git)?;
            content.as_os_str().as_encoded_bytes() == blob.content()
        } else if metadata.is_file() && !core_symlinks_enabled(repo, OPERATION, OPERATION)? {
            let blob = repo.find_blob(oid).map_err(git)?;
            inspect(repo, path)?.bytes == blob.content()
        } else {
            false
        }
    } else if metadata.is_file() {
        let inspection = inspect(repo, path)?;
        let executable = inspection.mode & EXECUTE_BITS != 0;
        let filtered = with_clean_filters(repo, GitEnvironmentPolicy::ScrubInherited, || {
            repo.filter_to_odb(&validated_path(path)?, &inspection.bytes).map_err(git)
        })?;
        let current = inspect(repo, path)?;
        executable == (mode == EXECUTABLE_MODE)
            && filtered == repo.find_blob(oid).map_err(git)?.content()
            && current.bytes == inspection.bytes
            && current.mode == inspection.mode
    } else {
        false
    };
    if !matches {
        return Err(refused(path, Refusal::LocalChanges));
    }
    Ok(())
}

pub fn revert_file(
    repo_path: &str,
    old_sha: Option<&str>,
    new_sha: &str,
    path: &str,
    old_path: Option<&str>,
) -> Result<PatchApplyOutcome, Error> {
    let repo = open_repository(repo_path)?;
    let previous = match old_path {
        Some(previous) => previous,
        None => path,
    };
    check_path(&repo, path)?;
    check_path(&repo, previous)?;
    let old_tree = old_sha.map(|sha| resolve_tree(&repo, sha)).transpose()?;
    let new_tree = resolve_tree(&repo, new_sha)?;
    let old = entry(old_tree.as_ref(), previous)?;
    let new = entry(Some(&new_tree), path)?;
    for (_, mode) in [old, new].into_iter().flatten() {
        if ![FILE_MODE, EXECUTABLE_MODE, LINK_MODE].contains(&mode) {
            return Err(refused(path, Refusal::UnsupportedMode));
        }
    }
    if old == new && previous == path || old.is_none() && new.is_none() {
        return Err(refused(path, Refusal::Unchanged));
    }
    if previous != path
        && (old.is_none()
            || new.is_none()
            || entry(Some(&new_tree), previous)?.is_some()
            || entry(old_tree.as_ref(), path)?.is_some())
    {
        return Err(refused(path, Refusal::Occupied));
    }
    let paths = if previous == path { vec![path] } else { vec![path, previous] };
    let preflight = || -> Result<(), Error> {
        check_index(&repo, &paths)?;
        check_worktree(&repo, path, new)?;
        if previous != path {
            check_worktree(&repo, previous, None)?;
        }
        Ok(())
    };
    preflight()?;
    let prepared = match old {
        Some((oid, mode)) => {
            let blob = repo.find_blob(oid).map_err(git)?;
            if blob.size() > MAX_FILE_BYTES {
                return Err(refused(path, Refusal::TooLarge));
            }
            let bytes = if mode == LINK_MODE {
                blob.content().to_vec()
            } else {
                match resolve_pointer_content(&repo, blob.content(), MAX_FILE_BYTES)? {
                    PointerContent::Found { bytes } => bytes,
                    PointerContent::NotAPointer if !is_lfs_pointer(blob.content()) => {
                        worktree_blob_content(
                            &repo,
                            previous,
                            &index_entry(previous.as_bytes().to_vec(), oid, mode),
                            blob.content(),
                        )?
                    }
                    _ => return Err(refused(path, Refusal::LfsDownloadRequired)),
                }
            };
            Some((mode, bytes))
        }
        None => None,
    };
    let previous_relative = validated_path(previous)?;
    let workdir_paths = paths
        .iter()
        .map(|path| validated_path(path).map(|path| path.as_os_str().as_encoded_bytes().to_vec()))
        .collect::<Result<BTreeSet<_>, Error>>()?;
    let directory = tempfile::tempdir_in(repo.path()).map_err(io)?;
    let root = open(
        directory.path(),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW,
        Mode::empty(),
    )
    .map_err(|error| io(error.into()))?;
    let mut after = Files::new();
    if let Some((mode, bytes)) = &prepared {
        stage_worktree_content(&repo, &root, previous, *mode, bytes)?;
        after.insert(
            previous_relative.as_os_str().as_encoded_bytes().to_vec(),
            (repo.blob(bytes).map_err(git)?, *mode),
        );
    }
    capture_around(
        &repo,
        DiscardRequest {
            operation: DiscardOperation::Paths,
            workdir_paths,
            staged_paths: BTreeSet::new(),
            after,
            environment: GitEnvironmentPolicy::ScrubInherited,
            confirm_without_backup: false,
            confirmed_unsaved_paths: Vec::new(),
        },
        || {
            preflight()?;
            if prepared.is_some() {
                let (source, name) = anchored_conflict_parent(
                    directory.path(),
                    &previous_relative,
                    previous,
                    false,
                )?
                .ok_or_else(|| refused(previous, Refusal::UnsafePath))?;
                let workdir =
                    repo.workdir().ok_or_else(|| refused(previous, Refusal::UnsafePath))?;
                let (destination, target) =
                    anchored_conflict_parent(workdir, &previous_relative, previous, true)?
                        .ok_or_else(|| refused(previous, Refusal::UnsafePath))?;
                if new.is_none() || previous != path {
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    rustix::fs::renameat_with(
                        &source,
                        &name,
                        &destination,
                        &target,
                        rustix::fs::RenameFlags::NOREPLACE,
                    )
                    .map_err(|error| match error {
                        rustix::io::Errno::EXIST => refused(previous, Refusal::Occupied),
                        error => io(error.into()),
                    })?;
                    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
                    return Err(refused(previous, Refusal::UnsafePath));
                } else {
                    renameat(&source, &name, &destination, &target)
                        .map_err(|error| io(error.into()))?;
                }
            }
            if new.is_some() && (old.is_none() || previous != path) {
                let (parent, name) = conflict_parent(&repo, path, None)?
                    .ok_or_else(|| refused(path, Refusal::LocalChanges))?;
                unlinkat(&parent, &name, AtFlags::empty()).map_err(|error| io(error.into()))?;
            }
            Ok(())
        },
    )?;
    Ok(PatchApplyOutcome {
        applied_paths: paths.into_iter().map(str::to_owned).collect(),
        conflicted_paths: Vec::new(),
        skipped_paths: Vec::new(),
    })
}
