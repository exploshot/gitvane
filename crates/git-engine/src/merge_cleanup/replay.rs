use super::*;

#[cfg(unix)]
pub(super) fn validate_merge_cleanup_scope(
    repo: &Repository,
    root: &Path,
    journal: &Path,
    pointer: &MergeCleanupJournalPointer,
    record: &MergeCleanupQuarantineRecord,
) -> io::Result<PendingMergeCleanupScope> {
    use std::os::unix::ffi::OsStrExt;

    let staging = record.staging.clone();
    let parent = root.parent().ok_or_else(|| invalid_cleanup(root, CleanupCheck::Parent))?;
    let staging_name =
        staging.file_name().ok_or_else(|| invalid_cleanup(&staging, CleanupCheck::Name))?;
    validate_cleanup(
        record.repository_identity == merge_cleanup_identity(repo)?,
        journal,
        CleanupCheck::Repository,
    )?;
    validate_cleanup(record.staging == pointer.staging, journal, CleanupCheck::Staging)?;
    validate_cleanup(
        record.staging_identity == pointer.staging_identity,
        journal,
        CleanupCheck::PointerJournalIdentity,
    )?;
    validate_cleanup(staging.parent() == Some(root), &staging, CleanupCheck::Root)?;
    validate_cleanup(
        staging_name.as_bytes().starts_with(STAGING_PREFIX.as_bytes()),
        &staging,
        CleanupCheck::StagingPrefix,
    )?;
    validate_cleanup(
        merge_cleanup_journal_path(&staging)? == journal,
        journal,
        CleanupCheck::JournalPath,
    )?;
    validate_cleanup(
        record.checkout.parent() == Some(parent),
        &record.checkout,
        CleanupCheck::CheckoutParent,
    )?;
    validate_cleanup(record.checkout.file_name().is_some(), &record.checkout, CleanupCheck::Name)?;
    validate_cleanup(
        record.branch_ref.starts_with(LOCAL_BRANCH_REF_PREFIX)
            && git2::Reference::is_valid_name(&record.branch_ref),
        journal,
        CleanupCheck::LocalBranch,
    )?;
    Ok(PendingMergeCleanupScope {
        validated: true,
        checkout: Some(record.checkout.clone()),
        branch_ref: Some(record.branch_ref.clone()),
        ..Default::default()
    })
}

#[cfg(unix)]
pub(super) fn validate_merge_cleanup_directories(
    record: &MergeCleanupQuarantineRecord,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    if let Some(metadata) = merge_cleanup_metadata(&record.staging)? {
        validate_cleanup(metadata.is_dir(), &record.staging, CleanupCheck::Directory)?;
        validate_cleanup(
            (metadata.dev(), metadata.ino()) == record.staging_identity,
            &record.staging,
            CleanupCheck::StagingIdentity,
        )?;
    }
    if let Some(metadata) = merge_cleanup_metadata(&record.checkout)? {
        validate_cleanup(metadata.is_dir(), &record.checkout, CleanupCheck::Directory)?;
        let identity = (metadata.dev(), metadata.ino());
        validate_cleanup(
            identity == record.checkout_identity
                || record.backup.as_ref().is_some_and(|backup| backup.identity == Some(identity)),
            &record.checkout,
            CleanupCheck::CheckoutIdentity,
        )?;
    }
    Ok(())
}

#[cfg(unix)]
fn remove_guarded_checkout(
    path: &Path,
    identity: (u64, u64),
    snapshot: &[SnapshotEntry],
) -> io::Result<()> {
    validate_cleanup_metadata(&ForeignEntrySearch { roots: &[path], snapshot, quarantine: None })?;
    let mut ordered = snapshot.to_vec();
    ordered.sort_by_key(|entry| entry.relative == Path::new(CHECKOUT_GITLINK));
    remove_recorded_snapshot_directory(path, identity, &ordered)
        .map_err(|error| cleanup_step(path, CleanupCheck::SnapshotRemoval, error))
}

#[cfg(unix)]
fn replay_destination(
    backup: Option<&MergeCleanupBackupRecord>,
    checkout: &Path,
) -> io::Result<ReplayDestination> {
    use std::os::unix::fs::MetadataExt;

    let Some(backup) = backup else {
        return Ok(ReplayDestination::Staged);
    };
    let Some(identity) = backup.identity else {
        return Ok(ReplayDestination::Staged);
    };
    if merge_cleanup_metadata(&backup.path)?.is_some() {
        return Ok(ReplayDestination::Staged);
    }
    let restored = merge_cleanup_metadata(checkout)?
        .is_some_and(|metadata| metadata.is_dir() && (metadata.dev(), metadata.ino()) == identity);
    Ok(if restored {
        ReplayDestination::RestoredBackup(identity)
    } else {
        ReplayDestination::Staged
    })
}

#[cfg(unix)]
fn replay_merge_cleanup_record(
    repo: &Repository,
    root: &Path,
    journal: &Path,
    pointer: &MergeCleanupJournalPointer,
    scope: &mut PendingMergeCleanupScope,
) -> io::Result<()> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let mut record = read_merge_cleanup_journal(journal)?;
    validate_cleanup(record.version == QUARANTINE_RECORD_VERSION, journal, CleanupCheck::Version)?;
    let mut validated_scope = validate_merge_cleanup_scope(repo, root, journal, pointer, &record)?;
    validate_merge_cleanup_directories(&record)?;
    let staging = record.staging.clone();
    if let Some(backup) = &record.backup {
        let backup_staging = backup
            .path
            .parent()
            .ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::Parent))?;
        validate_cleanup(
            backup.path.file_name() == Some(OsStr::new(RECOVERY_CHECKOUT)),
            &backup.path,
            CleanupCheck::BackupName,
        )?;
        validate_cleanup(
            backup_staging.parent() == Some(root),
            backup_staging,
            CleanupCheck::Root,
        )?;
        validate_cleanup(
            backup_staging != staging.as_path(),
            backup_staging,
            CleanupCheck::BackupSeparate,
        )?;
        validate_cleanup(
            backup_staging
                .file_name()
                .is_some_and(|name| name.as_bytes().starts_with(STAGING_PREFIX.as_bytes())),
            backup_staging,
            CleanupCheck::StagingPrefix,
        )?;
        if let Some(metadata) = merge_cleanup_metadata(backup_staging)? {
            validate_cleanup(metadata.is_dir(), backup_staging, CleanupCheck::Directory)?;
            if let Some(identity) = backup.directory_identity {
                validate_cleanup(
                    (metadata.dev(), metadata.ino()) == identity,
                    backup_staging,
                    CleanupCheck::BackupDirectoryMatch,
                )?;
            }
        }
        if backup.directory_identity.is_none() {
            validate_cleanup(
                backup.identity.is_none(),
                &backup.path,
                CleanupCheck::BackupIdentityAbsent,
            )?;
            validate_cleanup(
                backup.snapshot.is_none(),
                &backup.path,
                CleanupCheck::BackupSnapshotAbsent,
            )?;
            validate_cleanup(
                merge_cleanup_metadata(&backup.path)?.is_none(),
                &backup.path,
                CleanupCheck::BackupAbsent,
            )?;
        } else if let Some(metadata) = merge_cleanup_metadata(&backup.path)? {
            validate_cleanup(metadata.is_dir(), &backup.path, CleanupCheck::Directory)?;
            if let Some(identity) = backup.identity {
                validate_cleanup(
                    (metadata.dev(), metadata.ino()) == identity,
                    &backup.path,
                    CleanupCheck::CheckoutIdentity,
                )?;
            }
        }
    }
    if let Some(quarantine) = &record.quarantine {
        validate_cleanup(
            quarantine.path.parent() == Some(staging.as_path()),
            &quarantine.path,
            CleanupCheck::QuarantineParent,
        )?;
        validate_cleanup(
            quarantine.path.file_name().is_some_and(|name| {
                name.as_bytes().starts_with(
                    crate::staged_directory_removal::STAGED_DELETE_QUARANTINE_PREFIX.as_bytes(),
                )
            }),
            &quarantine.path,
            CleanupCheck::QuarantinePrefix,
        )?;
        validate_cleanup(
            quarantine.staged == record.checkout_identity,
            &quarantine.path,
            CleanupCheck::QuarantineIdentity,
        )?;
    }
    let staged = staging.join(STAGED_CHECKOUT);
    let recovery = staging.join(RECOVERY_CHECKOUT);
    let branch_exists = match repo.find_reference(&record.branch_ref) {
        Ok(_) => true,
        Err(error) if error.code() == ErrorCode::NotFound => false,
        Err(error) => {
            return Err(cleanup_step(journal, CleanupCheck::BranchLookup, io::Error::other(error)));
        }
    };
    if let Some(quarantine) = &record.quarantine {
        let moved_root = quarantine.path.join(SNAPSHOT_ROOT_QUARANTINE_NAME);
        let snapshot = record
            .snapshot
            .as_deref()
            .ok_or_else(|| invalid_cleanup(journal, CleanupCheck::SnapshotPresent))?;
        validate_cleanup_metadata(&ForeignEntrySearch {
            roots: &[&recovery, &moved_root],
            snapshot,
            quarantine: Some(&quarantine.path),
        })?;
    }
    let restores_checkout = branch_exists
        || match &record.quarantine {
            Some(quarantine) => {
                quarantine.quarantine
                    == crate::staged_directory_removal::PENDING_QUARANTINE_IDENTITY
            }
            None => {
                checkout_registered(repo, &record.checkout)?
                    || cleanup_record_orphaned(repo, &record)?
            }
        };
    if restores_checkout {
        bind_merge_cleanup_scope(repo, &record, &mut validated_scope)?;
        validate_cleanup(
            validated_scope.branch_ref.as_deref() == Some(record.branch_ref.as_str())
                || validated_scope.claimed_branch_ref.as_deref()
                    == Some(record.branch_ref.as_str()),
            journal,
            CleanupCheck::BranchIdentity,
        )?;
    } else if let Some(backup) = &record.backup {
        validate_cleanup(
            clear_finder_metadata_destination(&record.checkout)?,
            &record.checkout,
            CleanupCheck::CheckoutAbsent,
        )?;
        validate_pruned_merge_cleanup_backup(repo, backup)?;
    }
    if let Some(quarantine) = &record.quarantine
        && quarantine.quarantine == crate::staged_directory_removal::PENDING_QUARANTINE_IDENTITY
    {
        validate_cleanup(record.snapshot.is_some(), journal, CleanupCheck::SnapshotPresent)?;
        let reconciled = crate::staged_directory_removal::reconcile_pending_quarantine(
            &recovery,
            &quarantine.path,
            record.checkout_identity,
            false,
        )
        .map_err(|error| cleanup_step(&quarantine.path, CleanupCheck::QuarantineStaged, error))?;
        validate_cleanup(
            matches!(reconciled, QuarantineReconciliation::Staged),
            &quarantine.path,
            CleanupCheck::QuarantineStaged,
        )?;
        record.quarantine = None;
        write_merge_cleanup_journal(&staging, &record, true)?;
    }
    *scope = validated_scope;
    if record.quarantine.is_some()
        && let Some(metadata) = merge_cleanup_metadata(&recovery)?
    {
        validate_cleanup(
            metadata.is_dir() && (metadata.dev(), metadata.ino()) == record.checkout_identity,
            &recovery,
            CleanupCheck::CheckoutIdentity,
        )?;
    }
    if branch_exists && let (Some(backup), Some(_)) = (&record.backup, &record.quarantine) {
        let identity = backup
            .identity
            .ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::BackupIdentity))?;
        match merge_cleanup_metadata(&record.checkout)? {
            Some(metadata) => {
                validate_cleanup(metadata.is_dir(), &record.checkout, CleanupCheck::Directory)?;
                validate_cleanup(
                    (metadata.dev(), metadata.ino()) == identity,
                    &record.checkout,
                    CleanupCheck::CheckoutIdentity,
                )?;
            }
            None => {
                let metadata = merge_cleanup_metadata(&backup.path)?
                    .ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::CheckoutPresent))?;
                validate_cleanup(metadata.is_dir(), &backup.path, CleanupCheck::Directory)?;
                validate_cleanup(
                    (metadata.dev(), metadata.ino()) == identity,
                    &backup.path,
                    CleanupCheck::CheckoutIdentity,
                )?;
                rename_cleanup_checkout(&backup.path, &record.checkout)?;
            }
        }
        restore_checkout_head(&record)?;
    }
    if let Some(quarantine) = &record.quarantine {
        validate_cleanup(
            merge_cleanup_metadata(&staged)?.is_none(),
            &staged,
            CleanupCheck::StagedAbsent,
        )?;
        let identity = StagedQuarantineIdentity {
            staged: quarantine.staged,
            quarantine: quarantine.quarantine,
            stage_token: None,
            sidecar: None,
            holder: None,
        };
        let snapshot = record
            .snapshot
            .as_deref()
            .ok_or_else(|| invalid_cleanup(&record.staging, CleanupCheck::SnapshotPresent))?;
        match reconcile_recorded_snapshot_quarantine(
            &recovery,
            &quarantine.path,
            &identity,
            snapshot,
        )
        .map_err(|error| {
            let moved_root = quarantine.path.join(SNAPSHOT_ROOT_QUARANTINE_NAME);
            let search = ForeignEntrySearch {
                roots: &[recovery.as_path(), moved_root.as_path()],
                snapshot,
                quarantine: Some(quarantine.path.as_path()),
            };
            blocked_by_foreign_entry(
                &search,
                &quarantine.path,
                CleanupCheck::QuarantineRemoved,
                error,
            )
        })? {
            QuarantineReconciliation::Removed => {}
            QuarantineReconciliation::Staged | QuarantineReconciliation::Unrecovered => {
                return Err(invalid_cleanup(&quarantine.path, CleanupCheck::QuarantineRemoved));
            }
        }
    } else {
        let staged_metadata = merge_cleanup_metadata(&staged)?;
        let recovery_metadata = merge_cleanup_metadata(&recovery)?;
        let moved = if staged_metadata.is_some() {
            Some(&staged)
        } else if recovery_metadata.is_some() {
            Some(&recovery)
        } else {
            None
        };
        validate_cleanup(
            !(staged_metadata.is_some() && recovery_metadata.is_some()),
            &staging,
            CleanupCheck::SingleCheckout,
        )?;
        let destination = replay_destination(record.backup.as_ref(), &record.checkout)?;
        let finished =
            !restores_checkout || matches!(destination, ReplayDestination::RestoredBackup(_));
        if let (Some(moved), true) = (moved, finished) {
            let snapshot = record
                .snapshot
                .as_deref()
                .ok_or_else(|| invalid_cleanup(&record.staging, CleanupCheck::SnapshotPresent))?;
            remove_guarded_checkout(moved, record.checkout_identity, snapshot)?;
        } else if let Some(moved) = moved {
            let metadata = std::fs::symlink_metadata(moved)
                .map_err(|error| cleanup_step(moved, CleanupCheck::Metadata, error))?;
            validate_cleanup(metadata.is_dir(), moved, CleanupCheck::Directory)?;
            validate_cleanup(
                (metadata.dev(), metadata.ino()) == record.checkout_identity,
                moved,
                CleanupCheck::CheckoutIdentity,
            )?;
            validate_cleanup(
                clear_finder_metadata_destination(&record.checkout)?,
                &record.checkout,
                CleanupCheck::CheckoutAbsent,
            )?;
            rename_cleanup_checkout(moved, &record.checkout)?;
        }
        if branch_exists {
            let metadata = merge_cleanup_metadata(&record.checkout)?
                .ok_or_else(|| invalid_cleanup(&record.checkout, CleanupCheck::CheckoutPresent))?;
            validate_cleanup(metadata.is_dir(), &record.checkout, CleanupCheck::Directory)?;
            validate_cleanup(
                (metadata.dev(), metadata.ino())
                    == destination.expected_identity(record.checkout_identity),
                &record.checkout,
                CleanupCheck::CheckoutIdentity,
            )?;
            restore_checkout_head(&record)?;
        }
    }
    record_incomplete_merge_cleanup_backup(&mut record)?;
    if let Some(backup) = &record.backup {
        remove_recorded_merge_cleanup_backup(backup, &record.checkout)?;
    }
    finish_merge_cleanup_stage(repo, &staging)
}

#[cfg(unix)]
pub(super) fn remove_recorded_merge_cleanup_backup(
    backup: &MergeCleanupBackupRecord,
    retained: &Path,
) -> io::Result<()> {
    let backup_staging =
        backup.path.parent().ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::Parent))?;
    if merge_cleanup_metadata(backup_staging)?.is_some()
        && let Some(directory_identity) = backup.directory_identity
    {
        if merge_cleanup_metadata(&backup.path)?.is_some() {
            let snapshot = backup
                .snapshot
                .as_ref()
                .ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::BackupSnapshot))?;
            let mut snapshot = snapshot.clone();
            for entry in &mut snapshot {
                entry.refresh_retained_file(&backup.path, retained)?;
            }
            remove_guarded_checkout(
                &backup.path,
                backup
                    .identity
                    .ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::BackupIdentity))?,
                &snapshot,
            )?;
        }
        remove_unrecorded_merge_cleanup_staging(backup_staging, directory_identity)?;
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn cleanup_replay_requires_abandonment(source: &io::Error) -> bool {
    cause_requires_abandonment(source.get_ref().map(|error| error as _))
}

#[cfg(unix)]
fn cause_requires_abandonment(mut cause: Option<&(dyn std::error::Error + 'static)>) -> bool {
    while let Some(error) = cause {
        if let Some(Error::MergeCleanupDiscovery { discovery, .. }) = error.downcast_ref::<Error>()
            && cause_requires_abandonment(Some(discovery))
        {
            return true;
        }
        if matches!(
            error.downcast_ref::<Error>(),
            Some(Error::MergeCleanupEntryChanged { .. })
                | Some(Error::MergeCleanupValidation {
                    check: CleanupCheck::RegistrationMissing
                        | CleanupCheck::CheckoutIdentity
                        | CleanupCheck::BackupDirectoryMatch
                        | CleanupCheck::StagingIdentity,
                    ..
                })
        ) {
            return true;
        }
        cause = error.source();
    }
    false
}

#[cfg(unix)]
pub(super) fn cleanup_recovery_error(path: &Path, source: io::Error) -> Error {
    Error::MergeCleanupRecovery {
        path: path.to_path_buf(),
        check: CleanupCheck::Replay,
        source: source.into(),
    }
}

#[cfg(unix)]
pub(super) fn read_validated_merge_cleanup_intent(
    repo: &Repository,
    common: &Path,
    path: &Path,
) -> io::Result<MergeCleanupStagingIntent> {
    let intent = read_merge_cleanup_intent(path)?;
    let root = validate_merge_cleanup_owner(
        repo,
        common,
        path,
        intent.version,
        &intent.repository_identity,
        &intent.staging,
        true,
    )?;
    if let Some(metadata) = merge_cleanup_metadata(root)? {
        validate_cleanup(metadata.is_dir(), root, CleanupCheck::Directory)?;
    }
    Ok(intent)
}

#[cfg(unix)]
pub(super) fn replay_merge_cleanup_staging_intent(
    repo: &Repository,
    common: &Path,
    path: &Path,
    outcomes: &mut Vec<shared_types::MergeCleanupRecoveryOutcome>,
) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;

    let intent = read_validated_merge_cleanup_intent(repo, common, path)?;
    let staging = &intent.staging;
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    if merge_cleanup_metadata(&merge_cleanup_pointer_path(common, staging)?)?.is_some() {
        return Ok(false);
    }
    let journal = merge_cleanup_journal_path(staging)?;
    if merge_cleanup_metadata(&journal.with_extension(ABANDONED_EXTENSION))?.is_some() {
        outcomes.push(abandon_merge_cleanup_record(repo, path)?);
        return Ok(false);
    }
    validate_cleanup(
        merge_cleanup_metadata(&journal)?.is_none(),
        &journal,
        CleanupCheck::CheckOrphanJournal,
    )?;
    if let Some(metadata) = merge_cleanup_metadata(root)? {
        validate_cleanup(metadata.is_dir(), root, CleanupCheck::Directory)?;
    }
    if let Some(metadata) = merge_cleanup_metadata(staging)? {
        validate_cleanup(metadata.is_dir(), staging, CleanupCheck::Directory)?;
        remove_unrecorded_merge_cleanup_staging(staging, (metadata.dev(), metadata.ino()))?;
    }
    if merge_cleanup_metadata(root)?.is_some() {
        sync_cleanup_directory(root)?;
        remove_merge_cleanup_staging_root_after_replay(root, staging)?;
    }
    remove_merge_cleanup_intent(common, staging)?;
    Ok(true)
}

#[cfg(unix)]
pub(super) fn validate_merge_cleanup_owner<'a>(
    repo: &Repository,
    common: &Path,
    path: &Path,
    version: u8,
    repository_identity: &Path,
    staging: &'a Path,
    intent: bool,
) -> io::Result<&'a Path> {
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    let parent = root.parent().ok_or_else(|| invalid_cleanup(root, CleanupCheck::Parent))?;
    validate_cleanup(version == QUARANTINE_RECORD_VERSION, path, CleanupCheck::Version)?;
    validate_cleanup(repository_identity == common, path, CleanupCheck::Repository)?;
    let (expected, check) = if intent {
        (merge_cleanup_intent_path(common, staging)?, CleanupCheck::CheckIntentPath)
    } else {
        (merge_cleanup_pointer_path(common, staging)?, CleanupCheck::CheckPointerPath)
    };
    validate_cleanup(expected == path, path, check)?;
    validate_cleanup(
        merge_cleanup_staging_root(repo, parent)? == root,
        root,
        CleanupCheck::CheckStagingRoot,
    )?;
    merge_cleanup_journal_temporary_prefix(staging)?;
    Ok(root)
}

#[cfg(unix)]
pub(super) fn replay_merge_cleanup_pointer(
    repo: &Repository,
    common: &Path,
    path: &Path,
    scope: &mut PendingMergeCleanupScope,
    outcomes: &mut Vec<shared_types::MergeCleanupRecoveryOutcome>,
) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;

    let pointer = read_merge_cleanup_pointer(path)?;
    let staging = &pointer.staging;
    let root = validate_merge_cleanup_owner(
        repo,
        common,
        path,
        pointer.version,
        &pointer.repository_identity,
        staging,
        false,
    )?;
    if let Some(metadata) = merge_cleanup_metadata(root)? {
        validate_cleanup(metadata.is_dir(), root, CleanupCheck::Directory)?;
    }
    let journal = merge_cleanup_journal_path(staging)?;
    if merge_cleanup_metadata(&journal.with_extension(ABANDONED_EXTENSION))?.is_some() {
        outcomes.push(abandon_merge_cleanup_record(repo, path)?);
        return Ok(false);
    }
    if merge_cleanup_metadata(&journal)?.is_some() {
        replay_merge_cleanup_record(repo, root, &journal, &pointer, scope)?;
        return Ok(true);
    }
    if let Some(metadata) = merge_cleanup_metadata(staging)? {
        validate_cleanup(metadata.is_dir(), staging, CleanupCheck::Directory)?;
        validate_cleanup(
            (metadata.dev(), metadata.ino()) == pointer.staging_identity,
            staging,
            CleanupCheck::JournallessStagingIdentity,
        )?;
        remove_unrecorded_merge_cleanup_staging(staging, pointer.staging_identity)?;
    }
    if merge_cleanup_metadata(root)?.is_some() {
        sync_cleanup_directory(root)?;
        remove_merge_cleanup_staging_root_after_replay(root, staging)?;
    }
    std::fs::remove_file(path)
        .map_err(|error| cleanup_step(path, CleanupCheck::FileRemoval, error))?;
    sync_cleanup_directory(common)?;
    remove_merge_cleanup_intent(common, staging)?;
    Ok(true)
}

#[cfg(unix)]
pub(super) fn checkout_registered(repo: &Repository, checkout: &Path) -> io::Result<bool> {
    Ok(find_registration(repo, checkout).map_err(io::Error::other)?.is_some())
}

#[cfg(unix)]
pub(super) fn bind_merge_cleanup_scope(
    repo: &Repository,
    record: &MergeCleanupQuarantineRecord,
    scope: &mut PendingMergeCleanupScope,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let checkout = record
        .checkout
        .to_str()
        .ok_or_else(|| invalid_cleanup(&record.checkout, CleanupCheck::Registration))?;
    if cleanup_record_orphaned(repo, record)? {
        return Err(invalid_cleanup(&record.checkout, CleanupCheck::Orphaned));
    }
    let registration = registered_worktree(repo, checkout).map_err(|error| {
        cleanup_step(&record.checkout, CleanupCheck::Registration, io::Error::other(error))
    })?;
    let name = registration
        .name()
        .map_err(|error| {
            cleanup_step(&record.checkout, CleanupCheck::Registration, io::Error::other(error))
        })?
        .ok_or_else(|| invalid_cleanup(&record.checkout, CleanupCheck::Registration))?;
    let admin = repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(name);
    let metadata = merge_cleanup_metadata(&admin)?
        .ok_or_else(|| invalid_cleanup(&admin, CleanupCheck::Registration))?;
    validate_cleanup(metadata.is_dir(), &admin, CleanupCheck::Registration)?;
    let admin_link = admin.join(WORKTREE_ADMIN_GITDIR);
    let metadata = merge_cleanup_metadata(&admin_link)?
        .ok_or_else(|| invalid_cleanup(&admin_link, CleanupCheck::Registration))?;
    validate_cleanup(metadata.is_file(), &admin_link, CleanupCheck::Registration)?;
    let reservation_reference =
        crate::checkout_reservations::head_reference(repo.commondir(), name).map_err(|error| {
            cleanup_step(
                &admin.join(HEAD_REFERENCE),
                CleanupCheck::BranchIdentity,
                io::Error::other(error),
            )
        })?;
    for candidate in record.checkout_candidates() {
        let Some(metadata) = merge_cleanup_metadata(&candidate)? else {
            continue;
        };
        let identity = (metadata.dev(), metadata.ino());
        let owned = identity == record.checkout_identity
            || record.backup.as_ref().is_some_and(|backup| {
                (candidate == record.checkout || candidate == backup.path)
                    && backup.identity == Some(identity)
            });
        if !metadata.is_dir() || !owned {
            continue;
        }
        let gitlink = candidate.join(CHECKOUT_GITLINK);
        let metadata = merge_cleanup_metadata(&gitlink)?
            .ok_or_else(|| invalid_cleanup(&gitlink, CleanupCheck::Gitlink))?;
        validate_cleanup(metadata.is_file(), &gitlink, CleanupCheck::Gitlink)?;
        let linked = open_repository_path(&candidate).map_err(|error| {
            cleanup_step(&gitlink, CleanupCheck::Gitlink, io::Error::other(error))
        })?;
        let actual_admin = linked
            .path()
            .canonicalize()
            .map_err(|error| cleanup_step(linked.path(), CleanupCheck::Canonicalize, error))?;
        let expected_admin = admin
            .canonicalize()
            .map_err(|error| cleanup_step(&admin, CleanupCheck::Canonicalize, error))?;
        validate_cleanup(actual_admin == expected_admin, &gitlink, CleanupCheck::Gitlink)?;
        validate_cleanup(
            merge_cleanup_identity(&linked)? == merge_cleanup_identity(repo)?,
            &gitlink,
            CleanupCheck::Repository,
        )?;
        let head = linked.head().map_err(|error| {
            cleanup_step(&admin, CleanupCheck::BranchIdentity, io::Error::other(error))
        })?;
        scope.branch_ref = if head.is_branch() {
            let branch = head.name().map_err(|error| {
                cleanup_step(&admin, CleanupCheck::BranchIdentity, io::Error::other(error))
            })?;
            validate_cleanup(
                branch == record.branch_ref && reservation_reference.as_deref() == Some(branch),
                &admin,
                CleanupCheck::BranchIdentity,
            )?;
            Some(branch.to_owned())
        } else {
            validate_cleanup(
                reservation_reference.is_none(),
                &admin,
                CleanupCheck::BranchIdentity,
            )?;
            let branch = repo.find_reference(&record.branch_ref).map_err(|error| {
                cleanup_step(&admin, CleanupCheck::BranchLookup, io::Error::other(error))
            })?;
            let target = head
                .target()
                .ok_or_else(|| invalid_cleanup(&admin, CleanupCheck::BranchIdentity))?;
            validate_cleanup(
                branch.target() == Some(target),
                &admin,
                CleanupCheck::BranchIdentity,
            )?;
            let branch_name = record
                .branch_ref
                .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
                .ok_or_else(|| invalid_cleanup(&admin, CleanupCheck::DetachProvenance))?;
            let reflog = linked.reflog(HEAD_REFERENCE).map_err(|error| {
                cleanup_step(&admin, CleanupCheck::DetachProvenance, io::Error::other(error))
            })?;
            let detach = reflog
                .get(0)
                .ok_or_else(|| invalid_cleanup(&admin, CleanupCheck::DetachProvenance))?;
            let expected = format!(
                "{HEAD_DETACH_REFLOG_PREFIX}{branch_name}{HEAD_DETACH_REFLOG_SEPARATOR}{target}"
            );
            validate_cleanup(
                detach.id_old() == target
                    && detach.id_new() == target
                    && detach.message_bytes() == Some(expected.as_bytes()),
                &admin,
                CleanupCheck::DetachProvenance,
            )?;
            scope.claimed_branch_ref = Some(record.branch_ref.clone());
            None
        };
        return Ok(());
    }
    Err(invalid_cleanup(&record.checkout, CleanupCheck::CheckoutIdentity))
}

#[cfg(unix)]
fn validate_pruned_merge_cleanup_backup(
    repo: &Repository,
    backup: &MergeCleanupBackupRecord,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let Some(metadata) = merge_cleanup_metadata(&backup.path)? else {
        return Ok(());
    };
    validate_cleanup(metadata.is_dir(), &backup.path, CleanupCheck::Directory)?;
    validate_cleanup(
        backup.identity == Some((metadata.dev(), metadata.ino())),
        &backup.path,
        CleanupCheck::CheckoutIdentity,
    )?;
    validate_pruned_cleanup_gitlink(repo, &backup.path)
}

#[cfg(unix)]
pub(super) fn validate_pruned_cleanup_gitlink(
    repo: &Repository,
    checkout: &Path,
) -> io::Result<()> {
    let gitlink = checkout.join(CHECKOUT_GITLINK);
    if merge_cleanup_metadata(&gitlink)?.is_none() {
        return Ok(());
    }
    let bytes = read_merge_cleanup_bytes(&gitlink, MAX_GITLINK_BYTES)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|error| cleanup_step(&gitlink, CleanupCheck::Gitlink, io::Error::other(error)))?;
    let target = text
        .trim_end_matches(['\r', '\n'])
        .strip_prefix(GITLINK_PREFIX)
        .ok_or_else(|| invalid_cleanup(&gitlink, CleanupCheck::Gitlink))?;
    let admin = Path::new(target);
    validate_cleanup(
        admin.is_absolute()
            && admin.components().all(|component| {
                matches!(component, std::path::Component::RootDir | std::path::Component::Normal(_))
            }),
        &gitlink,
        CleanupCheck::Gitlink,
    )?;
    let parent = admin.parent().ok_or_else(|| invalid_cleanup(&gitlink, CleanupCheck::Gitlink))?;
    let expected_parent = merge_cleanup_identity(repo)?.join(WORKTREE_ADMIN_DIRECTORY);
    let parent = parent
        .canonicalize()
        .map_err(|error| cleanup_step(parent, CleanupCheck::Canonicalize, error))?;
    validate_cleanup(parent == expected_parent, &gitlink, CleanupCheck::Gitlink)?;
    validate_cleanup(
        merge_cleanup_metadata(admin)?.is_none(),
        admin,
        CleanupCheck::RegistrationAbsent,
    )
}

#[cfg(unix)]
pub(super) fn is_prune_snapshot_name(name: &[u8]) -> bool {
    name.strip_prefix(STAGING_PREFIX.as_bytes()).is_some_and(|suffix| {
        suffix.len() == SNAPSHOT_DIRECTORY_SUFFIX_LENGTH
            && suffix.iter().all(u8::is_ascii_alphanumeric)
    })
}

#[cfg(unix)]
fn directories_match(left: &Path, right: &Path) -> io::Result<bool> {
    let mut pending = vec![(left.to_path_buf(), right.to_path_buf())];
    while let Some((left, right)) = pending.pop() {
        let mut names = std::fs::read_dir(&left)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        let mut other = std::fs::read_dir(&right)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        names.sort();
        other.sort();
        if names != other {
            return Ok(false);
        }
        for name in names {
            let (left, right) = (left.join(&name), right.join(&name));
            let (left_metadata, right_metadata) =
                (std::fs::symlink_metadata(&left)?, std::fs::symlink_metadata(&right)?);
            if left_metadata.is_dir() && right_metadata.is_dir() {
                pending.push((left, right));
            } else if left_metadata.is_file() && right_metadata.is_file() {
                if std::fs::read(&left)? != std::fs::read(&right)? {
                    return Ok(false);
                }
            } else {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

#[cfg(unix)]
fn restored_admin_matches(common: &Path, saved: &Path) -> io::Result<bool> {
    let admin_root = common.join(WORKTREE_ADMIN_DIRECTORY);
    let Some(names) = sorted_directory_names(&admin_root)
        .map_err(|error| cleanup_step(&admin_root, CleanupCheck::DirectoryRead, error))?
    else {
        return Ok(false);
    };
    for name in names {
        let admin = admin_root.join(name);
        let present = merge_cleanup_metadata(&admin)?.is_some_and(|metadata| metadata.is_dir());
        if present && directories_match(saved, &admin)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(unix)]
fn snapshot_text(path: &Path, limit: u64) -> io::Result<String> {
    String::from_utf8(read_merge_cleanup_bytes(path, limit)?)
        .map_err(|error| cleanup_step(path, CleanupCheck::RecordRead, io::Error::other(error)))
}

#[cfg(unix)]
pub(super) fn sweep_prune_snapshot(
    repo: &Repository,
    common: &Path,
    snapshot: &Path,
    recovery: &MergeCleanupRecovery,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let Some(metadata) = merge_cleanup_metadata(snapshot)? else {
        return Ok(());
    };
    let saved = snapshot.join(ADMIN_SNAPSHOT);
    let names = sorted_directory_names(snapshot)?
        .ok_or_else(|| invalid_cleanup(snapshot, CleanupCheck::Directory))?;
    validate_cleanup(
        metadata.is_dir()
            && names == [std::ffi::OsString::from(ADMIN_SNAPSHOT)]
            && merge_cleanup_metadata(&saved)?.is_some_and(|saved| saved.is_dir()),
        snapshot,
        CleanupCheck::SnapshotUnmatched,
    )?;
    if restored_admin_matches(common, &saved)? {
        return std::fs::remove_dir_all(snapshot)
            .map_err(|error| cleanup_step(snapshot, CleanupCheck::StagingRemoval, error));
    }
    let parent_metadata = std::fs::symlink_metadata(common)?;
    let identity = (metadata.dev(), metadata.ino());
    let name = snapshot
        .file_name()
        .and_then(std::ffi::OsStr::to_str)
        .ok_or_else(|| invalid_cleanup(snapshot, CleanupCheck::Utf8Name))?;
    let entries = record_staged_checkout_snapshot(
        common,
        name,
        (parent_metadata.dev(), parent_metadata.ino()),
        identity,
    )?;
    for entry in &entries {
        let relative = entry.relative.strip_prefix(ADMIN_SNAPSHOT).map_err(|error| {
            cleanup_step(snapshot, CleanupCheck::SnapshotUnmatched, io::Error::other(error))
        })?;
        let allowed = match (relative.to_str(), &entry.kind) {
            (
                Some(
                    HEAD_REFERENCE
                    | ADMIN_INDEX
                    | ADMIN_COMMONDIR
                    | WORKTREE_ADMIN_GITDIR
                    | ADMIN_HEAD_LOG,
                ),
                SnapshotKind::File,
            )
            | (Some(ADMIN_LOGS | ADMIN_REFS), SnapshotKind::Directory) => true,
            (Some(name), SnapshotKind::File) => ADMIN_DISPOSABLE_FILES.contains(&name),
            _ => relative.as_os_str().is_empty() && matches!(entry.kind, SnapshotKind::Directory),
        };
        let check = if relative == Path::new(ADMIN_LOCKED) {
            CleanupCheck::SnapshotLocked
        } else {
            CleanupCheck::SnapshotMetadata
        };
        validate_cleanup(allowed, &snapshot.join(&entry.relative), check)?;
    }
    let common_link = saved.join(ADMIN_COMMONDIR);
    let linked_common =
        saved.join(snapshot_text(&common_link, MAX_RECORD_BYTES)?.trim_end_matches(['\r', '\n']));
    validate_cleanup(
        linked_common.canonicalize()? == common,
        &common_link,
        CleanupCheck::Repository,
    )?;
    let gitdir = saved.join(WORKTREE_ADMIN_GITDIR);
    let target = snapshot_text(&gitdir, MAX_RECORD_BYTES)?;
    let target = Path::new(target.trim_end_matches(['\r', '\n']));
    validate_cleanup(
        target.is_absolute()
            && target.file_name().is_some_and(|name| name == WORKTREE_GIT_METADATA)
            && target.components().all(|component| {
                matches!(component, std::path::Component::RootDir | std::path::Component::Normal(_))
            }),
        &gitdir,
        CleanupCheck::Gitlink,
    )?;
    let checkout = target.parent().ok_or_else(|| invalid_cleanup(&gitdir, CleanupCheck::Parent))?;
    let reserved = recovery
        .reserves_checkout(checkout)
        .map_err(|error| cleanup_step(checkout, CleanupCheck::Replay, io::Error::other(error)))?;
    validate_cleanup(!reserved, checkout, CleanupCheck::Replay)?;
    validate_cleanup(
        merge_cleanup_metadata(checkout)?.is_none(),
        checkout,
        CleanupCheck::SnapshotCheckout,
    )?;
    let admin_root = common.join(WORKTREE_ADMIN_DIRECTORY);
    if let Some(names) = sorted_directory_names(&admin_root)? {
        for name in names {
            let admin = admin_root.join(name);
            validate_cleanup(
                merge_cleanup_metadata(&admin)?.is_some_and(|metadata| metadata.is_dir()),
                &admin,
                CleanupCheck::SnapshotRegistration,
            )?;
            let live_target = snapshot_text(&admin.join(WORKTREE_ADMIN_GITDIR), MAX_RECORD_BYTES)?;
            let live_target = admin.join(live_target.trim_end_matches(['\r', '\n']));
            validate_cleanup(
                live_target.file_name().is_some_and(|name| name == WORKTREE_GIT_METADATA),
                &admin,
                CleanupCheck::SnapshotRegistration,
            )?;
            let live_checkout = live_target
                .parent()
                .ok_or_else(|| invalid_cleanup(&admin, CleanupCheck::SnapshotRegistration))?;
            let aliases = names_same_checkout(live_checkout, checkout).map_err(|error| {
                cleanup_step(&admin, CleanupCheck::SnapshotRegistration, io::Error::other(error))
            })?;
            validate_cleanup(
                live_checkout != checkout && !aliases,
                &admin,
                CleanupCheck::SnapshotRegistration,
            )?;
        }
    }
    let head_path = saved.join(HEAD_REFERENCE);
    let head = snapshot_text(&head_path, MAX_RECORD_BYTES)?;
    let head = head.trim_end_matches(['\r', '\n']);
    let logged;
    let recorded = if let Some(reference) = head.strip_prefix(SYMBOLIC_HEAD_PREFIX) {
        validate_cleanup(
            reference.starts_with(LOCAL_BRANCH_REF_PREFIX),
            &head_path,
            CleanupCheck::LocalBranch,
        )?;
        logged = snapshot_text(&saved.join(ADMIN_HEAD_LOG), MAX_HEAD_LOG_BYTES)?;
        logged
            .lines()
            .last()
            .and_then(|line| line.split_whitespace().nth(1))
            .ok_or_else(|| invalid_cleanup(&head_path, CleanupCheck::SnapshotHead))?
    } else {
        head
    };
    let oid = Oid::from_str_ext(recorded, repo.object_format()).map_err(|error| {
        cleanup_step(&head_path, CleanupCheck::SnapshotHead, io::Error::other(error))
    })?;
    validate_cleanup(
        recorded.len() == oid.to_string().len(),
        &head_path,
        CleanupCheck::SnapshotHead,
    )?;
    let git_failure =
        |error| cleanup_step(&saved, CleanupCheck::SnapshotHead, io::Error::other(error));
    let tree = repo.find_commit(oid).map_err(git_failure)?.tree().map_err(git_failure)?;
    let index =
        Index::open_ext(&saved.join(ADMIN_INDEX), repo.object_format()).map_err(|error| {
            cleanup_step(
                &saved.join(ADMIN_INDEX),
                CleanupCheck::SnapshotIndex,
                io::Error::other(error),
            )
        })?;
    validate_cleanup(
        !index.has_conflicts()
            && index.iter().all(|entry| {
                entry.flags_extended & IndexEntryExtendedFlag::INTENT_TO_ADD.bits() == 0
            })
            && repo
                .diff_tree_to_index(Some(&tree), Some(&index), None)
                .map_err(git_failure)?
                .deltas()
                .len()
                == 0,
        &saved.join(ADMIN_INDEX),
        CleanupCheck::SnapshotIndex,
    )?;
    let mut reachable = false;
    for branch in repo.branches(None).map_err(git_failure)? {
        let (branch, _) = branch.map_err(git_failure)?;
        if branch.get().kind() != Some(git2::ReferenceType::Direct) {
            continue;
        }
        let tip = branch.get().peel_to_commit().map_err(git_failure)?.id();
        if tip == oid || repo.graph_descendant_of(tip, oid).map_err(git_failure)? {
            reachable = true;
            break;
        }
    }
    validate_cleanup(reachable, &head_path, CleanupCheck::SnapshotHeadUnreachable)?;
    remove_guarded_checkout(snapshot, identity, &entries)?;
    sync_cleanup_directory(common)?;
    Ok(())
}
