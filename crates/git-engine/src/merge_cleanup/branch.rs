use super::*;

pub(super) fn remove_backup_checkout(backup: &Path, staging: &Path) -> Result<(), Error> {
    let directory = backup.parent().ok_or_else(cleanup_operation_active)?;
    #[cfg(unix)]
    {
        let journal = merge_cleanup_journal_path(staging).map_err(cleanup_git_error)?;
        let record = read_merge_cleanup_journal(&journal).map_err(cleanup_git_error)?;
        let saved = record.backup.as_ref().ok_or_else(|| {
            cleanup_git_error(invalid_cleanup(backup, CleanupCheck::BackupPresent))
        })?;
        validate_cleanup(saved.path == backup, backup, CleanupCheck::BackupPath)
            .map_err(cleanup_git_error)?;
        remove_recorded_merge_cleanup_backup(saved, &record.checkout).map_err(cleanup_git_error)?;
    }
    #[cfg(not(unix))]
    {
        let _ = staging;
        std::fs::remove_dir_all(directory).map_err(cleanup_git_error)?;
    }
    #[cfg(unix)]
    remove_merge_cleanup_staging_root_if_empty(
        directory.parent().ok_or_else(cleanup_operation_active)?,
    )
    .map_err(cleanup_git_error)?;
    Ok(())
}

pub(super) fn restore_recovery_checkout(
    linked: &Repository,
    path: &str,
    recovery: &Path,
    branch_ref: &str,
) -> Result<(), Error> {
    clear_finder_metadata_destination(Path::new(path)).map_err(cleanup_git_error)?;
    std::fs::rename(recovery, path).map_err(cleanup_git_error)?;
    linked.set_head(branch_ref).map_err(|error| git_err(OPERATION, error))?;
    let directory = recovery.parent().ok_or_else(cleanup_operation_active)?;
    std::fs::remove_dir(directory).map_err(cleanup_git_error)
}

pub(super) fn registered_worktree(repo: &Repository, path: &str) -> Result<git2::Worktree, Error> {
    find_registration(repo, Path::new(path))?.ok_or_else(|| Error::MergeCleanupValidation {
        path: PathBuf::from(path),
        check: CleanupCheck::RegistrationMissing,
    })
}

pub(super) fn find_registration(
    repo: &Repository,
    checkout: &Path,
) -> Result<Option<git2::Worktree>, Error> {
    let names = repo.worktrees().map_err(|error| git_err(OPERATION, error))?;
    let mut aliases = Vec::new();
    for name in names.iter() {
        let name = name.map_err(|error| git_err(OPERATION, error))?;
        let registration = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
        if registration.path() == checkout {
            return Ok(Some(registration));
        }
        aliases.push(registration);
    }
    for registration in aliases {
        if names_same_checkout(registration.path(), checkout)? {
            return Ok(Some(registration));
        }
    }
    Ok(None)
}

pub(super) fn names_same_checkout(registered: &Path, checkout: &Path) -> Result<bool, Error> {
    if registered.file_name() != checkout.file_name() {
        return Ok(false);
    }
    let (Some(registered), Some(checkout)) = (registered.parent(), checkout.parent()) else {
        return Ok(false);
    };
    Ok(match (resolved_directory(registered)?, resolved_directory(checkout)?) {
        (Some(registered), Some(checkout)) => registered == checkout,
        _ => false,
    })
}

fn resolved_directory(path: &Path) -> Result<Option<PathBuf>, Error> {
    match path.canonicalize() {
        Ok(resolved) => Ok(Some(resolved)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Git { operation: OPERATION, detail: error.to_string() }),
    }
}

fn preflight_admin_directory(admin: &Path, branch_name: &str) -> Result<(), Error> {
    let parent = admin.parent().ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    let mut directories = vec![parent.to_path_buf(), admin.to_path_buf()];
    while let Some(directory) = directories.pop() {
        let metadata = std::fs::symlink_metadata(&directory).map_err(cleanup_git_error)?;
        if !metadata.is_dir() || metadata.permissions().readonly() || path_is_immutable(&metadata) {
            return Err(refused(branch_name, READ_ONLY_ADMIN));
        }
        if directory == parent {
            continue;
        }
        for entry in std::fs::read_dir(&directory).map_err(cleanup_git_error)? {
            let entry = entry.map_err(cleanup_git_error)?;
            let metadata = std::fs::symlink_metadata(entry.path()).map_err(cleanup_git_error)?;
            if path_is_immutable(&metadata) {
                return Err(refused(branch_name, READ_ONLY_ADMIN));
            }
            if metadata.is_dir() {
                directories.push(entry.path());
            }
        }
    }
    Ok(())
}

fn prepare_prune_recovery(
    repo: &Repository,
    registration: git2::Worktree,
    path: &str,
    branch_name: &str,
) -> Result<PruneRecovery, Error> {
    if registration.is_locked().map_err(|error| git_err(OPERATION, error))?
        != WorktreeLockStatus::Unlocked
    {
        return Err(Error::WorktreeRemoveLocked { worktree_path: path.to_owned() });
    }
    let name = registration
        .name()
        .map_err(|error| git_err(OPERATION, error))?
        .ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    if Path::new(name).components().count() != 1
        || !matches!(Path::new(name).components().next(), Some(std::path::Component::Normal(_)))
    {
        return Err(refused(branch_name, OPERATION_ACTIVE));
    }
    let admin = repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(name);
    preflight_admin_directory(&admin, branch_name)?;
    let snapshot = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(repo.commondir())
        .map_err(cleanup_git_error)?;
    link_checkout(&admin, &snapshot.path().join(ADMIN_SNAPSHOT))?;
    Ok(PruneRecovery {
        registration,
        #[cfg(unix)]
        admin_identity: removal_identity(&admin, OPERATION)?,
        admin,
        snapshot,
    })
}

fn restore_pruned_admin(recovery: &PruneRecovery) -> Result<(), Error> {
    let partial = recovery.snapshot.path().join(PARTIAL_ADMIN);
    match std::fs::symlink_metadata(&recovery.admin) {
        Ok(_) => std::fs::rename(&recovery.admin, &partial).map_err(cleanup_git_error)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
        }
    }
    link_checkout(&recovery.snapshot.path().join(ADMIN_SNAPSHOT), &recovery.admin)?;
    Ok(())
}

fn recreate_branch(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    branch_ref: &str,
    tip: Oid,
) -> Result<(), Error> {
    let zero =
        crate::validation::repository_zero_oid(repo).map_err(|error| git_err(OPERATION, error))?;
    crate::ref_transaction::update(repo, environment, branch_ref, Some(tip), zero, OPERATION)
}

pub fn validate_merge_cleanup_branch(
    repo_path: &str,
    revision: &str,
) -> Result<MergeCleanupCandidate, Error> {
    let repo = open_repository(repo_path)?;
    let name = match revision.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
        Some(name) => name,
        None => revision,
    };
    if name.is_empty() || name.starts_with("refs/") {
        return Err(refused(revision, NOT_LOCAL_BRANCH));
    }
    let branch = repo.find_branch(name, BranchType::Local).map_err(|error| {
        if error.code() == ErrorCode::NotFound || error.code() == ErrorCode::InvalidSpec {
            refused(revision, NOT_LOCAL_BRANCH)
        } else {
            git_err(OPERATION, error)
        }
    })?;
    let branch_ref = branch.get().name().map_err(|error| git_err(OPERATION, error))?;
    if branch_ref != format!("{LOCAL_BRANCH_REF_PREFIX}{name}") {
        return Err(refused(revision, NOT_LOCAL_BRANCH));
    }
    let head = repo.head().map_err(|error| git_err(OPERATION, error))?;
    if head.name().map_err(|error| git_err(OPERATION, error))? == branch_ref {
        return Err(refused(name, CURRENT_BRANCH));
    }
    let tip = branch.get().peel_to_commit().map_err(|error| git_err(OPERATION, error))?;
    if branch.get().target() != Some(tip.id()) {
        return Err(refused(revision, NOT_LOCAL_BRANCH));
    }
    Ok(MergeCleanupCandidate { branch_name: name.to_owned(), tip_oid: tip.id().to_string() })
}

pub fn merge_cleanup_candidate(repo_path: &str) -> Result<MergeCleanupCandidate, Error> {
    let repo = open_repository(repo_path)?;
    let mut merge_head_text = String::new();
    std::fs::File::open(repo.path().join(MERGE_HEAD))
        .map_err(|error| Error::Validation { reason: error.to_string() })?
        .take(MAX_MERGE_HEAD_BYTES + 1)
        .read_to_string(&mut merge_head_text)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    if merge_head_text.len() as u64 > MAX_MERGE_HEAD_BYTES {
        return Err(Error::Validation { reason: MERGE_HEAD_TOO_LARGE.to_owned() });
    }
    let merge_head_text = match merge_head_text.strip_suffix('\n') {
        Some(text) => text,
        None => &merge_head_text,
    };
    let merge_head = crate::validation::parse_repository_oid(&repo, merge_head_text)
        .map_err(|error| git_err(OPERATION, error))?;
    let branches =
        repo.branches(Some(BranchType::Local)).map_err(|error| git_err(OPERATION, error))?;
    let mut candidate = None;
    for branch in branches {
        let (branch, _) = branch.map_err(|error| git_err(OPERATION, error))?;
        if branch.get().target() != Some(merge_head) {
            continue;
        }
        let name = branch.name().map_err(|_| refused(MERGE_HEAD, NOT_LOCAL_BRANCH))?;
        if candidate.is_some() {
            return Err(refused(MERGE_HEAD, MULTIPLE_BRANCHES));
        }
        candidate = Some(validate_merge_cleanup_branch(repo_path, name)?);
    }
    candidate.ok_or_else(|| refused(MERGE_HEAD, NO_BRANCH))
}

pub(super) fn record_path(repo: &Repository) -> PathBuf {
    repo.path().join(RECORD)
}

pub fn record_merge_cleanup(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let data = serde_json::to_vec(candidate)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    if data.len() as u64 > MAX_RECORD_BYTES {
        return Err(Error::Validation { reason: RECORD_TOO_LARGE.to_owned() });
    }
    std::fs::write(record_path(&repo), data)
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

pub fn read_merge_cleanup_record(repo_path: &str) -> Result<Option<MergeCleanupCandidate>, Error> {
    let repo = open_repository(repo_path)?;
    let file = match std::fs::File::open(record_path(&repo)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Error::Validation { reason: error.to_string() }),
    };
    let mut data = Vec::new();
    file.take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    if data.len() as u64 > MAX_RECORD_BYTES {
        return Err(Error::Validation { reason: RECORD_TOO_LARGE.to_owned() });
    }
    serde_json::from_slice(&data)
        .map(Some)
        .map_err(|error| Error::Validation { reason: error.to_string() })
}

pub fn clear_merge_cleanup_record(repo_path: &str) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    match std::fs::remove_file(record_path(&repo)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::Validation { reason: error.to_string() }),
    }
}

pub fn cleanup_branch(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
    condition: &BranchCleanupCondition,
    environment: GitEnvironmentPolicy,
) -> Result<MergeCleanup, Error> {
    let mut staged = None;
    let cleaned = cleanup_branch_inner(repo_path, candidate, condition, environment, &mut staged);
    finish_staged_worktree_removal(cleaned, staged)
}

pub fn stage_branch_cleanup(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
    condition: &BranchCleanupCondition,
    environment: GitEnvironmentPolicy,
    staged: &mut Option<StagedWorktreeRemoval>,
) -> Result<MergeCleanup, Error> {
    cleanup_branch_inner(repo_path, candidate, condition, environment, staged)
}

fn cleanup_branch_inner(
    repo_path: &str,
    candidate: &MergeCleanupCandidate,
    condition: &BranchCleanupCondition,
    environment: GitEnvironmentPolicy,
    removal: &mut Option<StagedWorktreeRemoval>,
) -> Result<MergeCleanup, Error> {
    let mut repo = crate::caller_config::open(repo_path, environment)?;
    let _reservation = crate::checkout_reservations::lock_common(repo.commondir())?;
    #[cfg(unix)]
    let recovery = replay_merge_cleanup_quarantines(&repo)?;
    #[cfg(unix)]
    if let Err(error) = recovery.check_target(&repo, None, Some(&candidate.branch_name)) {
        return Ok(recovery.skipped(error));
    }
    if repo.state() != RepositoryState::Clean
        && (matches!(condition, BranchCleanupCondition::Head)
            || operation_holds_branch(&mut repo, candidate)?)
    {
        return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
    }
    let current = validate_merge_cleanup_branch(repo_path, &candidate.branch_name)?;
    if current.tip_oid != candidate.tip_oid {
        return Err(refused(&candidate.branch_name, TIP_MOVED));
    }
    let tip = crate::validation::parse_repository_oid(&repo, &candidate.tip_oid)
        .map_err(|error| git_err(OPERATION, error))?;
    match condition {
        BranchCleanupCondition::Head => {
            let head = repo
                .head()
                .map_err(|error| git_err(OPERATION, error))?
                .peel_to_commit()
                .map_err(|error| git_err(OPERATION, error))?;
            if head.id() != tip
                && !repo
                    .graph_descendant_of(head.id(), tip)
                    .map_err(|error| git_err(OPERATION, error))?
            {
                return Err(refused(&candidate.branch_name, NOT_MERGED));
            }
        }
        BranchCleanupCondition::Hygiene { base_ref, base_tip_oid, verdict, .. } => {
            let base_reference = repo
                .resolve_reference_from_short_name(base_ref)
                .map_err(|error| git_err(OPERATION, error))?;
            let resolved_base =
                base_reference.resolve().map_err(|error| git_err(OPERATION, error))?;
            if resolved_base.name().map_err(|error| git_err(OPERATION, error))?
                == format!("{LOCAL_BRANCH_REF_PREFIX}{}", candidate.branch_name)
            {
                return Err(refused(&candidate.branch_name, BASE_BRANCH));
            }
            let base =
                base_reference.peel_to_commit().map_err(|error| git_err(OPERATION, error))?;
            let reported_base = crate::validation::parse_repository_oid(&repo, base_tip_oid)
                .map_err(|error| git_err(OPERATION, error))?;
            let base_unchanged = base.id() == reported_base;
            if !base_unchanged
                && !repo
                    .graph_descendant_of(base.id(), reported_base)
                    .map_err(|error| git_err(OPERATION, error))?
            {
                return Err(refused(&candidate.branch_name, BASE_MOVED));
            }
            let classified = crate::branch_hygiene::classify_local_branch(
                repo_path,
                base_ref,
                &candidate.branch_name,
                crate::branch_hygiene::BranchHygieneLimits::standard(),
            )?;
            let classification_kept = if base_unchanged {
                &classified == verdict.as_ref()
            } else {
                std::mem::discriminant(&classified) == std::mem::discriminant(verdict.as_ref())
            };
            if !classification_kept {
                return Err(refused(&candidate.branch_name, CLASSIFICATION_CHANGED));
            }
            if !matches!(
                &classified,
                BranchHygieneVerdict::Landed { .. } | BranchHygieneVerdict::Superseded { .. }
            ) {
                return Err(refused(&candidate.branch_name, CLASSIFICATION_CHANGED));
            }
            if crate::branch_hygiene::protected_worktree_base_branches(repo_path)?
                .contains(&candidate.branch_name)
            {
                return Err(refused(&candidate.branch_name, BASE_BRANCH));
            }
        }
    }
    let allow_ignored =
        matches!(condition, BranchCleanupCondition::Hygiene { include_ignored: true, .. });
    let worktrees = list_worktrees(repo_path)?;
    let mut bound = None;
    for worktree in &worktrees {
        let missing = match std::fs::symlink_metadata(&worktree.path) {
            Ok(_) => false,
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Err(error) => {
                return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
            }
        };
        if worktree.branch_name.as_deref() == Some(candidate.branch_name.as_str()) {
            #[cfg(unix)]
            if let Err(error) = recovery.check_target(
                &repo,
                Some(Path::new(&worktree.path)),
                Some(&candidate.branch_name),
            ) {
                return Ok(recovery.skipped(error));
            }
            if missing {
                if worktree.locked {
                    return Err(Error::WorktreeRemoveLocked {
                        worktree_path: worktree.path.clone(),
                    });
                }
                if !worktree.prunable {
                    return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
                }
                if bound.is_some() {
                    return Err(refused(&candidate.branch_name, MULTIPLE_WORKTREES));
                }
                bound = Some((worktree.path.clone(), true));
                continue;
            }
            let state = get_worktree_state(repo_path, &worktree.path)?;
            let linked = open_repository(&worktree.path)?;
            if state.worktree.is_current || !linked.is_worktree() {
                return Err(refused(&candidate.branch_name, CURRENT_BRANCH));
            }
            if state.worktree.locked {
                return Err(Error::WorktreeRemoveLocked { worktree_path: worktree.path.clone() });
            }
            if linked.state() != RepositoryState::Clean {
                return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
            }
            check_cleanup_worktree(
                &linked,
                &worktree.path,
                environment,
                allow_ignored,
                SubmoduleStatus::Include,
            )?;
            if bound.is_some() {
                return Err(refused(&candidate.branch_name, MULTIPLE_WORKTREES));
            }
            bound = Some((worktree.path.clone(), false));
        } else if worktree.path != repo_path && !missing {
            let mut other = open_repository(&worktree.path)?;
            if other.state() != RepositoryState::Clean
                && operation_holds_branch(&mut other, candidate)?
            {
                return Err(Error::BranchMutationRefused {
                    branch_name: candidate.branch_name.clone(),
                    detail: format!("{OPERATION_ACTIVE}: {}", worktree.path),
                });
            }
        }
    }
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{}", candidate.branch_name);
    if bound.is_some() && crate::pre_push_hook::hook_installed(&repo, environment, HOOK_NAME)? {
        return Err(refused(&candidate.branch_name, HOOK_ACTIVE));
    }
    let mut prune_recovery = if let Some((path, missing)) = &bound {
        let registration = registered_worktree(&repo, path)?;
        if *missing && !registration.is_prunable(None).map_err(|error| git_err(OPERATION, error))? {
            return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
        }
        Some(prepare_prune_recovery(&repo, registration, path, &candidate.branch_name)?)
    } else {
        None
    };
    let staged = if let Some((path, false)) = &bound {
        let mut linked = open_repository(path)?;
        #[cfg(unix)]
        let staging =
            stage_merge_cleanup_worktree_with(&repo, path, &candidate.branch_name, &branch_ref)?;
        #[cfg(not(unix))]
        let staging = stage_linked_worktree(path, &candidate.branch_name)?;
        let preparation = (|| -> Result<(), Error> {
            linked.set_workdir(&staging, false).map_err(|error| git_err(OPERATION, error))?;
            if linked.state() != RepositoryState::Clean {
                return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
            }
            check_cleanup_worktree(
                &linked,
                path,
                environment,
                allow_ignored,
                SubmoduleStatus::Ignore,
            )?;
            linked.set_head_detached(tip).map_err(|error| git_err(OPERATION, error))
        })();
        if let Err(error) = preparation {
            restore_staged_worktree(&linked, path, &staging, &branch_ref).map_err(
                |restore_error| {
                    partial_failure(
                        path,
                        &candidate.branch_name,
                        format!("{error}; checkout restoration failed: {restore_error}"),
                    )
                },
            )?;
            return Err(error);
        }
        let (backup, entries) = match recovery_checkout_with(&staging) {
            Ok(recovery) => recovery,
            Err(error) => {
                restore_staged_worktree(&linked, path, &staging, &branch_ref).map_err(
                    |restore_error| {
                        partial_failure(
                            path,
                            &candidate.branch_name,
                            format!("{error}; checkout restoration failed: {restore_error}"),
                        )
                    },
                )?;
                return Err(error);
            }
        };
        let recovery = staging
            .parent()
            .ok_or_else(|| refused(&candidate.branch_name, OPERATION_ACTIVE))?
            .join(RECOVERY_CHECKOUT);
        #[cfg(unix)]
        let move_result = move_merge_cleanup_recovery_with(&staging, &backup);
        #[cfg(not(unix))]
        let move_result = std::fs::rename(&staging, &recovery).map(|()| recovery.clone());
        if let Err(error) = move_result {
            #[cfg(unix)]
            {
                linked.set_head(&branch_ref).map_err(|error| git_err(OPERATION, error))?;
                let restored = replay_merge_cleanup_quarantines(&repo)?;
                restored.check_target(
                    &repo,
                    Some(Path::new(path)),
                    Some(&candidate.branch_name),
                )?;
            }
            #[cfg(not(unix))]
            {
                restore_staged_worktree(&linked, path, &staging, &branch_ref).map_err(
                    |restore_error| {
                        partial_failure(
                            path,
                            &candidate.branch_name,
                            format!("{error}; checkout restoration failed: {restore_error}"),
                        )
                    },
                )?;
                remove_backup_checkout(
                    &backup,
                    recovery
                        .parent()
                        .ok_or_else(|| refused(&candidate.branch_name, OPERATION_ACTIVE))?,
                )
                .map_err(|cleanup_error| {
                    partial_failure(
                        path,
                        &candidate.branch_name,
                        format!("{error}; backup cleanup failed: {cleanup_error}"),
                    )
                })?;
            }
            return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
        }
        let verified = (|| -> Result<VerifiedCheckout, Error> {
            linked.set_workdir(&recovery, false).map_err(|error| git_err(OPERATION, error))?;
            if linked_worktree_has_changes(&linked, environment, true, SubmoduleStatus::Ignore)? {
                return Err(Error::WorktreeRemoveDirty { worktree_path: path.to_owned() });
            }
            check_submodule_work(&linked, path, environment)?;
            match std::fs::symlink_metadata(path) {
                Ok(_) => return Err(refused(&candidate.branch_name, OPERATION_ACTIVE)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
                }
            }
            verify_snapshot_checkout(
                &linked,
                &recovery,
                &backup,
                &entries,
                &candidate.branch_name,
                allow_ignored,
            )
        })();
        let stage_dir = recovery
            .parent()
            .ok_or_else(|| refused(&candidate.branch_name, OPERATION_ACTIVE))?
            .to_path_buf();
        let detached = DetachedCheckout { linked, recovery, backup, stage_dir };
        let verified = match verified {
            Ok(verified) => verified,
            Err(error) => {
                detached.restore(&repo, path, &branch_ref).map_err(|failure| {
                    partial_failure(
                        path,
                        &candidate.branch_name,
                        format!("{error}; checkout restoration failed: {failure}"),
                    )
                })?;
                return Err(error);
            }
        };
        Some((detached, verified))
    } else {
        None
    };
    let deletion =
        crate::ref_transaction::update(&repo, environment, &branch_ref, None, tip, OPERATION)
            .map_err(|error| match error {
                Error::RefOldValueMismatch { .. } => refused(&candidate.branch_name, TIP_MOVED),
                error => error,
            });
    if let Err(error) = deletion {
        if let (Some((path, _)), Some((detached, _))) = (&bound, &staged) {
            detached.restore(&repo, path, &branch_ref).map_err(|failure| {
                partial_failure(
                    path,
                    &candidate.branch_name,
                    format!("{error}; checkout restoration failed: {failure}"),
                )
            })?;
        }
        return Err(error);
    }
    if let (Some((path, missing)), Some(recovery)) = (&bound, &prune_recovery) {
        let mut prune_attempted = false;
        let pruning = (|| -> Result<(), Error> {
            if !missing {
                match std::fs::symlink_metadata(path) {
                    Ok(_) => return Err(refused(&candidate.branch_name, OPERATION_ACTIVE)),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(Error::Git { operation: OPERATION, detail: error.to_string() });
                    }
                }
            }
            if recovery.registration.is_locked().map_err(|error| git_err(OPERATION, error))?
                != WorktreeLockStatus::Unlocked
            {
                return Err(Error::WorktreeRemoveLocked { worktree_path: path.to_owned() });
            }
            if !recovery
                .registration
                .is_prunable(None)
                .map_err(|error| git_err(OPERATION, error))?
            {
                return Err(refused(&candidate.branch_name, OPERATION_ACTIVE));
            }
            prune_attempted = true;
            recovery.registration.prune(None).map_err(|error| git_err(OPERATION, error))
        })();
        if let Err(error) = pruning {
            let mut restoration_errors = Vec::new();
            if prune_attempted && let Err(restore_error) = restore_pruned_admin(recovery) {
                restoration_errors
                    .push(format!("registration restoration failed: {restore_error}"));
            }
            if let Err(restore_error) = recreate_branch(&repo, environment, &branch_ref, tip) {
                restoration_errors.push(format!("branch restoration failed: {restore_error}"));
            }
            if let Some((detached, _)) = &staged
                && let Err(failure) = detached.restore(&repo, path, &branch_ref)
            {
                restoration_errors.push(format!("checkout restoration failed: {failure}"));
            }
            if !restoration_errors.is_empty() {
                let snapshot = prune_recovery
                    .take()
                    .ok_or_else(|| refused(&candidate.branch_name, OPERATION_ACTIVE))?
                    .snapshot
                    .keep();
                return Err(partial_failure(
                    path,
                    &candidate.branch_name,
                    format!(
                        "{error}; {}; registration snapshot at {}",
                        restoration_errors.join("; "),
                        snapshot.display()
                    ),
                ));
            }
            return Err(error);
        }
        if let Some((detached, verified)) = staged {
            #[cfg(unix)]
            let released = detached.hand_over(&repo, path, recovery, verified).map(|files| {
                *removal = Some(files);
            });
            #[cfg(not(unix))]
            let released = {
                let _ = verified;
                detached.discard_stage()
            };
            released.map_err(|error| {
                partial_failure(path, &candidate.branch_name, error.to_string())
            })?;
        }
    }
    Ok(MergeCleanup {
        #[cfg(unix)]
        cleanup_recovery: recovery.outcomes,
        #[cfg(not(unix))]
        cleanup_recovery: Vec::new(),
        branch_deleted: true,
        worktree_removed: bound.map(|(path, _)| path),
        skipped_reason: None,
    })
}
