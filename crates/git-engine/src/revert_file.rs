use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use git2::{AttrCheckFlags, AttrValue, ErrorCode, Oid, Repository, Tree};
use rustix::fs::{AtFlags, Mode, OFlags, open, renameat, unlinkat};
use shared_errors::{Error, RevertFileRefusal as Refusal};
use shared_types::{DiscardCaptureOutcome, DiscardOperation};

use crate::agent_worktrees::active_checkout_filter;
use crate::checkout_filters::recovery_path;
use crate::conflicts::{
    anchored_conflict_parent, conflict_parent, stage_worktree_content, worktree_blob_content,
};
use crate::diff::resolve_tree;
use crate::discard::{
    DiscardRequest, Files, GITLINK_MODE, capture_around, holds_repository, index_entry,
};
use crate::external_filter::{FilterUse, with_clean_filters, with_filters};
use crate::git_environment::GitEnvironmentPolicy;
use crate::lfs_pointer::{PointerContent, is_lfs_pointer, resolve_pointer_content};
use crate::repository::{core_symlinks_enabled, enabled_by_default, git_err, open_repository};
use crate::validation::validated_path;
use crate::working_file::{
    WorkingFileInspection, WorkingImageInspection, inspect_working_blob_at, working_root,
};

const OPERATION: &str = "revert_file";
const FILE_MODE: u32 = 0o100644;
const EXECUTABLE_MODE: u32 = 0o100755;
const LINK_MODE: u32 = 0o120000;
const EXECUTE_BITS: u32 = 0o111;
pub const MAX_REVERT_FILE_BYTES: usize = crate::discard::DISCARD_MAX_FILE_BYTES as usize;
const STAGES: [i32; 3] = [1, 2, 3];
const CORE_FILE_MODE_KEY: &str = "core.filemode";
const LFS_FILTER_DRIVER: &str = "lfs";
const ENCODING_ATTRIBUTE: &str = "working-tree-encoding";
const STAGING_PREFIX: &str = ".gitvane-revert-";
const STAGING_IGNORE_FILE: &str = ".gitignore";
const STAGING_IGNORE_ALL: &[u8] = b"*\n";
const STAGED_NAME: &str = "content";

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

fn entry(tree: Option<&Tree<'_>>, path: &Path) -> Result<Option<Entry>, Error> {
    let Some(tree) = tree else { return Ok(None) };
    match tree.get_path(path) {
        Ok(entry) => Ok(Some((entry.id(), entry.filemode() as u32))),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git(error)),
    }
}

fn check_path(repo: &Repository, path: &str) -> Result<PathBuf, Error> {
    recovery_path(repo, path).map_err(|_| refused(path, Refusal::UnsafePath))
}

fn check_filters(repo: &Repository, path: &str) -> Result<(), Error> {
    let relative = validated_path(path)?;
    let config = repo.config().map_err(git)?;
    for flags in [AttrCheckFlags::INDEX_THEN_FILE, AttrCheckFlags::FILE_THEN_INDEX] {
        let driver = active_checkout_filter(repo, &config, &relative, flags)?;
        let encoding = repo.get_attr_bytes(&relative, ENCODING_ATTRIBUTE, flags).map_err(git)?;
        if driver.is_some_and(|driver| driver != LFS_FILTER_DRIVER)
            || !matches!(AttrValue::from_bytes(encoding), AttrValue::Unspecified | AttrValue::False)
        {
            return Err(refused(path, Refusal::UnsupportedFilter));
        }
    }
    Ok(())
}

fn check_index(repo: &Repository, paths: &[&str]) -> Result<(), Error> {
    let head = match repo.head() {
        Ok(head) => Some(head.peel_to_tree().map_err(git)?),
        Err(error) if error.code() == ErrorCode::UnbornBranch => None,
        Err(error) => return Err(git(error)),
    };
    let root = working_root(repo)?;
    let mut index = repo.index().map_err(git)?;
    index.read(true).map_err(git)?;
    for path in paths {
        let relative = validated_path(path)?;
        for parent in relative.ancestors().skip(1).filter(|parent| *parent != Path::new("")) {
            if index.get_path(parent, 0).is_some_and(|entry| entry.mode == GITLINK_MODE)
                || entry(head.as_ref(), parent)?.is_some_and(|(_, mode)| mode == GITLINK_MODE)
                || holds_repository(&root.join(parent))?
            {
                return Err(refused(path, Refusal::InsideRepository));
            }
        }
        let staged = index.get_path(&relative, 0);
        if STAGES.iter().any(|stage| index.get_path(&relative, *stage).is_some())
            || staged.as_ref().is_some_and(crate::commit::is_intent_to_add)
            || staged.map(|entry| (entry.id, entry.mode)) != entry(head.as_ref(), &relative)?
        {
            return Err(refused(path, Refusal::StagedChanges));
        }
    }
    Ok(())
}

fn inspect(repo: &Repository, path: &str) -> Result<WorkingFileInspection, Error> {
    match inspect_working_blob_at(&working_root(repo)?, path, MAX_REVERT_FILE_BYTES)? {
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
        let config = repo.config().map_err(git)?;
        let same_mode = executable == (mode == EXECUTABLE_MODE)
            || !enabled_by_default(&config, CORE_FILE_MODE_KEY, OPERATION)?;
        let filtered = with_clean_filters(repo, GitEnvironmentPolicy::ScrubInherited, || {
            repo.filter_to_odb(&validated_path(path)?, &inspection.bytes).map_err(git)
        })?;
        let current = inspect(repo, path)?;
        same_mode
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
    previous: &str,
) -> Result<DiscardCaptureOutcome, Error> {
    let repo = open_repository(repo_path)?;
    check_path(&repo, path)?;
    check_path(&repo, previous)?;
    let old_tree = old_sha.map(|sha| resolve_tree(&repo, sha)).transpose()?;
    let new_tree = resolve_tree(&repo, new_sha)?;
    let relative = validated_path(path)?;
    let previous_relative = validated_path(previous)?;
    let old = entry(old_tree.as_ref(), &previous_relative)?;
    let new = entry(Some(&new_tree), &relative)?;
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
            || entry(Some(&new_tree), &previous_relative)?.is_some()
            || entry(old_tree.as_ref(), &relative)?.is_some())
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
    if old.is_some_and(|(_, mode)| mode != LINK_MODE)
        && crate::agent_worktrees::is_managed_filter_worktree(&repo)?
    {
        for path in &paths {
            check_filters(&repo, path)?;
        }
    }
    preflight()?;
    let prepared = match old {
        Some((oid, mode)) => {
            let blob = repo.find_blob(oid).map_err(git)?;
            if blob.size() > MAX_REVERT_FILE_BYTES {
                return Err(refused(path, Refusal::TooLarge));
            }
            let bytes = if mode == LINK_MODE {
                blob.content().to_vec()
            } else {
                match resolve_pointer_content(&repo, blob.content(), MAX_REVERT_FILE_BYTES)? {
                    PointerContent::Found { bytes } => bytes,
                    PointerContent::NotAPointer if !is_lfs_pointer(blob.content()) => {
                        let entry = index_entry(previous.as_bytes().to_vec(), oid, mode);
                        with_filters(
                            &repo,
                            GitEnvironmentPolicy::ScrubInherited,
                            FilterUse::Checkout,
                            &|| Ok(()),
                            || worktree_blob_content(&repo, previous, &entry, blob.content()),
                        )?
                    }
                    PointerContent::NotOnComputer { .. } => {
                        return Err(refused(path, Refusal::LfsDownloadRequired));
                    }
                    PointerContent::TooLarge { .. } => {
                        return Err(refused(path, Refusal::TooLarge));
                    }
                    PointerContent::Damaged { .. } | PointerContent::NotAPointer => {
                        return Err(refused(path, Refusal::LfsDamaged));
                    }
                }
            };
            Some((mode, bytes))
        }
        None => None,
    };
    let workdir_paths = paths
        .iter()
        .map(|path| validated_path(path).map(|path| path.as_os_str().as_encoded_bytes().to_vec()))
        .collect::<Result<BTreeSet<_>, Error>>()?;
    let workdir = working_root(&repo)?;
    let directory =
        tempfile::Builder::new().prefix(STAGING_PREFIX).tempdir_in(&workdir).map_err(io)?;
    let root = open(
        directory.path(),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|error| io(error.into()))?;
    stage_worktree_content(&repo, &root, STAGING_IGNORE_FILE, FILE_MODE, STAGING_IGNORE_ALL)?;
    let mut after = Files::new();
    if let Some((mode, bytes)) = &prepared {
        stage_worktree_content(&repo, &root, STAGED_NAME, *mode, bytes)?;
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
                let (destination, target) =
                    anchored_conflict_parent(&workdir, &previous_relative, previous, true)?
                        .ok_or_else(|| refused(previous, Refusal::UnsafePath))?;
                if new.is_none() || previous != path {
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    rustix::fs::renameat_with(
                        &root,
                        STAGED_NAME,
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
                    renameat(&root, STAGED_NAME, &destination, &target)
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
    )
    .map(|((), outcome)| outcome)
}
