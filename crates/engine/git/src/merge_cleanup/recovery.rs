use super::*;

#[cfg(unix)]
pub(super) fn cleanup_record_orphaned(
    repo: &Repository,
    record: &MergeCleanupQuarantineRecord,
) -> io::Result<bool> {
    if checkout_registered(repo, &record.checkout)? {
        return Ok(false);
    }
    for candidate in record.checkout_candidates() {
        if merge_cleanup_metadata(&candidate)?.is_some() {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(unix)]
fn discard_orphaned_cleanup(
    common: &Path,
    record: &MergeCleanupQuarantineRecord,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let staging = &record.staging;
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    if let Some(metadata) = merge_cleanup_metadata(staging)? {
        validate_cleanup(metadata.is_dir(), staging, CleanupCheck::Directory)?;
        remove_unrecorded_merge_cleanup_staging(staging, (metadata.dev(), metadata.ino()))?;
    }
    for path in [merge_cleanup_journal_path(staging)?, merge_cleanup_pointer_path(common, staging)?]
    {
        if merge_cleanup_metadata(&path)?.is_some() {
            std::fs::remove_file(&path)
                .map_err(|error| cleanup_step(&path, CleanupCheck::FileRemoval, error))?;
        }
    }
    if merge_cleanup_metadata(root)?.is_some() {
        sync_cleanup_directory(root)?;
        remove_merge_cleanup_staging_root_after_replay(root, staging)?;
    }
    sync_cleanup_directory(common)?;
    remove_merge_cleanup_intent(common, staging)
}

#[cfg(unix)]
pub(super) fn discover_merge_cleanup_scope(
    repo: &Repository,
    common: &Path,
    intent_path: &Path,
) -> io::Result<DiscoveredCleanup> {
    if merge_cleanup_metadata(intent_path)?.is_none() {
        return Ok(DiscoveredCleanup::Scope(PendingMergeCleanupScope::default()));
    }
    let intent = read_validated_merge_cleanup_intent(repo, common, intent_path)?;
    let staging = &intent.staging;
    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    let journal = merge_cleanup_journal_path(staging)?;
    if merge_cleanup_metadata(&journal)?.is_none()
        && merge_cleanup_metadata(&merge_cleanup_pointer_path(common, staging)?)?.is_none()
        && merge_cleanup_metadata(&journal.with_extension(ABANDONED_EXTENSION))?.is_none()
    {
        return Ok(DiscoveredCleanup::Unpublished);
    }
    let record = read_merge_cleanup_journal(&journal)?;
    let pointer = MergeCleanupJournalPointer {
        version: intent.version,
        repository_identity: intent.repository_identity,
        staging: staging.clone(),
        staging_identity: record.staging_identity,
    };
    let mut scope = validate_merge_cleanup_scope(repo, root, &journal, &pointer, &record)?;
    if let Err(source) = validate_merge_cleanup_directories(&record) {
        if !cleanup_replay_requires_abandonment(&source) {
            return Err(source);
        }
        scope.validated = false;
        scope.named = true;
        return Ok(DiscoveredCleanup::Blocked(scope, source));
    }
    if cleanup_record_orphaned(repo, &record)? {
        return Ok(DiscoveredCleanup::Orphaned(Box::new(record)));
    }
    if checkout_registered(repo, &record.checkout)? {
        bind_merge_cleanup_scope(repo, &record, &mut scope)?;
    } else {
        for checkout in record.checkout_candidates() {
            validate_pruned_cleanup_gitlink(repo, &checkout)?;
        }
    }
    Ok(DiscoveredCleanup::Scope(scope))
}

#[cfg(unix)]
fn scan_merge_cleanup_records(common: &Path) -> Result<CleanupRecordPaths, Error> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let entries = std::fs::read_dir(common).map_err(|source| {
        cleanup_recovery_error(common, cleanup_step(common, CleanupCheck::DirectoryRead, source))
    })?;
    let mut paths = Vec::new();
    let mut stale_snapshots = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| {
            cleanup_recovery_error(
                common,
                cleanup_step(common, CleanupCheck::DirectoryRead, source),
            )
        })?;
        let name = entry.file_name();
        let bytes = name.as_bytes();
        if is_prune_snapshot_name(bytes) {
            stale_snapshots.push(entry.path());
            continue;
        }
        if bytes.ends_with(JOURNAL_SUFFIX.as_bytes()) {
            if bytes.starts_with(JOURNAL_POINTER_PREFIX.as_bytes()) {
                let suffix = &bytes[JOURNAL_POINTER_PREFIX.len()..];
                let mut intent_name = std::ffi::OsString::from(STAGING_INTENT_PREFIX);
                intent_name.push(std::ffi::OsString::from_vec(suffix.to_vec()));
                paths.push(CleanupRecordPath {
                    path: entry.path(),
                    intent: Some(common.join(intent_name)),
                });
            } else if bytes.starts_with(STAGING_INTENT_PREFIX.as_bytes()) {
                paths.push(CleanupRecordPath { path: entry.path(), intent: None });
            }
        }
    }
    let published_intents = paths
        .iter()
        .filter_map(|record| record.intent.clone())
        .collect::<std::collections::BTreeSet<_>>();
    paths.retain(|record| record.intent.is_some() || !published_intents.contains(&record.path));
    paths.sort();
    Ok((paths, stale_snapshots))
}

#[cfg(unix)]
pub(crate) fn replay_merge_cleanup_quarantines(
    repo: &Repository,
) -> Result<MergeCleanupRecovery, Error> {
    collect_merge_cleanup_recovery(repo, true)
}

#[cfg(unix)]
pub(crate) fn collect_merge_cleanup_recovery(
    repo: &Repository,
    replay_records: bool,
) -> Result<MergeCleanupRecovery, Error> {
    let common = merge_cleanup_identity(repo)
        .map_err(|source| cleanup_recovery_error(repo.commondir(), source))?;
    let (paths, stale_snapshots) = scan_merge_cleanup_records(&common)?;
    let mut recovery = MergeCleanupRecovery::default();
    for record in paths {
        let path = &record.path;
        let intent_path = match &record.intent {
            Some(intent) => intent,
            None => path,
        };
        let mut scope = PendingMergeCleanupScope::default();
        let mut replay = (|| {
            if !replay_records {
                return Err(invalid_cleanup(path, CleanupCheck::Replay));
            }
            if merge_cleanup_metadata(path)?.is_none() {
                return Ok(false);
            }
            match &record.intent {
                None => {
                    replay_merge_cleanup_staging_intent(repo, &common, path, &mut recovery.outcomes)
                }
                Some(_) => replay_merge_cleanup_pointer(
                    repo,
                    &common,
                    path,
                    &mut scope,
                    &mut recovery.outcomes,
                ),
            }
        })();
        if replay.is_err() && !scope.validated {
            match discover_merge_cleanup_scope(repo, &common, intent_path) {
                Ok(DiscoveredCleanup::Unpublished) => {
                    if !replay_records {
                        continue;
                    }
                }
                Ok(DiscoveredCleanup::Scope(discovered)) => scope = discovered,
                Ok(DiscoveredCleanup::Blocked(discovered, source)) => {
                    scope = discovered;
                    replay = Err(source);
                }
                Ok(DiscoveredCleanup::Orphaned(record)) => {
                    replay = if replay_records {
                        discard_orphaned_cleanup(&common, &record).map(|()| true)
                    } else {
                        scope.named = true;
                        Err(invalid_cleanup(path, CleanupCheck::CheckOrphanJournal))
                    };
                }
                Err(source) if !replay_records => {
                    replay = Err(cleanup_step(intent_path, CleanupCheck::ScopeDiscovery, source));
                }
                Err(source) => {
                    replay = replay.map_err(|replay| {
                        io::Error::new(
                            replay.kind(),
                            Error::MergeCleanupDiscovery {
                                replay: replay.into(),
                                discovery: cleanup_step(
                                    intent_path,
                                    CleanupCheck::ScopeDiscovery,
                                    source,
                                )
                                .into(),
                            },
                        )
                    });
                }
            }
        }
        recovery.record(repo, path, scope, replay);
    }
    for snapshot in stale_snapshots {
        let swept = if replay_records {
            sweep_prune_snapshot(repo, &common, &snapshot, &recovery).map(|()| true)
        } else {
            Err(invalid_cleanup(&snapshot, CleanupCheck::Replay))
        };
        let unblocking = PendingMergeCleanupScope { named: true, ..Default::default() };
        recovery.record(repo, &snapshot, unblocking, swept);
    }
    Ok(recovery)
}

pub fn abandon_merge_cleanup(
    repo_path: &str,
    pointer: &Path,
) -> Result<shared_types::MergeCleanupRecoveryOutcome, Error> {
    #[cfg(unix)]
    {
        let repo = open_repository(repo_path)?;
        let _lease = crate::checkout_reservations::lock(repo_path)?;
        abandon_merge_cleanup_record(&repo, pointer)
            .map_err(|source| cleanup_recovery_error(pointer, source))
    }
    #[cfg(not(unix))]
    {
        let _ = (repo_path, pointer);
        Err(Error::MergeCleanupAbandonUnsupported)
    }
}

#[cfg(unix)]
pub(super) fn abandon_merge_cleanup_record(
    repo: &Repository,
    pointer_path: &Path,
) -> io::Result<shared_types::MergeCleanupRecoveryOutcome> {
    let common = merge_cleanup_identity(repo)?;
    let intent = pointer_path
        .file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(STAGING_INTENT_PREFIX.as_bytes()));
    let pointer = if intent {
        let owner = read_validated_merge_cleanup_intent(repo, &common, pointer_path)?;
        let journal = merge_cleanup_journal_path(&owner.staging)?;
        let archive = journal.with_extension(ABANDONED_EXTENSION);
        let source = if merge_cleanup_metadata(&archive)?.is_some() { &archive } else { &journal };
        let record = read_merge_cleanup_journal(source)?;
        MergeCleanupJournalPointer {
            version: owner.version,
            repository_identity: owner.repository_identity,
            staging: owner.staging,
            staging_identity: record.staging_identity,
        }
    } else {
        read_merge_cleanup_pointer(pointer_path)?
    };
    let staging = &pointer.staging;
    let root = validate_merge_cleanup_owner(
        repo,
        &common,
        pointer_path,
        pointer.version,
        &pointer.repository_identity,
        staging,
        intent,
    )?;
    let metadata = std::fs::symlink_metadata(root)
        .map_err(|error| cleanup_step(root, CleanupCheck::Metadata, error))?;
    validate_cleanup(metadata.is_dir(), root, CleanupCheck::Directory)?;
    let journal = merge_cleanup_journal_path(staging)?;
    let archive = journal.with_extension(ABANDONED_EXTENSION);
    let source = if merge_cleanup_metadata(&archive)?.is_some() { &archive } else { &journal };
    let record = read_merge_cleanup_journal(source)?;
    validate_cleanup(record.version == QUARANTINE_RECORD_VERSION, source, CleanupCheck::Version)?;
    validate_merge_cleanup_scope(repo, root, &journal, &pointer, &record)?;
    if source == &journal {
        std::fs::hard_link(&journal, &archive)
            .map_err(|error| cleanup_step(&archive, CleanupCheck::RecordPublish, error))?;
        sync_cleanup_directory(root)?;
    }
    if merge_cleanup_metadata(&journal)?.is_some() {
        use std::os::unix::fs::MetadataExt;
        let active = std::fs::symlink_metadata(&journal)?;
        let archived = std::fs::symlink_metadata(&archive)?;
        validate_cleanup(
            active.is_file() && (active.dev(), active.ino()) == (archived.dev(), archived.ino()),
            &archive,
            CleanupCheck::ArchiveIdentity,
        )?;
        std::fs::remove_file(&journal)
            .map_err(|error| cleanup_step(&journal, CleanupCheck::FileRemoval, error))?;
        sync_cleanup_directory(root)?;
    }
    remove_merge_cleanup_intent(&common, staging)?;
    if !intent {
        std::fs::remove_file(pointer_path)
            .map_err(|error| cleanup_step(pointer_path, CleanupCheck::FileRemoval, error))?;
    }
    sync_cleanup_directory(&common)?;
    let mut detail = format!(
        "{RECOVERY_RETAINED}: {}; {}; {}",
        staging.display(),
        record.checkout.display(),
        archive.display()
    );
    if let Some(backup) = &record.backup {
        detail.push_str(&format!("; {}", backup.path.display()));
    }
    Ok(shared_types::MergeCleanupRecoveryOutcome {
        path: pointer_path.to_string_lossy().into_owned(),
        status: shared_types::StagedPathStatus::Completed,
        error_code: None,
        detail: Some(detail),
        recovery_command: Vec::new(),
    })
}
