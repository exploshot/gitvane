use super::*;

#[cfg(unix)]
pub fn stage_merge_cleanup_worktree_with(
    repo: &Repository,
    path: &str,
    branch_name: &str,
    branch_ref: &str,
) -> Result<PathBuf, Error> {
    let checkout = Path::new(path);
    validate_linked_worktree_for_stage(checkout, branch_name)?;
    let parent = checkout.parent().ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    let root = merge_cleanup_staging_root(repo, parent).map_err(cleanup_git_error)?;
    let common = merge_cleanup_identity(repo).map_err(cleanup_git_error)?;
    let mut nonce = [0_u8; STAGING_NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(cleanup_git_error)?;
    let staging = root.join(format!("{STAGING_PREFIX}{:032x}", u128::from_ne_bytes(nonce)));
    let intent = MergeCleanupStagingIntent {
        version: QUARANTINE_RECORD_VERSION,
        repository_identity: common.clone(),
        staging: staging.clone(),
    };
    write_merge_cleanup_intent(&intent).map_err(cleanup_git_error)?;
    create_merge_cleanup_staging_root(&root).map_err(cleanup_git_error)?;
    std::fs::create_dir(&staging)
        .and_then(|()| std::fs::File::open(&root)?.sync_all())
        .map_err(cleanup_git_error)?;
    let checkout_metadata = std::fs::symlink_metadata(checkout).map_err(cleanup_git_error)?;
    let staging_metadata = std::fs::symlink_metadata(&staging).map_err(cleanup_git_error)?;
    use std::os::unix::fs::MetadataExt;
    let checkout_name =
        checkout.file_name().ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    let record = MergeCleanupQuarantineRecord {
        version: QUARANTINE_RECORD_VERSION,
        repository_identity: common,
        staging: staging.clone(),
        staging_identity: (staging_metadata.dev(), staging_metadata.ino()),
        checkout: parent.canonicalize().map_err(cleanup_git_error)?.join(checkout_name),
        checkout_identity: (checkout_metadata.dev(), checkout_metadata.ino()),
        branch_ref: branch_ref.to_owned(),
        backup: None,
        quarantine: None,
        snapshot: None,
    };
    write_merge_cleanup_pointer(&record).map_err(cleanup_git_error)?;
    write_merge_cleanup_journal(&staging, &record, false).map_err(cleanup_git_error)?;
    std::fs::File::open(&root)
        .and_then(|directory| directory.sync_all())
        .map_err(cleanup_git_error)?;
    let staged = staging.join(STAGED_CHECKOUT);
    std::fs::rename(checkout, &staged).map_err(cleanup_git_error)?;
    Ok(staged)
}

#[cfg(not(unix))]
pub(super) fn stage_linked_worktree(path: &str, branch_name: &str) -> Result<PathBuf, Error> {
    let checkout = Path::new(path);
    validate_linked_worktree_for_stage(checkout, branch_name)?;
    let parent = checkout.parent().ok_or_else(|| refused(branch_name, OPERATION_ACTIVE))?;
    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(parent)
        .map_err(cleanup_git_error)?
        .keep();
    let staged = staging.join(STAGED_CHECKOUT);
    std::fs::rename(checkout, &staged).map_err(cleanup_git_error)?;
    Ok(staged)
}

#[cfg(target_os = "macos")]
pub(super) fn path_is_immutable(metadata: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    metadata.st_flags() & (libc::UF_IMMUTABLE | libc::SF_IMMUTABLE) != 0
}

#[cfg(not(target_os = "macos"))]
pub(super) fn path_is_immutable(_metadata: &std::fs::Metadata) -> bool {
    false
}

pub(super) fn link_checkout(source: &Path, target: &Path) -> Result<Vec<SnapshotEntry>, Error> {
    std::fs::create_dir(target).map_err(cleanup_git_error)?;
    let root = source.to_path_buf();
    let mut directories = vec![(source.to_path_buf(), target.to_path_buf())];
    let mut permissions = Vec::new();
    let mut entries = Vec::new();
    while let Some((source, target)) = directories.pop() {
        let metadata = std::fs::metadata(&source).map_err(cleanup_git_error)?;
        permissions.push((target.clone(), metadata.permissions()));
        for entry in std::fs::read_dir(&source).map_err(cleanup_git_error)? {
            let entry = entry.map_err(cleanup_git_error)?;
            let input = entry.path();
            let output = target.join(entry.file_name());
            let relative = input.strip_prefix(&root).map_err(cleanup_git_error)?;
            let metadata = std::fs::symlink_metadata(&input).map_err(cleanup_git_error)?;
            if metadata.is_dir() {
                entries.push(SnapshotEntry::new(relative.to_path_buf(), SnapshotKind::Directory));
                std::fs::create_dir(&output).map_err(cleanup_git_error)?;
                directories.push((input, output));
            } else if metadata.is_file() {
                entries.push(SnapshotEntry::new(relative.to_path_buf(), SnapshotKind::File));
                std::fs::hard_link(&input, &output).map_err(cleanup_git_error)?;
            } else if metadata.file_type().is_symlink() {
                entries.push(SnapshotEntry::new(relative.to_path_buf(), SnapshotKind::Symlink));
                recreate_checkout_symlink(&input, &output)?;
            } else {
                return Err(Error::Git {
                    operation: OPERATION,
                    detail: UNSUPPORTED_CHECKOUT_ENTRY.to_owned(),
                });
            }
        }
    }
    for (directory, permissions) in permissions.into_iter().rev() {
        std::fs::set_permissions(directory, permissions).map_err(cleanup_git_error)?;
    }
    for entry in &mut entries {
        entry.record(source).map_err(cleanup_git_error)?;
    }
    Ok(entries)
}

#[cfg(unix)]
fn backing_files_match(left: &Path, right: &Path) -> Result<bool, Error> {
    use std::os::unix::fs::MetadataExt;
    let left = std::fs::symlink_metadata(left).map_err(cleanup_git_error)?;
    let right = std::fs::symlink_metadata(right).map_err(cleanup_git_error)?;
    Ok(left.dev() == right.dev() && left.ino() == right.ino())
}

#[cfg(not(unix))]
fn backing_files_match(left: &Path, right: &Path) -> Result<bool, Error> {
    let left = std::fs::symlink_metadata(left).map_err(cleanup_git_error)?;
    let right = std::fs::symlink_metadata(right).map_err(cleanup_git_error)?;
    let modified = |metadata: &std::fs::Metadata| metadata.modified().map_err(cleanup_git_error);
    Ok(left.len() == right.len() && modified(&left)? == modified(&right)?)
}

fn tracked_directory_paths(
    index: &git2::Index,
) -> Result<std::collections::BTreeSet<PathBuf>, Error> {
    let mut directories = std::collections::BTreeSet::new();
    for entry in index.iter() {
        #[cfg(unix)]
        let path = {
            use std::os::unix::ffi::OsStrExt;

            PathBuf::from(std::ffi::OsStr::from_bytes(&entry.path))
        };
        #[cfg(not(unix))]
        let path = PathBuf::from(std::str::from_utf8(&entry.path).map_err(cleanup_git_error)?);
        directories.extend(path.ancestors().map(Path::to_path_buf));
    }
    Ok(directories)
}

pub(super) fn verify_snapshot_checkout(
    linked: &Repository,
    recovery: &Path,
    snapshot: &Path,
    entries: &[SnapshotEntry],
    branch_name: &str,
    allow_ignored: bool,
) -> Result<VerifiedCheckout, Error> {
    let index = linked.index().map_err(|error| git_err(OPERATION, error))?;
    let tracked_directories =
        if allow_ignored { tracked_directory_paths(&index)? } else { Default::default() };
    let cache = std::cell::RefCell::new(std::collections::BTreeMap::new());
    let ignored = |relative: &Path, kind: SnapshotKind| -> Result<bool, Error> {
        if relative.file_name() == Some(std::ffi::OsStr::new(WORKTREE_GIT_METADATA))
            || (!allow_ignored && matches!(kind, SnapshotKind::Directory))
        {
            return Ok(false);
        }
        if let Some(known) = cache.borrow().get(relative) {
            return Ok(*known);
        }
        let tracked = if matches!(kind, SnapshotKind::Directory) {
            tracked_directories.contains(relative)
        } else {
            index.get_path(relative, INDEX_STAGE_NORMAL).is_some()
        };
        let flagged = !tracked
            && linked.status_should_ignore(relative).map_err(|error| git_err(OPERATION, error))?;
        cache.borrow_mut().insert(relative.to_path_buf(), flagged);
        Ok(flagged)
    };
    let mut expected: std::collections::BTreeMap<&Path, &SnapshotEntry> =
        std::collections::BTreeMap::new();
    let mut recorded_paths = std::collections::BTreeSet::new();
    for entry in entries {
        if !recorded_paths.insert(entry.relative.as_path()) {
            return Err(refused(branch_name, SNAPSHOT_CHANGED));
        }
        if !ignored(&entry.relative, entry.kind)? {
            expected.insert(entry.relative.as_path(), entry);
        } else if !allow_ignored {
            return Err(refused(branch_name, SNAPSHOT_CHANGED));
        }
    }
    let mut directories = vec![recovery.to_path_buf()];
    let mut actual = std::collections::BTreeSet::new();
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(&directory).map_err(cleanup_git_error)? {
            let entry = entry.map_err(cleanup_git_error)?;
            let path = entry.path();
            let relative = path.strip_prefix(recovery).map_err(cleanup_git_error)?.to_path_buf();
            let metadata = std::fs::symlink_metadata(&path).map_err(cleanup_git_error)?;
            let kind = if metadata.is_dir() {
                SnapshotKind::Directory
            } else if metadata.is_file() {
                SnapshotKind::File
            } else if metadata.file_type().is_symlink() {
                SnapshotKind::Symlink
            } else {
                return Err(refused(branch_name, SNAPSHOT_CHANGED));
            };
            if !recorded_paths.contains(relative.as_path())
                && unrecorded_entry_requires_attention(&entry.file_name(), metadata.is_file(), true)
            {
                return Err(cleanup_git_error(invalid_cleanup(&path, CleanupCheck::ForeignEntry)));
            }
            if allow_ignored && ignored(&relative, kind)? {
                continue;
            }
            if matches!(kind, SnapshotKind::File)
                && entry.file_name() == FINDER_FILE
                && !expected.contains_key(relative.as_path())
            {
                continue;
            }
            let recorded = expected
                .get(relative.as_path())
                .ok_or_else(|| refused(branch_name, SNAPSHOT_CHANGED))?;
            let snapshot_path = snapshot.join(&relative);
            let equal = match recorded.kind {
                SnapshotKind::Directory if metadata.is_dir() => {
                    directories.push(path);
                    true
                }
                SnapshotKind::File if metadata.is_file() => {
                    recorded.unchanged_under(recovery).map_err(cleanup_git_error)?
                        && backing_files_match(&path, &snapshot_path)?
                }
                SnapshotKind::Symlink if metadata.file_type().is_symlink() => {
                    std::fs::read_link(&path).map_err(cleanup_git_error)?
                        == std::fs::read_link(&snapshot_path).map_err(cleanup_git_error)?
                }
                _ => false,
            };
            if !equal {
                return Err(refused(branch_name, SNAPSHOT_CHANGED));
            }
            actual.insert(relative);
        }
    }
    if actual.len() != expected.len() {
        return Err(refused(branch_name, SNAPSHOT_CHANGED));
    }
    let verified = expected.into_values().cloned().collect();
    let discardable =
        cache.take().into_iter().filter_map(|(path, ignored)| ignored.then_some(path)).collect();
    Ok(VerifiedCheckout::new(verified, discardable))
}

#[cfg(unix)]
fn recreate_checkout_symlink(source: &Path, target: &Path) -> Result<(), Error> {
    use std::os::unix::fs::symlink;
    let destination = std::fs::read_link(source).map_err(cleanup_git_error)?;
    symlink(destination, target).map_err(cleanup_git_error)
}

#[cfg(windows)]
fn recreate_checkout_symlink(source: &Path, target: &Path) -> Result<(), Error> {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    let destination = std::fs::read_link(source).map_err(cleanup_git_error)?;
    let result = if source.is_dir() {
        symlink_dir(destination, target)
    } else {
        symlink_file(destination, target)
    };
    result.map_err(cleanup_git_error)
}

pub(super) fn restore_staged_worktree(
    linked: &Repository,
    path: &str,
    staged: &Path,
    branch_ref: &str,
) -> Result<(), Error> {
    clear_finder_metadata_destination(Path::new(path)).map_err(cleanup_git_error)?;
    std::fs::rename(staged, path).map_err(cleanup_git_error)?;
    linked.set_head(branch_ref).map_err(|error| git_err(OPERATION, error))?;
    let staging = staged.parent().ok_or_else(cleanup_operation_active)?;
    #[cfg(unix)]
    {
        finish_merge_cleanup_stage(linked, staging).map_err(cleanup_git_error)
    }
    #[cfg(not(unix))]
    {
        std::fs::remove_dir(staging).map_err(cleanup_git_error)
    }
}

pub fn recovery_checkout_with(staged: &Path) -> Result<(PathBuf, Vec<SnapshotEntry>), Error> {
    let parent = staged.parent().and_then(Path::parent).ok_or_else(cleanup_operation_active)?;
    #[cfg(unix)]
    let directory = {
        use std::os::unix::fs::MetadataExt;

        let mut nonce = [0_u8; STAGING_NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(cleanup_git_error)?;
        let directory = parent.join(format!("{STAGING_PREFIX}{:032x}", u128::from_ne_bytes(nonce)));
        if merge_cleanup_metadata(&directory).map_err(cleanup_git_error)?.is_some() {
            return Err(Error::Git {
                operation: OPERATION,
                detail: io::Error::from(io::ErrorKind::AlreadyExists).to_string(),
            });
        }
        let staging = staged.parent().ok_or_else(cleanup_operation_active)?;
        let journal_path = merge_cleanup_journal_path(staging).map_err(cleanup_git_error)?;
        let mut record = read_merge_cleanup_journal(&journal_path).map_err(cleanup_git_error)?;
        if record.backup.is_some() {
            return Err(Error::Git { operation: OPERATION, detail: OPERATION_ACTIVE.to_owned() });
        }
        record.snapshot = Some(
            record_staged_checkout_snapshot(
                staging,
                STAGED_CHECKOUT,
                record.staging_identity,
                record.checkout_identity,
            )
            .map_err(cleanup_git_error)?,
        );
        record.backup = Some(MergeCleanupBackupRecord {
            path: directory.join(RECOVERY_CHECKOUT),
            identity: None,
            directory_identity: None,
            snapshot: None,
        });
        write_merge_cleanup_journal(staging, &record, true).map_err(cleanup_git_error)?;
        std::fs::create_dir(&directory)
            .and_then(|()| sync_cleanup_directory(parent))
            .map_err(cleanup_git_error)?;
        let metadata = std::fs::symlink_metadata(&directory).map_err(cleanup_git_error)?;
        let backup = record.backup.as_mut().ok_or_else(cleanup_operation_active)?;
        backup.directory_identity = Some((metadata.dev(), metadata.ino()));
        write_merge_cleanup_journal(staging, &record, true).map_err(cleanup_git_error)?;
        directory
    };
    #[cfg(not(unix))]
    let directory = {
        let directory = tempfile::Builder::new()
            .prefix(STAGING_PREFIX)
            .tempdir_in(parent)
            .map_err(cleanup_git_error)?
            .keep();
        directory
    };
    let recovery = directory.join(RECOVERY_CHECKOUT);
    match link_checkout(staged, &recovery) {
        Ok(entries) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;

                let staging = staged.parent().ok_or_else(cleanup_operation_active)?;
                let journal_path =
                    merge_cleanup_journal_path(staging).map_err(cleanup_git_error)?;
                let mut record =
                    read_merge_cleanup_journal(&journal_path).map_err(cleanup_git_error)?;
                let backup = record.backup.as_mut().ok_or_else(cleanup_operation_active)?;
                let metadata = std::fs::symlink_metadata(&recovery).map_err(cleanup_git_error)?;
                backup.identity = Some((metadata.dev(), metadata.ino()));
                backup.snapshot = Some(
                    record_staged_checkout_snapshot(
                        &directory,
                        RECOVERY_CHECKOUT,
                        backup.directory_identity.ok_or_else(cleanup_operation_active)?,
                        (metadata.dev(), metadata.ino()),
                    )
                    .map_err(cleanup_git_error)?,
                );
                write_merge_cleanup_journal(staging, &record, true).map_err(cleanup_git_error)?;
            }
            Ok((recovery, entries))
        }
        Err(error) => {
            std::fs::remove_dir_all(&directory).map_err(|cleanup_error| Error::Git {
                operation: OPERATION,
                detail: format!("{error}; recovery cleanup failed: {cleanup_error}"),
            })?;
            Err(error)
        }
    }
}

#[cfg(unix)]
pub fn move_merge_cleanup_recovery_with(staged: &Path, backup: &Path) -> io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;

    let staging = staged.parent().ok_or_else(|| invalid_cleanup(staged, CleanupCheck::Parent))?;
    let record_path = merge_cleanup_journal_path(staging)?;
    let mut record = read_merge_cleanup_journal(&record_path)?;
    let backup_staging =
        backup.parent().ok_or_else(|| invalid_cleanup(backup, CleanupCheck::Parent))?;
    let backup_metadata = std::fs::symlink_metadata(backup)
        .map_err(|error| cleanup_step(backup, CleanupCheck::Metadata, error))?;
    let backup_staging_metadata = std::fs::symlink_metadata(backup_staging)
        .map_err(|error| cleanup_step(backup_staging, CleanupCheck::Metadata, error))?;
    validate_cleanup(record.staging == staging, &record_path, CleanupCheck::Staging)?;
    validate_cleanup(backup_metadata.is_dir(), backup, CleanupCheck::Directory)?;
    validate_cleanup(backup_staging_metadata.is_dir(), backup_staging, CleanupCheck::Directory)?;
    validate_cleanup(
        backup_staging.parent() == staging.parent(),
        backup_staging,
        CleanupCheck::Root,
    )?;
    record.backup = Some(MergeCleanupBackupRecord {
        path: backup.to_path_buf(),
        identity: Some((backup_metadata.dev(), backup_metadata.ino())),
        directory_identity: Some((backup_staging_metadata.dev(), backup_staging_metadata.ino())),
        snapshot: Some(record_staged_checkout_snapshot(
            backup_staging,
            RECOVERY_CHECKOUT,
            (backup_staging_metadata.dev(), backup_staging_metadata.ino()),
            (backup_metadata.dev(), backup_metadata.ino()),
        )?),
    });
    write_merge_cleanup_journal(staging, &record, true)?;
    sync_cleanup_directory(staging)?;
    let recovery = staging.join(RECOVERY_CHECKOUT);
    rename_cleanup_checkout(staged, &recovery)?;
    Ok(recovery)
}

#[cfg(unix)]
pub(super) fn finish_merge_cleanup_stage(repo: &Repository, staging: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let root = staging.parent().ok_or_else(|| invalid_cleanup(staging, CleanupCheck::Parent))?;
    let journal = merge_cleanup_journal_path(staging)?;
    let record = read_merge_cleanup_journal(&journal)?;
    let common = merge_cleanup_identity(repo)?;
    validate_cleanup(record.repository_identity == common, &journal, CleanupCheck::Repository)?;
    validate_cleanup(record.staging == staging, &journal, CleanupCheck::Staging)?;
    if let Some(backup) = &record.backup
        && backup.directory_identity.is_none()
    {
        let backup_staging = backup
            .path
            .parent()
            .ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::Parent))?;
        let name = backup_staging
            .file_name()
            .ok_or_else(|| invalid_cleanup(backup_staging, CleanupCheck::Name))?;
        let nonce = name.as_bytes().strip_prefix(STAGING_PREFIX.as_bytes());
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
            backup.path.file_name() == Some(std::ffi::OsStr::new(RECOVERY_CHECKOUT)),
            &backup.path,
            CleanupCheck::BackupName,
        )?;
        validate_cleanup(
            backup_staging.parent() == Some(root),
            backup_staging,
            CleanupCheck::Root,
        )?;
        validate_cleanup(backup_staging != staging, backup_staging, CleanupCheck::BackupSeparate)?;
        validate_cleanup(
            nonce.is_some_and(|bytes| {
                bytes.len() == STAGING_NONCE_BYTES * 2
                    && bytes.iter().all(|byte| byte.is_ascii_hexdigit())
            }),
            backup_staging,
            CleanupCheck::StagingNonce,
        )?;
        validate_cleanup(
            merge_cleanup_metadata(&backup.path)?.is_none(),
            &backup.path,
            CleanupCheck::BackupAbsent,
        )?;
        if let Some(metadata) = merge_cleanup_metadata(backup_staging)? {
            validate_cleanup(metadata.is_dir(), backup_staging, CleanupCheck::Directory)?;
            remove_unrecorded_merge_cleanup_staging(
                backup_staging,
                (metadata.dev(), metadata.ino()),
            )?;
        }
    }
    let pointer = merge_cleanup_pointer_path(&common, staging)?;
    if merge_cleanup_metadata(staging)?.is_some() {
        remove_unrecorded_merge_cleanup_staging(staging, record.staging_identity)?;
    }
    sync_cleanup_directory(root)?;
    std::fs::remove_file(&journal)
        .map_err(|error| cleanup_step(&journal, CleanupCheck::FileRemoval, error))?;
    sync_cleanup_directory(root)?;
    remove_merge_cleanup_staging_root_after_replay(root, staging)?;
    std::fs::remove_file(&pointer)
        .map_err(|error| cleanup_step(&pointer, CleanupCheck::FileRemoval, error))?;
    sync_cleanup_directory(&common)?;
    remove_merge_cleanup_intent(&common, staging)
}

#[cfg(unix)]
pub(super) fn remove_merge_cleanup_staging_root_if_empty(root: &Path) -> io::Result<()> {
    match std::fs::remove_dir(root) {
        Ok(()) => sync_cleanup_directory(
            root.parent().ok_or_else(|| invalid_cleanup(root, CleanupCheck::Parent))?,
        ),
        Err(error)
            if error.kind() == io::ErrorKind::DirectoryNotEmpty
                || error.kind() == io::ErrorKind::NotFound =>
        {
            Ok(())
        }
        Err(error) => Err(cleanup_step(root, CleanupCheck::DirectoryRemoval, error)),
    }
}

#[cfg(unix)]
pub(super) fn remove_merge_cleanup_staging_root_after_replay(
    root: &Path,
    staging: &Path,
) -> io::Result<()> {
    remove_merge_cleanup_journal_temporaries(staging)?;
    remove_merge_cleanup_staging_root_if_empty(root)
}

#[cfg(unix)]
pub(super) fn record_incomplete_merge_cleanup_backup(
    record: &mut MergeCleanupQuarantineRecord,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let Some(backup) = &record.backup else {
        return Ok(());
    };
    match (backup.identity, backup.snapshot.as_ref()) {
        (Some(_), Some(_)) => return Ok(()),
        (None, None) => {}
        _ => return Err(invalid_cleanup(&backup.path, CleanupCheck::BackupState)),
    }
    let Some(backup_metadata) = merge_cleanup_metadata(&backup.path)? else {
        return Ok(());
    };
    validate_cleanup(backup_metadata.is_dir(), &backup.path, CleanupCheck::Directory)?;
    let source = match &record.snapshot {
        Some(source) => std::borrow::Cow::Borrowed(source),
        None => {
            let checkout_parent = record
                .checkout
                .parent()
                .ok_or_else(|| invalid_cleanup(&record.checkout, CleanupCheck::Parent))?;
            let checkout_name = record
                .checkout
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .ok_or_else(|| invalid_cleanup(&record.checkout, CleanupCheck::Utf8Name))?;
            let parent_metadata = std::fs::symlink_metadata(checkout_parent)
                .map_err(|error| cleanup_step(checkout_parent, CleanupCheck::Metadata, error))?;
            validate_cleanup(parent_metadata.is_dir(), checkout_parent, CleanupCheck::Directory)?;
            std::borrow::Cow::Owned(
                record_staged_checkout_snapshot(
                    checkout_parent,
                    checkout_name,
                    (parent_metadata.dev(), parent_metadata.ino()),
                    record.checkout_identity,
                )
                .map_err(|error| {
                    cleanup_step(&record.checkout, CleanupCheck::SnapshotRecording, error)
                })?,
            )
        }
    };
    let backup_staging =
        backup.path.parent().ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::Parent))?;
    let snapshot = record_staged_checkout_snapshot(
        backup_staging,
        RECOVERY_CHECKOUT,
        backup
            .directory_identity
            .ok_or_else(|| invalid_cleanup(&backup.path, CleanupCheck::BackupDirectoryIdentity))?,
        (backup_metadata.dev(), backup_metadata.ino()),
    )
    .map_err(|error| cleanup_step(&backup.path, CleanupCheck::SnapshotRecording, error))?;
    let source_entries = source
        .iter()
        .map(|entry| (entry.relative.clone(), std::mem::discriminant(&entry.kind)))
        .collect::<std::collections::BTreeMap<_, _>>();
    for entry in &snapshot {
        validate_cleanup(
            source_entries.get(&entry.relative) == Some(&std::mem::discriminant(&entry.kind)),
            &backup.path.join(&entry.relative),
            CleanupCheck::BackupSnapshotEntry,
        )?;
    }
    let backup = record
        .backup
        .as_mut()
        .ok_or_else(|| invalid_cleanup(&record.staging, CleanupCheck::BackupPresent))?;
    backup.identity = Some((backup_metadata.dev(), backup_metadata.ino()));
    backup.snapshot = Some(snapshot);
    write_merge_cleanup_journal(&record.staging, record, true)
}
