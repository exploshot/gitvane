use super::*;
use crate::external_filter::filtered_statuses;
use text_sources::copy;

enum LocalChanges<'a> {
    Backup(Option<&'a [String]>),
    Drop,
}

pub(crate) fn remove_worktree(
    repo_path: &str,
    worktree_path: &str,
    force: u8,
) -> Result<WorktreeState, Error> {
    let RemovedWorktree { state, lease, staged, .. } = remove_worktree_internal(
        repo_path,
        worktree_path,
        force,
        false,
        None,
        None,
        LocalChanges::Drop,
    )?;
    drop(lease);
    finish_staged_worktree_removal(Ok(state), staged)
}

pub fn stage_worktree_removal(
    repo_path: &str,
    worktree_path: &str,
    force: u8,
    confirmation: Option<&[String]>,
    staged: &mut Option<StagedWorktreeRemoval>,
) -> Result<WorktreeState, Error> {
    let changes = LocalChanges::Backup(confirmation);
    remove_worktree_internal(repo_path, worktree_path, force, false, None, None, changes).map(
        |removed| {
            *staged = removed.staged;
            removed.state
        },
    )
}

pub fn require_removable_registration(repo_path: &str, folder: &str) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let path = Path::new(folder);
    let linked = removal_file_type(&path.join(GITLINK_FILE))?.is_some();
    let found = require_linked_worktree(&repo, path, REMOVE_OPERATION, MAIN_WORKTREE_NOT_REMOVABLE)
        .map_err(|error| not_a_working_tree_if_unmatched(error, folder));
    let worktree = match found {
        Ok(worktree) => worktree,
        Err(Error::WorktreeNotAWorkingTree { .. }) if !linked => return Ok(()),
        Err(error) => return Err(error),
    };
    let locked = worktree.is_locked().map_err(|error| git_err(REMOVE_OPERATION, error))?;
    if !matches!(locked, WorktreeLockStatus::Unlocked) {
        return Err(Error::WorktreeRemoveLocked { worktree_path: folder.to_owned() });
    }
    let name =
        worktree.name().map_err(|error| git_err(REMOVE_OPERATION, error))?.ok_or_else(|| {
            invalid_worktree(REMOVE_OPERATION, copy::MISSING_WORKTREE_NAME_GIT_ENGINE)
        })?;
    let admin = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
    if linked && !worktree_links_match(&admin, path)? {
        return Err(invalid_worktree(REMOVE_OPERATION, INVALID_WORKTREE_GITLINK));
    }
    if admin_modules_present(&admin)? {
        return Err(worktree_err(REMOVE_OPERATION, NESTED_REPOSITORY_BLOCKER));
    }
    Ok(())
}

pub struct StagedPaths {
    pub only_staged: Vec<String>,
    pub added: Vec<String>,
}

pub fn staged_worktree_paths(folder: &str, keeps_conflicts: bool) -> Result<StagedPaths, Error> {
    let repo = open_repository(folder)?;
    let index = repo.index().map_err(|error| git_err(REMOVE_OPERATION, error))?;
    let mut options = StatusOptions::new();
    options.include_untracked(false).update_index(false);
    let staged = GitStatus::INDEX_NEW | GitStatus::INDEX_MODIFIED | GitStatus::INDEX_TYPECHANGE;
    let edited = GitStatus::WT_MODIFIED | GitStatus::WT_DELETED | GitStatus::WT_TYPECHANGE;
    let mut paths = StagedPaths { only_staged: Vec::new(), added: Vec::new() };
    for entry in filtered_statuses(&repo, REMOVE_OPERATION, &mut options)?.iter() {
        let status = entry.status();
        let path = entry.path().map_err(|error| git_err(REMOVE_OPERATION, error))?;
        let intended = index
            .get_path(Path::new(path), 0)
            .is_some_and(|entry| crate::commit::is_intent_to_add(&entry));
        let only_staged = if status.is_conflicted() {
            !keeps_conflicts
        } else {
            status.intersects(staged) && status.intersects(edited) && !intended
        };
        if only_staged {
            paths.only_staged.push(path.to_owned());
        } else if status.intersects(GitStatus::INDEX_NEW) && !intended {
            paths.added.push(path.to_owned());
        }
    }
    Ok(paths)
}

pub(crate) fn remove_named_worktree(
    repo_path: &str,
    worktree_path: &str,
    name: &str,
    force: u8,
) -> Result<WorktreeState, Error> {
    let changes = LocalChanges::Backup(None);
    let RemovedWorktree { state, lease, staged, .. } = remove_worktree_internal(
        repo_path,
        worktree_path,
        force,
        false,
        Some(name),
        None,
        changes,
    )?;
    drop(lease);
    finish_staged_worktree_removal(Ok(state), staged)
}

const BISECT_DIRTY_CHECK_OPERATION: &str = "bisect_worktree_dirty_counts";

pub(crate) fn worktree_dirty_counts(
    repo_path: &str,
    worktree_path: &str,
) -> Result<(usize, usize), Error> {
    let repo = open_repository(repo_path)?;
    let target = resolve_worktree_path(&repo, worktree_path, BISECT_DIRTY_CHECK_OPERATION)?;
    let linked = open_admitted_linked_worktree(&target, BISECT_DIRTY_CHECK_OPERATION)?;
    let (_, modified, untracked) = worktree_removal_status(&linked, &target, None)?;
    Ok((modified, untracked))
}

pub fn remove_worktree_registration(
    repo_path: &str,
    worktree_path: &str,
) -> Result<WorktreeState, Error> {
    let changes = LocalChanges::Backup(None);
    remove_worktree_internal(repo_path, worktree_path, 0, true, None, None, changes)
        .map(|removed| removed.state)
}

pub(crate) fn removal_file_type(path: &Path) -> Result<Option<std::fs::FileType>, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata.file_type())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(worktree_err(REMOVE_OPERATION, &error.to_string())),
    }
}

pub(crate) fn nested_repository_at(path: &Path) -> Result<bool, Error> {
    if !removal_file_type(path)?.is_some_and(|file_type| file_type.is_dir()) {
        return Ok(false);
    }
    if removal_file_type(&path.join(GITLINK_FILE))?.is_some() {
        return Ok(true);
    }
    let head = removal_file_type(&path.join(HEAD_FILE))?.is_some_and(|kind| kind.is_file());
    let objects =
        removal_file_type(&path.join(OBJECTS_DIRECTORY))?.is_some_and(|kind| kind.is_dir());
    let refs = removal_file_type(&path.join(REFS_DIRECTORY))?.is_some_and(|kind| kind.is_dir());
    Ok(head && objects && refs)
}

pub(crate) fn unignored_nested_repository(
    repo: &Repository,
    checkout: &Path,
    absorbed: &HashSet<PathBuf>,
) -> Result<Option<PathBuf>, Error> {
    let mut directories = vec![PathBuf::new()];
    while let Some(relative) = directories.pop() {
        let entries = std::fs::read_dir(checkout.join(&relative)).map_err(remove_error)?;
        for entry in entries {
            let entry = entry.map_err(remove_error)?;
            if !entry.file_type().map_err(remove_error)?.is_dir() {
                continue;
            }
            let child = relative.join(entry.file_name());
            if absorbed.contains(&child) {
                continue;
            }
            if repo
                .status_should_ignore(&child)
                .map_err(|error| git_err(REMOVE_OPERATION, error))?
            {
                continue;
            }
            if nested_repository_at(&checkout.join(&child))? {
                return Ok(Some(child));
            }
            directories.push(child);
        }
    }
    Ok(None)
}

#[cfg(unix)]
fn worktree_removal_path(bytes: &[u8]) -> Result<&Path, Error> {
    Ok(Path::new(std::ffi::OsStr::from_bytes(bytes)))
}

#[cfg(not(unix))]
fn worktree_removal_path(bytes: &[u8]) -> Result<&Path, Error> {
    Ok(Path::new(std::str::from_utf8(bytes).map_err(remove_error)?))
}

pub(crate) fn worktree_removal_status(
    repo: &Repository,
    checkout: &Path,
    scanned: Option<&[StatusEntry]>,
) -> Result<(Option<NestedBlock>, usize, usize), Error> {
    let read;
    let entries = match scanned {
        Some(entries) => entries,
        None => {
            read = crate::status::worktree_status_entries(repo)?;
            read.as_slice()
        }
    };
    let mut nested = None;
    let mut tags = None;
    let mut modified = 0;
    let mut untracked = 0;
    for entry in entries {
        if matches!(entry.worktree_status, WorkingTreeStatus::Untracked) {
            untracked += 1;
            let path = crate::path_identity::decode(&entry.path)?;
            let relative = worktree_removal_path(&path)?;
            if !relative.components().all(|component| matches!(component, Component::Normal(_))) {
                return Err(invalid_worktree(REMOVE_OPERATION, WORKTREE_PATH_TRAVERSAL));
            }
            if nested_repository_at(&checkout.join(relative))? {
                nested.get_or_insert_with(|| NestedBlock {
                    path: relative.to_path_buf(),
                    reason: NestedReason::UntrackedRepository,
                });
            }
        } else {
            modified += 1;
        }
    }
    let index = repo.index().map_err(|error| git_err(REMOVE_OPERATION, error))?;
    let mut absorbed_paths = HashSet::new();
    let mut absorbed_gitdirs = BTreeSet::new();
    for entry in index.iter() {
        let relative = worktree_removal_path(&entry.path)?;
        if !relative.components().all(|component| matches!(component, Component::Normal(_))) {
            return Err(invalid_worktree(REMOVE_OPERATION, WORKTREE_PATH_TRAVERSAL));
        }
        if entry.mode != GITLINK_MODE {
            continue;
        }
        match classify_submodule(repo.path(), checkout, relative, entry.id)? {
            SubmoduleCheckout::Uninitialised => {}
            SubmoduleCheckout::Absorbed { gitdir, tags: held } => {
                if let Some(reason) = held {
                    tags.get_or_insert(NestedBlock { path: relative.to_path_buf(), reason });
                }
                if !absorbed_gitdirs.insert(gitdir) {
                    nested.get_or_insert_with(|| NestedBlock {
                        path: relative.to_path_buf(),
                        reason: NestedReason::DuplicateGitdir,
                    });
                }
                absorbed_paths.insert(relative.to_path_buf());
            }
            SubmoduleCheckout::Blocked(reason) => {
                nested.get_or_insert(NestedBlock { path: relative.to_path_buf(), reason });
            }
        }
    }
    if let Some(reason) = unaccounted_modules(repo.path(), checkout, &absorbed_gitdirs)? {
        let tags_only = matches!(reason, NestedReason::TagsOnly { .. });
        let held = if tags_only { &mut tags } else { &mut nested };
        held.get_or_insert(NestedBlock { path: repo.path().join(MODULES_DIRECTORY), reason });
    }
    if nested.is_none()
        && let Some(path) = unignored_nested_repository(repo, checkout, &absorbed_paths)?
    {
        nested = Some(NestedBlock { path, reason: NestedReason::UnignoredRepository });
    }
    Ok((nested.or(tags), modified, untracked))
}

pub(crate) fn finish_staged_worktree_removal<T>(
    removed: Result<T, Error>,
    staged: Option<StagedWorktreeRemoval>,
) -> Result<T, Error> {
    let deleted = staged.map_or(Ok(()), StagedWorktreeRemoval::delete);
    settle_staged_worktree_removal(removed, deleted)
}

pub fn settle_staged_worktree_removal<T>(
    removed: Result<T, Error>,
    deleted: Result<(), Error>,
) -> Result<T, Error> {
    match (removed, deleted) {
        (Err(primary), Err(error)) => {
            tracing::warn!(%error, "staged worktree files were not deleted");
            Err(primary)
        }
        (Err(primary), Ok(())) => Err(primary),
        (Ok(value), deleted) => deleted.map(|()| value),
    }
}

pub(super) fn staged_removal_in_progress(staging: &Path) -> Result<bool, Error> {
    if !matches!(observe_removal_directory(staging)?, RemovalObservation::Directory(_)) {
        return Ok(false);
    }
    let Some(directory) = present(std::fs::File::open(staging))? else {
        return Ok(false);
    };
    match directory.try_lock() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(error)) => Err(prune_error(error)),
    }
}

pub(crate) fn registered_worktree_below(
    repo: &Repository,
    checkout: &Path,
) -> Result<Option<PathBuf>, Error> {
    let Some(root) = canonicalize_or_missing(checkout, REMOVE_OPERATION)? else {
        return Ok(None);
    };
    for record in collect_worktree_records(repo, false)? {
        let held = PathBuf::from(record.path);
        let found = match held.canonicalize() {
            Ok(found) => found,
            Err(error) if is_absent(&error) => continue,
            Err(_) => held,
        };
        if found != root && found.starts_with(&root) {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

pub(crate) fn refuse_nested_worktree(repo: &Repository, checkout: &Path) -> Result<(), Error> {
    match registered_worktree_below(repo, checkout)? {
        Some(nested) => Err(Error::WorktreeRemoveNested {
            worktree_path: path_as_string(checkout, REMOVE_OPERATION)?,
            nested_path: path_as_string(&nested, REMOVE_OPERATION)?,
        }),
        None => Ok(()),
    }
}

fn remove_worktree_internal(
    repo_path: &str,
    worktree_path: &str,
    force: u8,
    registration_only: bool,
    known_name: Option<&str>,
    _branch_to_delete: Option<&str>,
    changes: LocalChanges<'_>,
) -> Result<RemovedWorktree, Error> {
    let repo = open_repository(repo_path)?;
    let lease = crate::checkout_reservations::lock(repo_path)?;
    #[cfg(unix)]
    let mut recovery = crate::merge_cleanup::replay_merge_cleanup_quarantines(&repo)?;
    let worktree = match known_name {
        Some(name) => {
            let worktree =
                repo.find_worktree(name).map_err(|error| git_err(FIND_OPERATION, error))?;
            let target_path = PathBuf::from(worktree_path);
            if worktree.path() != target_path.as_path() {
                return Err(invalid_worktree(REMOVE_OPERATION, NO_MATCHING_WORKTREE));
            }
            worktree
        }
        None => {
            let target_path = resolve_worktree_path(&repo, worktree_path, REMOVE_OPERATION)
                .map_err(|err| not_a_working_tree_if_unmatched(err, worktree_path))?;
            require_linked_worktree(
                &repo,
                &target_path,
                REMOVE_OPERATION,
                MAIN_WORKTREE_NOT_REMOVABLE,
            )
            .map_err(|err| not_a_working_tree_if_unmatched(err, worktree_path))?
        }
    };
    let record = worktree_record(&repo, &worktree)?;
    #[cfg(unix)]
    {
        if let Some(branch) = _branch_to_delete {
            recovery.check_target(&repo, Some(worktree.path()), Some(branch))?;
        }
        recovery.check_target(&repo, Some(worktree.path()), record.branch_name.as_deref())?;
    }
    if registration_only
        && record.unavailable_reason != Some(WorktreeUnavailableReason::PermissionDenied)
    {
        return Err(invalid_worktree(REMOVE_OPERATION, WORKTREE_REGISTRATION_CHANGED));
    }
    let checkout = worktree.path();
    let checkout_exists = if registration_only {
        false
    } else {
        match std::fs::symlink_metadata(checkout) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(Error::WorktreeRemoveSymlink {
                    worktree_path: path_as_string(checkout, REMOVE_OPERATION)?,
                });
            }
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(worktree_err(REMOVE_OPERATION, &error.to_string())),
        }
    };
    let name = worktree.name().map_err(|err| git_err(REMOVE_OPERATION, err))?.ok_or_else(|| {
        invalid_worktree(REMOVE_OPERATION, copy::MISSING_WORKTREE_NAME_GIT_ENGINE)
    })?;
    let admin = repo.commondir().join(WORKTREE_ADMIN_DIR).join(name);
    if checkout_exists {
        let gitlink = checkout.join(GITLINK_FILE);
        let metadata = match std::fs::symlink_metadata(&gitlink) {
            Ok(metadata) => metadata,
            Err(error) if is_absent(&error) => {
                return Err(invalid_worktree(REMOVE_OPERATION, INVALID_WORKTREE_GITLINK));
            }
            Err(error) => return Err(worktree_err(REMOVE_OPERATION, &error.to_string())),
        };
        if !metadata.is_file() || !worktree_links_match(&admin, checkout)? {
            return Err(invalid_worktree(REMOVE_OPERATION, INVALID_WORKTREE_GITLINK));
        }
        refuse_nested_worktree(&repo, checkout)?;
    }
    let depth_capped = checkout_exists
        && crate::staged_directory_removal::path_at_staged_depth_cap(checkout)
            .map_err(remove_error)?
            .is_some();
    let status_checked = checkout_exists && !depth_capped && force < FORCE_OVERRIDE_DIRTY;
    let tags_confirmed = matches!(changes, LocalChanges::Backup(Some(_)));
    let mut scanned = false;
    let state = if depth_capped {
        let is_current = match repo.workdir() {
            Some(current_path) => paths_match(checkout, current_path)?,
            None => false,
        };
        unavailable_state(Worktree { is_current, ..record.clone() })
    } else if status_checked {
        removal_state(&repo, &worktree, &mut scanned)?
    } else {
        worktree_state(&repo, &worktree)?
    };
    #[cfg(unix)]
    let state = WorktreeState { cleanup_recovery: std::mem::take(&mut recovery.outcomes), ..state };
    if registration_only
        && state.worktree.unavailable_reason != Some(WorktreeUnavailableReason::PermissionDenied)
    {
        return Err(invalid_worktree(REMOVE_OPERATION, WORKTREE_REGISTRATION_CHANGED));
    }
    if state.worktree.is_current {
        return Err(invalid_worktree(REMOVE_OPERATION, CURRENT_WORKTREE_NOT_REMOVABLE));
    }

    if state.worktree.locked && force < FORCE_OVERRIDE_LOCKED {
        return Err(Error::WorktreeRemoveLocked { worktree_path: worktree_path.to_string() });
    }

    if force < FORCE_OVERRIDE_DIRTY && !status_checked && admin_modules_present(&admin)? {
        return Err(worktree_err(REMOVE_OPERATION, NESTED_REPOSITORY_BLOCKER));
    }

    if status_checked {
        let linked = open_admitted_linked_worktree(checkout, REMOVE_OPERATION)?;
        let (nested, modified, untracked) = worktree_removal_status(
            &linked,
            checkout,
            scanned.then_some(state.status.entries.as_slice()),
        )?;
        let (tags, nested): (Option<NestedBlock>, Option<NestedBlock>) = match nested {
            Some(block) if matches!(block.reason, NestedReason::TagsOnly { .. }) => {
                (Some(block), None)
            }
            other => (None, other),
        };
        if let Some(block) = nested {
            return Err(worktree_err(
                REMOVE_OPERATION,
                &format!("{NESTED_REPOSITORY_BLOCKER}: {}: {block}", checkout.display()),
            ));
        }
        if modified + untracked > 0 {
            return Err(Error::WorktreeRemoveDirtyCounts {
                worktree_path: worktree_path.to_string(),
                modified,
                untracked,
            });
        }
        if let Some(block) = tags
            && !tags_confirmed
        {
            return Err(tags_confirmation_required(&block.path, &block.reason));
        }
    }

    if registration_only {
        match std::fs::read_dir(checkout) {
            Ok(_) => return Err(invalid_worktree(REMOVE_OPERATION, WORKTREE_REGISTRATION_CHANGED)),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::PermissionDenied
                        | std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::NotADirectory
                ) => {}
            Err(error) => return Err(worktree_err(REMOVE_OPERATION, &error.to_string())),
        }
    }

    if !checkout_exists {
        let staged_admin =
            repo.commondir().join(removal_random_name(REMOVAL_ADMIN_STAGING_PREFIX)?);
        let record = AdminRemovalRecord {
            version: REMOVAL_RECORD_VERSION,
            checkout: checkout.to_path_buf(),
            admin: admin.clone(),
            staged_admin: staged_admin.clone(),
            admin_identity: removal_identity(&admin, REMOVE_OPERATION)?,
            registration_only,
        };
        let name = staged_admin
            .file_name()
            .ok_or_else(|| invalid_worktree(REMOVE_OPERATION, INVALID_REMOVAL_STAGING_DIRECTORY))?;
        let record_path = write_removal_record(&repo, name, &record, MAX_REMOVAL_RECORD_BYTES)?;
        if let Err(error) = std::fs::rename(&admin, &staged_admin) {
            remove_removal_record(&record_path, REMOVE_OPERATION)?;
            return Err(worktree_err(REMOVE_OPERATION, &error.to_string()));
        }
        if force < FORCE_OVERRIDE_DIRTY
            && let Err(error) = refuse_staged_admin_modules(&admin, &staged_admin)
        {
            if !matches!(&error, Error::WorktreeRollbackFailed { .. }) {
                remove_removal_record(&record_path, REMOVE_OPERATION)?;
            }
            return Err(error);
        }
        remove_staged_directory(&staged_admin).map_err(|error| {
            Error::WorktreeStagedDeletionFailed {
                staging_path: staged_admin.clone(),
                detail: format!("{}: {error}", staged_admin.display()),
                cause: StagedDeletionCause::Other,
            }
        })?;
        remove_removal_record(&record_path, REMOVE_OPERATION)?;
        return Ok(RemovedWorktree {
            state,
            lease,
            staged: None,
            #[cfg(unix)]
            recovery,
        });
    }
    if let LocalChanges::Backup(confirmation) = changes {
        let linked = open_admitted_linked_worktree(checkout, REMOVE_OPERATION)?;
        crate::discard::capture_removed_worktree(&linked, &repo, confirmation)?;
    }
    let removal = move_to_removal_staging(
        &repo,
        checkout,
        checkout,
        &admin,
        removal_identity(&admin, REMOVE_OPERATION)?,
        None,
    )?;
    let staging_dir = removal.record.staging.clone();
    let staged = staging_dir.join(STAGED_CHECKOUT_DIRECTORY);
    let staged_admin = removal.record.staged_admin.clone();
    let record_path = removal.record_path.clone();

    if let Err(error) = std::fs::rename(&admin, &staged_admin) {
        let original = worktree_err(REMOVE_OPERATION, &error.to_string());
        let rollback = std::fs::rename(&staged, checkout);
        let staging_cleanup =
            if rollback.is_ok() { remove_staged_directory(&staging_dir) } else { Ok(()) };
        if rollback.is_ok() && staging_cleanup.is_ok() {
            remove_removal_record(&record_path, REMOVE_OPERATION)?;
        }
        return match (rollback, staging_cleanup) {
            (Ok(()), Ok(())) => Err(original),
            (Err(rollback_error), staging_cleanup) => Err(Error::WorktreeRollbackFailed {
                original: Box::new(original),
                rollback_detail: format!(
                    "could not restore {} from {}: {rollback_error}; staging cleanup: {staging_cleanup:?}",
                    checkout.display(),
                    staged.display()
                ),
            }),
            (Ok(()), Err(cleanup_error)) => Err(Error::WorktreeRollbackFailed {
                original: Box::new(original),
                rollback_detail: format!("could not remove staging directory: {cleanup_error}"),
            }),
        };
    }
    if !staged_checkout_gitlink_matches(&staged.join(GITLINK_FILE), &admin)? {
        return Err(Error::WorktreeStagedDeletionFailed {
            staging_path: staged,
            detail: INVALID_WORKTREE_GITLINK.to_owned(),
            cause: StagedDeletionCause::Other,
        });
    }
    if force < FORCE_OVERRIDE_DIRTY
        && let Err(error) = refuse_staged_modules_unless_verified(
            &admin,
            &staged_admin,
            status_checked,
            tags_confirmed,
        )
    {
        if matches!(&error, Error::WorktreeRollbackFailed { .. }) {
            return Err(error);
        }
        if let Err(rollback_error) = std::fs::rename(&staged, checkout) {
            return Err(Error::WorktreeRollbackFailed {
                original: Box::new(error),
                rollback_detail: rollback_error.to_string(),
            });
        }
        remove_staged_directory(&staging_dir).map_err(remove_error)?;
        remove_removal_record(&record_path, REMOVE_OPERATION)?;
        return Err(error);
    }
    remove_staged_directory(&staged_admin).map_err(|error| {
        Error::WorktreeStagedDeletionFailed {
            staging_path: staged_admin.clone(),
            detail: format!("{}: {error}", staged_admin.display()),
            cause: StagedDeletionCause::Other,
        }
    })?;
    Ok(RemovedWorktree {
        state,
        lease,
        staged: Some(removal),
        #[cfg(unix)]
        recovery,
    })
}

pub(crate) fn move_to_removal_staging(
    repo: &Repository,
    checkout: &Path,
    source: &Path,
    admin: &Path,
    admin_identity: RemovalIdentity,
    verified: Option<&crate::staged_directory_removal::VerifiedCheckout>,
) -> Result<StagedWorktreeRemoval, Error> {
    refuse_nested_worktree(repo, checkout)?;
    let checkout_parent = checkout
        .parent()
        .ok_or_else(|| invalid_worktree(REMOVE_OPERATION, WORKTREE_PATH_HAS_NO_PARENT))?;
    let common = repo
        .commondir()
        .canonicalize()
        .map_err(|error| repository_directory_error(repo.commondir(), error))?;
    let agent_root = common.join(crate::agent_worktrees::AGENT_WORKTREE_DIRECTORY);
    let name = removal_random_name(REMOVAL_STAGING_PREFIX)?;
    let canonical_parent = checkout_parent.canonicalize().map_err(remove_error)?;
    let inside_repository = common.file_name() == Some(std::ffi::OsStr::new(GITLINK_FILE))
        && common.parent().is_some_and(|main| canonical_parent.starts_with(main))
        && removal_identity(&canonical_parent, REMOVE_OPERATION)?.device
            == removal_identity(&common, REMOVE_OPERATION)?.device;
    let staging = if inside_repository || checkout_parent.parent() == Some(agent_root.as_path()) {
        common.join(&name)
    } else {
        checkout_parent.join(&name)
    };
    let setup = RemovalProvenance {
        repository_identity: common.clone(),
        original_checkout: checkout.to_path_buf(),
        admin: admin.to_path_buf(),
        staging_directory: staging.clone(),
        token: name.clone(),
        setup_pending: true,
        quarantine: None,
    };
    let record_path = write_removal_record(
        repo,
        std::ffi::OsStr::new(&name),
        &setup,
        MAX_REMOVAL_PROVENANCE_BYTES,
    )?;
    if let Err(error) = std::fs::create_dir(&staging) {
        remove_removal_record(&record_path, REMOVE_OPERATION)?;
        return Err(worktree_err(REMOVE_OPERATION, &error.to_string()));
    }
    let in_progress = std::fs::File::open(&staging).map_err(remove_error)?;
    in_progress.try_lock().map_err(remove_error)?;
    #[cfg(unix)]
    std::fs::File::open(
        staging
            .parent()
            .ok_or_else(|| invalid_worktree(REMOVE_OPERATION, WORKTREE_PATH_HAS_NO_PARENT))?,
    )
    .and_then(|directory| directory.sync_all())
    .map_err(remove_error)?;
    write_staging_provenance_token(&staging, repo.commondir())?;
    if let Some(verified) = verified {
        let bytes = serde_json::to_vec(verified).map_err(remove_error)?;
        let path = verified_checkout_path(&record_path).map_err(remove_error)?;
        crate::atomic_write::publish(&path, &bytes, true).map_err(remove_error)?;
    }
    let record = RemovalRecord {
        version: REMOVAL_RECORD_VERSION,
        checkout: checkout.to_path_buf(),
        staging: staging.clone(),
        admin: admin.to_path_buf(),
        staged_admin: common.join(removal_random_name(REMOVAL_ADMIN_STAGING_PREFIX)?),
        checkout_identity: removal_identity(source, REMOVE_OPERATION)?,
        staging_identity: removal_identity(&staging, REMOVE_OPERATION)?,
        admin_identity,
        provenance_file: true,
        verified: verified.is_some(),
        quarantine: None,
    };
    replace_removal_record(&record_path, &record)?;
    if let Err(error) = std::fs::rename(source, staging.join(STAGED_CHECKOUT_DIRECTORY)) {
        remove_staged_directory(&staging).map_err(remove_error)?;
        remove_removal_record(&record_path, REMOVE_OPERATION)?;
        return Err(worktree_err(REMOVE_OPERATION, &error.to_string()));
    }
    Ok(StagedWorktreeRemoval { record, record_path, common, in_progress })
}

pub fn set_worktree_lock(
    repo_path: &str,
    request: &WorktreeLockRequest,
) -> Result<WorktreeState, Error> {
    let reason =
        validated_lock_reason(&request.worktree_path, request.locked, request.reason.as_deref())?;
    let repo = open_repository(repo_path)?;
    let target_path = resolve_worktree_path(&repo, &request.worktree_path, LOCK_OPERATION)
        .map_err(|err| lock_refused(&request.worktree_path, &err.to_string()))?;
    let worktree =
        require_linked_worktree(&repo, &target_path, LOCK_OPERATION, MAIN_WORKTREE_NOT_LOCKABLE)
            .map_err(|err| lock_refused(&request.worktree_path, &err.to_string()))?;

    let status = worktree.is_locked().map_err(|err| git_err(LOCK_OPERATION, err))?;
    match (request.locked, status) {
        (true, WorktreeLockStatus::Locked(_)) => {
            return Err(lock_refused(&request.worktree_path, ALREADY_LOCKED));
        }
        (true, WorktreeLockStatus::Unlocked) => worktree
            .lock(reason.as_deref())
            .map_err(|err| lock_refused(&request.worktree_path, err.message()))?,
        (false, WorktreeLockStatus::Unlocked) => {
            return Err(lock_refused(&request.worktree_path, NOT_LOCKED));
        }
        (false, WorktreeLockStatus::Locked(_)) => {
            worktree.unlock().map_err(|err| lock_refused(&request.worktree_path, err.message()))?
        }
    }

    worktree_state(&repo, &worktree)
}

pub fn remove_worktree_with_branch(
    repo_path: &str,
    request: &WorktreeRemoveWithBranchRequest,
    force: u8,
    environment: crate::GitEnvironmentPolicy,
) -> Result<WorktreeState, Error> {
    let mut staged = None;
    let removed = stage_worktree_removal_with_branch(
        repo_path,
        request,
        force,
        environment,
        None,
        &mut staged,
    );
    finish_staged_worktree_removal(removed, staged)
}

pub fn stage_worktree_removal_with_branch(
    repo_path: &str,
    request: &WorktreeRemoveWithBranchRequest,
    force: u8,
    environment: crate::GitEnvironmentPolicy,
    confirmation: Option<&[String]>,
    staged: &mut Option<StagedWorktreeRemoval>,
) -> Result<WorktreeState, Error> {
    let repo = open_repository(repo_path)?;
    #[cfg(unix)]
    let initial_recovery = {
        let _lease = crate::checkout_reservations::lock_common(repo.commondir())?;
        let recovery = crate::merge_cleanup::replay_merge_cleanup_quarantines(&repo)?;
        recovery.check_target(
            &repo,
            Some(Path::new(&request.worktree_path)),
            Some(&request.branch_name),
        )?;
        recovery
    };
    #[cfg(unix)]
    let preflight_recovery = {
        validate_deletable_branch_name(&request.branch_name, REMOVE_WITH_BRANCH_OPERATION)?;
        let _lease = crate::checkout_reservations::lock(repo_path)?;
        let recovery = crate::merge_cleanup::replay_merge_cleanup_quarantines(&repo)?;
        recovery.check_target(
            &repo,
            Some(Path::new(&request.worktree_path)),
            Some(&request.branch_name),
        )?;
        recovery
    };
    let (state, blockers, tip) =
        inspect_worktree_removal(&repo, request, REMOVE_WITH_BRANCH_OPERATION, force)?;
    if !blockers.is_empty() {
        return Err(Error::BranchMutationRefused {
            branch_name: request.branch_name.clone(),
            detail: format!("{REMOVAL_BLOCKED}: {}", describe_blockers(&blockers)),
        });
    }

    let mut removed = remove_worktree_internal(
        repo_path,
        &state.worktree.path,
        force,
        false,
        None,
        Some(&request.branch_name),
        LocalChanges::Backup(confirmation),
    )?;
    *staged = removed.staged.take();
    #[cfg(unix)]
    for outcome in preflight_recovery.outcomes.into_iter().chain(initial_recovery.outcomes) {
        if !removed.state.cleanup_recovery.iter().any(|later| later.path == outcome.path) {
            removed.state.cleanup_recovery.push(outcome);
        }
    }
    let delete_request = BranchDeleteRequest {
        branch_name: request.branch_name.clone(),
        force: true,
        expected_tip_oid: Some(tip.to_string()),
    };
    delete_branch_after_worktree_removal(
        repo_path,
        &delete_request,
        &removed.lease,
        #[cfg(unix)]
        Path::new(&removed.state.worktree.path),
        #[cfg(unix)]
        &removed.recovery,
        environment,
    )
    .map_err(|err| Error::WorktreeRemovalPartiallySucceeded {
        worktree_path: removed.state.worktree.path.clone(),
        branch_name: request.branch_name.clone(),
        detail: err.to_string(),
    })?;

    Ok(removed.state)
}

pub fn preview_worktree_removal_with_branch(
    repo_path: &str,
    request: &WorktreeRemoveWithBranchRequest,
) -> Result<OperationConsequence, Error> {
    let repo = open_repository(repo_path)?;
    let (state, blockers, _) = inspect_worktree_removal(&repo, request, PREVIEW_OPERATION, 0)?;
    let (discarded_paths, truncated) = bounded_worktree_status_paths(&state.worktree.path)?;
    let worktree_path = state.worktree.path;
    let branch = DestructiveOperation::DeleteBranches {
        branch_names: vec![request.branch_name.clone()],
        remote: None,
    };
    let lost = crate::deletion_loss::preview(repo_path, &branch, &|| Ok(()))?;

    Ok(OperationConsequence {
        operation: DestructiveOperation::RemoveWorktreeWithBranch {
            worktree_path: worktree_path.clone(),
            branch_name: request.branch_name.clone(),
        },
        discarded_paths,
        removed_worktree_paths: vec![worktree_path],
        truncated: truncated || lost.truncated,
        blockers,
        ..lost
    })
}

fn bounded_worktree_status_paths(worktree_path: &str) -> Result<(Vec<String>, bool), Error> {
    let repo = open_admitted_linked_worktree(Path::new(worktree_path), PREVIEW_OPERATION)?;
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(true)
        .recurse_ignored_dirs(false)
        .renames_head_to_index(true)
        .renames_index_to_workdir(true)
        .update_index(false);
    let statuses = filtered_statuses(&repo, PREVIEW_OPERATION, &mut options)?;

    let dirty: HashSet<Vec<u8>> =
        crate::status::dirty_workdir_paths(&repo, false, false)?.into_iter().collect();
    let mut paths = Vec::new();
    let mut truncated = false;
    for entry in statuses.iter() {
        let status = entry.status();
        if status == GitStatus::CURRENT
            || status == GitStatus::WT_MODIFIED && !dirty.contains(entry.path_bytes())
        {
            continue;
        }
        if paths.len() >= MAX_CONSEQUENCE_ENTRIES {
            truncated = true;
            break;
        }
        paths.push(entry.path().map_err(|err| git_err(PREVIEW_OPERATION, err))?.to_string());
    }
    Ok((paths, truncated))
}

fn describe_blockers(blockers: &[ConsequenceBlocker]) -> String {
    blockers.iter().map(describe_blocker).collect::<Vec<_>>().join(BLOCKER_SEPARATOR)
}

fn describe_blocker(blocker: &ConsequenceBlocker) -> String {
    match blocker {
        ConsequenceBlocker::BranchCheckedOutElsewhere { worktree_path } => {
            format!("{BRANCH_CHECKED_OUT}: {worktree_path}")
        }
        ConsequenceBlocker::WorktreeIsCurrent => CURRENT_WORKTREE_BLOCKER.to_string(),
        ConsequenceBlocker::WorktreeLocked => LOCKED_WORKTREE_BLOCKER.to_string(),
        ConsequenceBlocker::BranchUnmerged { branch_name, checked_ref } => {
            format!("branch '{branch_name}' is not fully merged into {checked_ref}")
        }
        ConsequenceBlocker::BranchMergeUnknown { branch_name } => {
            format!("branch '{branch_name}' is not known to be merged")
        }
        ConsequenceBlocker::DirtyWorktree => DIRTY_WORKTREE_BLOCKER.to_string(),
        ConsequenceBlocker::NestedRepository { path, reason } => {
            format!("{NESTED_REPOSITORY_BLOCKER}: {path}: {reason}")
        }
        ConsequenceBlocker::CommitOutsideRewritableRange { commit_oid } => {
            format!("commit {commit_oid} is outside the rewritable range")
        }
        ConsequenceBlocker::MergeCommitUnsupported { commit_oid } => {
            format!("commit {commit_oid} is a merge commit, which is unsupported")
        }
    }
}

fn inspect_worktree_removal(
    repo: &Repository,
    request: &WorktreeRemoveWithBranchRequest,
    operation: &'static str,
    force: u8,
) -> Result<(WorktreeState, Vec<ConsequenceBlocker>, Oid), Error> {
    validate_deletable_branch_name(&request.branch_name, operation)?;
    let target_path = resolve_worktree_path(repo, &request.worktree_path, operation)?;
    if is_main_worktree_path(repo, &target_path)? {
        return Err(Error::BranchMutationRefused {
            branch_name: request.branch_name.clone(),
            detail: MAIN_WORKTREE_NOT_REMOVABLE.to_string(),
        });
    }
    let worktree =
        require_linked_worktree(repo, &target_path, operation, MAIN_WORKTREE_NOT_REMOVABLE)?;
    let mut scanned = false;
    let state = removal_state(repo, &worktree, &mut scanned)?;
    let branch = require_local_branch(repo, &request.branch_name, operation)?;
    let tip = branch.get().peel_to_commit().map_err(|err| git_err(operation, err))?.id();
    let entries = scanned.then_some(state.status.entries.as_slice());
    let blockers =
        worktree_removal_blockers(repo, &state, entries, &branch, &request.branch_name, force)?;

    Ok((state, blockers, tip))
}

fn worktree_removal_blockers(
    repo: &Repository,
    state: &WorktreeState,
    scanned: Option<&[StatusEntry]>,
    branch: &Branch<'_>,
    branch_name: &str,
    force: u8,
) -> Result<Vec<ConsequenceBlocker>, Error> {
    let mut blockers = Vec::new();

    if state.worktree.is_current {
        blockers.push(ConsequenceBlocker::WorktreeIsCurrent);
    }
    if state.worktree.locked && force < FORCE_OVERRIDE_LOCKED {
        blockers.push(ConsequenceBlocker::WorktreeLocked);
    }
    if force < FORCE_OVERRIDE_DIRTY {
        let linked =
            open_admitted_linked_worktree(Path::new(&state.worktree.path), STATE_OPERATION)?;
        let (nested, modified, untracked) =
            worktree_removal_status(&linked, Path::new(&state.worktree.path), scanned)?;
        if let Some(block) =
            nested.filter(|block| !matches!(block.reason, NestedReason::TagsOnly { .. }))
        {
            blockers.push(ConsequenceBlocker::NestedRepository {
                path: block.path.display().to_string(),
                reason: block.reason,
            });
        } else if modified + untracked > 0 {
            blockers.push(ConsequenceBlocker::DirtyWorktree);
        }
    }
    for record in worktree_records(repo)? {
        if record.branch_name.as_deref() == Some(branch_name) && record.path != state.worktree.path
        {
            blockers
                .push(ConsequenceBlocker::BranchCheckedOutElsewhere { worktree_path: record.path });
        }
    }
    let (merged, checked_ref) =
        crate::checkout::branch_merge_status(repo, branch, BRANCH_OPERATION)?;
    let branch_name = branch_name.to_string();
    match merged {
        Some(true) => {}
        Some(false) if crate::branch_hygiene::landed_note(repo, &branch_name)?.is_some() => {}
        Some(false) => {
            blockers.push(ConsequenceBlocker::BranchUnmerged { branch_name, checked_ref });
        }
        None => blockers.push(ConsequenceBlocker::BranchMergeUnknown { branch_name }),
    }

    Ok(blockers)
}

fn require_local_branch<'repo>(
    repo: &'repo Repository,
    branch_name: &str,
    operation: &'static str,
) -> Result<Branch<'repo>, Error> {
    match repo.find_branch(branch_name, BranchType::Local) {
        Ok(branch) => Ok(branch),
        Err(err) if err.code() == ErrorCode::NotFound => {
            Err(Error::GitRefNotFound { operation, git_ref: branch_name.to_string() })
        }
        Err(err) => Err(git_err(operation, err)),
    }
}

fn require_linked_worktree(
    repo: &Repository,
    target_path: &Path,
    operation: &'static str,
    main_worktree_detail: &'static str,
) -> Result<GitWorktree, Error> {
    match find_worktree_at_path(repo, target_path) {
        Ok(worktree) => Ok(worktree),
        Err(err) => {
            if is_main_worktree_path(repo, target_path)? {
                return Err(invalid_worktree(operation, main_worktree_detail));
            }
            Err(err)
        }
    }
}

fn is_main_worktree_path(repo: &Repository, target_path: &Path) -> Result<bool, Error> {
    if repo.is_worktree() {
        let main = main_repository(repo)?;
        return match main.workdir() {
            Some(workdir) => paths_match(workdir, target_path),
            None => Ok(false),
        };
    }
    match repo.workdir() {
        Some(workdir) => paths_match(workdir, target_path),
        None => Ok(false),
    }
}

fn validated_lock_reason(
    worktree_path: &str,
    locked: bool,
    reason: Option<&str>,
) -> Result<Option<String>, Error> {
    match (locked, reason) {
        (false, Some(_)) => Err(lock_refused(worktree_path, UNLOCK_CARRIES_REASON)),
        (false, None) | (true, None) => Ok(None),
        (true, Some(reason)) => {
            let trimmed = reason.trim();
            if trimmed.is_empty() {
                return Err(lock_refused(worktree_path, EMPTY_LOCK_REASON));
            }
            if trimmed.chars().any(char::is_control) {
                return Err(lock_refused(worktree_path, CONTROL_LOCK_REASON));
            }
            if trimmed.chars().count() > MAX_LOCK_REASON_LENGTH {
                return Err(lock_refused(
                    worktree_path,
                    &format!("lock reason exceeds {MAX_LOCK_REASON_LENGTH} characters"),
                ));
            }
            Ok(Some(trimmed.to_string()))
        }
    }
}

fn validate_deletable_branch_name(name: &str, operation: &'static str) -> Result<(), Error> {
    if name.is_empty()
        || !local_branch_name_is_valid(name).map_err(|err| git_err(operation, err))?
    {
        return Err(invalid_worktree(operation, copy::INVALID_BRANCH_NAME_3));
    }
    Ok(())
}

fn lock_refused(worktree_path: &str, detail: &str) -> Error {
    Error::WorktreeLockRefused {
        worktree_path: worktree_path.to_string(),
        detail: detail.to_string(),
    }
}
