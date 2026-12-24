use super::*;

pub(super) fn remove_staged_directory(path: &Path) -> std::io::Result<()> {
    crate::staged_directory_removal::remove_staged_directory_with(path, remove_directory_tree)
}

#[cfg(unix)]
pub(super) fn remove_recorded_checkout(
    record: &RemovalRecord,
    marker: &Path,
) -> std::io::Result<()> {
    remove_checkout_with_retry(
        &record.staging,
        (record.staging_identity.device, record.staging_identity.inode),
        (record.checkout_identity.device, record.checkout_identity.inode),
        None,
        read_verified_checkout(record, marker)?.as_ref(),
        marker,
    )
}

#[cfg(unix)]
fn read_verified_checkout(
    record: &RemovalRecord,
    marker: &Path,
) -> std::io::Result<Option<crate::staged_directory_removal::VerifiedCheckout>> {
    if !record.verified {
        return Ok(None);
    }
    let bytes = std::fs::read(verified_checkout_path(marker)?)?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

#[cfg(unix)]
pub(super) fn remove_checkout_with_retry(
    staging: &Path,
    staging_identity: (u64, u64),
    checkout_identity: (u64, u64),
    initial_entries: Option<&[crate::staged_directory_removal::SnapshotEntry]>,
    verified: Option<&crate::staged_directory_removal::VerifiedCheckout>,
    marker: &Path,
) -> std::io::Result<()> {
    let staged = staging.join(STAGED_CHECKOUT_DIRECTORY);
    let removed = crate::staged_directory_removal::remove_staged_directory_until_done(|| {
        let attempt = || -> std::io::Result<()> {
            let recorded = match read_removal_record(marker) {
                RemovalRecordRead::Checkout(record) => record.quarantine,
                RemovalRecordRead::Provenance(provenance) => provenance.quarantine,
                _ => return Err(std::io::ErrorKind::InvalidData.into()),
            };
            if let Some(quarantine) = recorded
                && quarantine.snapshot_tree
                && quarantine.snapshot_checkout
            {
                if (quarantine.staging_device, quarantine.staging_inode) != checkout_identity {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                let reconciliation = if quarantine_is_pending(&quarantine) {
                    crate::staged_directory_removal::reconcile_pending_quarantine(
                        &staged,
                        &quarantine.path,
                        checkout_identity,
                        false,
                    )?
                } else {
                    crate::staged_directory_removal::reconcile_snapshot_quarantine(
                        &staged,
                        &quarantine.path,
                        &recorded_quarantine_identity(&quarantine),
                        None,
                        initial_entries.is_some(),
                    )?
                };
                match reconciliation {
                    crate::staged_directory_removal::QuarantineReconciliation::Removed => {
                        return Ok(());
                    }
                    crate::staged_directory_removal::QuarantineReconciliation::Staged => {}
                    crate::staged_directory_removal::QuarantineReconciliation::Unrecovered => {
                        return Err(std::io::ErrorKind::InvalidData.into());
                    }
                }
            }
            if let Some(entries) = initial_entries {
                crate::staged_directory_removal::remove_snapshot_directory_bound_all_recorded(
                    &staged,
                    entries,
                    staging_identity,
                    checkout_identity,
                    Some(GITLINK_FILE),
                    |path, identity| record_snapshot_quarantine(marker, path, identity, true),
                )
            } else {
                crate::staged_directory_removal::remove_staged_checkout(
                    staging,
                    STAGED_CHECKOUT_DIRECTORY,
                    staging_identity,
                    checkout_identity,
                    verified,
                )
            }
        };
        match attempt() {
            Ok(()) => Ok(true),
            Err(error) if is_declined_removal_attempt(&error) => Ok(false),
            Err(error) => Err(error),
        }
    })?;
    if removed {
        clear_snapshot_checkout_quarantine(
            marker,
            &staged,
            checkout_identity,
            initial_entries.is_some(),
        )
    } else {
        Err(std::io::ErrorKind::DirectoryNotEmpty.into())
    }
}

#[cfg(not(unix))]
pub(super) fn remove_recorded_checkout(
    record: &RemovalRecord,
    _marker: &Path,
) -> std::io::Result<()> {
    remove_staged_directory(&record.staging.join(STAGED_CHECKOUT_DIRECTORY))
}

fn remove_directory_tree(path: &Path) -> std::io::Result<()> {
    std::fs::remove_dir_all(path)
}

#[cfg(unix)]
pub(crate) fn removal_identity(
    path: &Path,
    operation: &'static str,
) -> Result<RemovalIdentity, Error> {
    use std::os::unix::fs::MetadataExt;

    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| worktree_err(operation, &error.to_string()))?;
    if !metadata.is_dir() {
        return Err(invalid_worktree(operation, INVALID_REMOVAL_STAGING_DIRECTORY));
    }
    Ok(RemovalIdentity { device: metadata.dev(), inode: metadata.ino() })
}

#[cfg(not(unix))]
pub(crate) fn removal_identity(
    _path: &Path,
    operation: &'static str,
) -> Result<RemovalIdentity, Error> {
    Err(invalid_worktree(operation, INVALID_REMOVAL_STAGING_DIRECTORY))
}

pub(super) fn observe_removal_directory(path: &Path) -> Result<RemovalObservation, Error> {
    match present(std::fs::symlink_metadata(path))? {
        Some(metadata) if metadata.is_dir() => {
            removal_identity(path, PRUNE_OPERATION).map(RemovalObservation::Directory)
        }
        Some(_) => Ok(RemovalObservation::Invalid),
        None => Ok(RemovalObservation::Missing),
    }
}

pub(super) fn match_removal_directory(
    path: &Path,
    identity: &RemovalIdentity,
) -> Result<RemovalMatch, Error> {
    match observe_removal_directory(path)? {
        RemovalObservation::Missing => Ok(RemovalMatch::Missing),
        RemovalObservation::Directory(observed) if &observed == identity => {
            Ok(RemovalMatch::Present)
        }
        RemovalObservation::Directory(_) | RemovalObservation::Invalid => {
            Ok(RemovalMatch::Mismatch)
        }
    }
}

fn observe_removal_link(path: &Path) -> RemovalLink {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_WORKTREE_LINK_BYTES as u64 => {
            match read_worktree_link(path) {
                Ok(Some(value)) => RemovalLink::Value(value),
                Ok(None) | Err(_) => RemovalLink::Invalid,
            }
        }
        Ok(_) => RemovalLink::Invalid,
        Err(error) if is_absent(&error) => RemovalLink::Missing,
        Err(_) => RemovalLink::Invalid,
    }
}

pub(super) fn removal_link_matches(path: &Path, expected: &str, allow_missing: bool) -> bool {
    match observe_removal_link(path) {
        RemovalLink::Value(value) => {
            match (value.strip_prefix(GITDIR_PREFIX), expected.strip_prefix(GITDIR_PREFIX)) {
                (Some(value), Some(expected)) => {
                    removal_path_matches(Path::new(value), Path::new(expected))
                }
                (None, None) => removal_path_matches(Path::new(&value), Path::new(expected)),
                _ => false,
            }
        }
        RemovalLink::Missing => allow_missing,
        RemovalLink::Invalid => false,
    }
}

pub(super) fn inaccessible_registration_link_matches(
    path: &Path,
    expected: &Path,
    allow_missing: bool,
) -> bool {
    match observe_removal_link(path) {
        RemovalLink::Value(value) => {
            let observed = Path::new(&value);
            absolute_normal_path(observed) && absolute_normal_path(expected) && observed == expected
        }
        RemovalLink::Missing => allow_missing,
        RemovalLink::Invalid => false,
    }
}

pub(super) fn removal_path_matches(path: &Path, expected: &Path) -> bool {
    absolute_normal_path(path)
        && absolute_normal_path(expected)
        && matches!(
            (
                canonicalize_missing_target(path, PRUNE_OPERATION),
                canonicalize_missing_target(expected, PRUNE_OPERATION),
            ),
            (Ok(actual), Ok(expected)) if actual == expected
        )
}

pub(super) fn write_removal_record(
    repo: &Repository,
    name: &std::ffi::OsStr,
    record: &impl serde::Serialize,
    limit: u64,
) -> Result<PathBuf, Error> {
    let recovery = repo.commondir().join(REMOVAL_RECOVERY_DIRECTORY);
    std::fs::create_dir_all(&recovery).map_err(remove_error)?;
    removal_identity(&recovery, REMOVE_OPERATION)?;
    let path = recovery.join(name);
    let bytes = serde_json::to_vec(record).map_err(remove_error)?;
    if bytes.len() as u64 > limit {
        return Err(invalid_worktree(REMOVE_OPERATION, REMOVAL_PROVENANCE_TOO_LARGE));
    }
    crate::atomic_write::publish(&path, &bytes, true).map_err(remove_error)?;
    Ok(path)
}

pub(super) fn removal_random_name(prefix: &str) -> Result<String, Error> {
    let mut nonce = [0_u8; 16];
    getrandom::fill(&mut nonce).map_err(remove_error)?;
    Ok(format!("{prefix}{:032x}", u128::from_be_bytes(nonce)))
}

pub(super) fn replace_removal_record(
    path: &Path,
    record: &impl serde::Serialize,
) -> Result<(), Error> {
    let bytes = serde_json::to_vec(record).map_err(remove_error)?;
    if bytes.len() as u64 > MAX_REMOVAL_RECORD_BYTES {
        return Err(invalid_worktree(REMOVE_OPERATION, REMOVAL_PROVENANCE_TOO_LARGE));
    }
    crate::atomic_write::publish(path, &bytes, false).map_err(remove_error)
}

pub(super) fn write_staging_provenance_token(staging: &Path, common: &Path) -> Result<(), Error> {
    let token = staging
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| invalid_worktree(REMOVE_OPERATION, INVALID_REMOVAL_PROVENANCE))?;
    let common = common.canonicalize().map_err(remove_error)?;
    let mut identity = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(staging.join(REMOVAL_REPOSITORY_IDENTITY_FILE))
        .map_err(remove_error)?;
    identity
        .write_all(common.as_os_str().as_encoded_bytes())
        .and_then(|()| identity.sync_all())
        .map_err(remove_error)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(staging.join(REMOVAL_PROVENANCE_FILE))
        .map_err(remove_error)?;
    file.write_all(token.as_bytes()).and_then(|()| file.sync_all()).map_err(remove_error)?;
    #[cfg(unix)]
    std::fs::File::open(staging)
        .and_then(|directory| directory.sync_all())
        .map_err(remove_error)?;
    Ok(())
}

pub(super) fn verified_checkout_path(marker: &Path) -> std::io::Result<PathBuf> {
    let mut name = std::ffi::OsString::from(VERIFIED_CHECKOUT_PREFIX);
    name.push(marker.file_name().ok_or(std::io::ErrorKind::InvalidInput)?);
    Ok(marker.with_file_name(name))
}

pub(super) fn remove_removal_record(path: &Path, operation: &'static str) -> Result<(), Error> {
    let verified = verified_checkout_path(path)
        .map_err(|error| worktree_err(operation, &error.to_string()))?;
    present(std::fs::remove_file(verified))?;
    std::fs::remove_file(path).map_err(|error| worktree_err(operation, &error.to_string()))?;
    let parent = path
        .parent()
        .ok_or_else(|| invalid_worktree(operation, INVALID_REMOVAL_STAGING_DIRECTORY))?;
    #[cfg(unix)]
    std::fs::File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| worktree_err(operation, &error.to_string()))?;
    match std::fs::remove_dir(parent) {
        Ok(()) => Ok(()),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::DirectoryNotEmpty | std::io::ErrorKind::NotFound
            ) =>
        {
            Ok(())
        }
        Err(error) => Err(worktree_err(operation, &error.to_string())),
    }
}

#[cfg(unix)]
pub(super) fn record_removal_quarantine(
    marker: &Path,
    provenance: &RemovalProvenance,
    path: &Path,
    identity: crate::staged_directory_removal::StagedQuarantineIdentity,
) -> std::io::Result<()> {
    let mut record = provenance.clone();
    record.quarantine = Some(removal_quarantine(path, identity, false, false));
    let bytes = serde_json::to_vec(&record).map_err(std::io::Error::other)?;
    persist_removal_marker(marker, &bytes, MAX_REMOVAL_PROVENANCE_BYTES)
}

#[cfg(unix)]
fn record_removal_record_quarantine(
    marker: &Path,
    record: &RemovalRecord,
    path: &Path,
    identity: crate::staged_directory_removal::StagedQuarantineIdentity,
) -> std::io::Result<()> {
    let mut updated = record.clone();
    updated.quarantine = Some(removal_quarantine(path, identity, false, false));
    let bytes = serde_json::to_vec(&updated).map_err(std::io::Error::other)?;
    persist_removal_marker(marker, &bytes, MAX_REMOVAL_RECORD_BYTES)
}

#[cfg(unix)]
fn removal_quarantine(
    path: &Path,
    identity: crate::staged_directory_removal::StagedQuarantineIdentity,
    snapshot_tree: bool,
    snapshot_checkout: bool,
) -> RemovalQuarantine {
    RemovalQuarantine {
        path: path.to_path_buf(),
        staging_device: identity.staged.0,
        staging_inode: identity.staged.1,
        quarantine_device: identity.quarantine.0,
        quarantine_inode: identity.quarantine.1,
        stage_token_identity: identity.stage_token,
        sidecar_identity: identity.sidecar,
        holder: identity.holder,
        snapshot_tree,
        snapshot_checkout,
    }
}

#[cfg(unix)]
fn record_snapshot_quarantine(
    marker: &Path,
    path: &Path,
    identity: crate::staged_directory_removal::StagedQuarantineIdentity,
    snapshot_checkout: bool,
) -> std::io::Result<()> {
    match read_removal_record(marker) {
        RemovalRecordRead::Checkout(mut record) => {
            record.quarantine = Some(removal_quarantine(path, identity, true, snapshot_checkout));
            let bytes = serde_json::to_vec(&record).map_err(std::io::Error::other)?;
            persist_removal_marker(marker, &bytes, MAX_REMOVAL_RECORD_BYTES)
        }
        RemovalRecordRead::Provenance(mut provenance) => {
            provenance.quarantine =
                Some(removal_quarantine(path, identity, true, snapshot_checkout));
            let bytes = serde_json::to_vec(&provenance).map_err(std::io::Error::other)?;
            persist_removal_marker(marker, &bytes, MAX_REMOVAL_PROVENANCE_BYTES)
        }
        _ => Err(std::io::ErrorKind::InvalidData.into()),
    }
}

#[cfg(unix)]
pub(super) fn clear_snapshot_checkout_quarantine(
    marker: &Path,
    staged: &Path,
    checkout_identity: (u64, u64),
    preserve_present: bool,
) -> std::io::Result<()> {
    let snapshot_quarantine_removed = |quarantine: &RemovalQuarantine| -> std::io::Result<bool> {
        if !(quarantine.snapshot_tree && quarantine.snapshot_checkout) {
            return Ok(false);
        }
        if (quarantine.staging_device, quarantine.staging_inode) != checkout_identity
            || !matches!(
                crate::staged_directory_removal::reconcile_snapshot_quarantine(
                    staged,
                    &quarantine.path,
                    &recorded_quarantine_identity(quarantine),
                    None,
                    preserve_present,
                )?,
                crate::staged_directory_removal::QuarantineReconciliation::Removed
            )
        {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        Ok(true)
    };
    match read_removal_record(marker) {
        RemovalRecordRead::Checkout(mut record) => {
            if let Some(quarantine) = &record.quarantine
                && snapshot_quarantine_removed(quarantine)?
            {
                record.quarantine = None;
                let bytes = serde_json::to_vec(&record).map_err(std::io::Error::other)?;
                persist_removal_marker(marker, &bytes, MAX_REMOVAL_RECORD_BYTES)?;
            }
        }
        RemovalRecordRead::Provenance(mut provenance) => {
            if let Some(quarantine) = &provenance.quarantine
                && snapshot_quarantine_removed(quarantine)?
            {
                provenance.quarantine = None;
                let bytes = serde_json::to_vec(&provenance).map_err(std::io::Error::other)?;
                persist_removal_marker(marker, &bytes, MAX_REMOVAL_PROVENANCE_BYTES)?;
            }
        }
        _ => return Err(std::io::ErrorKind::InvalidData.into()),
    }
    Ok(())
}

#[cfg(unix)]
fn persist_removal_marker(marker: &Path, bytes: &[u8], limit: u64) -> std::io::Result<()> {
    let recovery = marker.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    if bytes.len() as u64 > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            REMOVAL_PROVENANCE_TOO_LARGE,
        ));
    }
    let mut replacement = tempfile::NamedTempFile::new_in(recovery)?;
    replacement.write_all(bytes)?;
    replacement.as_file().sync_all()?;
    replacement.persist(marker).map_err(|error| error.error)?;
    std::fs::File::open(recovery)?.sync_all()
}

#[cfg(unix)]
pub(super) fn reconcile_recorded_removal_quarantine(
    marker: &Path,
    provenance: &RemovalProvenance,
    quarantine: &RemovalQuarantine,
) -> std::io::Result<crate::staged_directory_removal::QuarantineReconciliation> {
    let identity = recorded_quarantine_identity(quarantine);
    if quarantine_is_pending(quarantine) {
        let root = if quarantine.snapshot_checkout {
            provenance.staging_directory.join(STAGED_CHECKOUT_DIRECTORY)
        } else {
            provenance.staging_directory.clone()
        };
        return crate::staged_directory_removal::reconcile_pending_quarantine(
            &root,
            &quarantine.path,
            identity.staged,
            !quarantine.snapshot_tree,
        );
    }
    if quarantine.snapshot_tree {
        let root = if quarantine.snapshot_checkout {
            provenance.staging_directory.join(STAGED_CHECKOUT_DIRECTORY)
        } else {
            provenance.staging_directory.clone()
        };
        return crate::staged_directory_removal::reconcile_snapshot_quarantine(
            &root,
            &quarantine.path,
            &identity,
            (!quarantine.snapshot_checkout).then_some(STAGED_CHECKOUT_DIRECTORY),
            quarantine.snapshot_checkout,
        );
    }
    crate::staged_directory_removal::reconcile_staged_directory_quarantine(
        &provenance.staging_directory,
        &quarantine.path,
        identity.clone(),
        REMOVAL_PROVENANCE_FILE,
        MACOS_FINDER_FILE,
        |holder| {
            let mut recorded = identity;
            recorded.holder = Some(holder);
            record_removal_quarantine(marker, provenance, &quarantine.path, recorded)
        },
    )
}

#[cfg(unix)]
pub(super) fn reconcile_recorded_checkout_quarantine(
    marker: &Path,
    record: &RemovalRecord,
    quarantine: &RemovalQuarantine,
) -> Result<crate::staged_directory_removal::QuarantineReconciliation, Error> {
    let root = if quarantine.snapshot_checkout {
        record.staging.join(STAGED_CHECKOUT_DIRECTORY)
    } else {
        record.staging.clone()
    };
    let expected_identity = if quarantine.snapshot_checkout {
        (record.checkout_identity.device, record.checkout_identity.inode)
    } else {
        (record.staging_identity.device, record.staging_identity.inode)
    };
    if (!record.provenance_file && !quarantine.snapshot_tree)
        || (quarantine.snapshot_checkout && !quarantine.snapshot_tree)
        || (quarantine.staging_device, quarantine.staging_inode) != expected_identity
        || quarantine.path.parent() != root.parent()
        || !absolute_normal_path(&quarantine.path)
        || !quarantine.path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
            name.starts_with(crate::staged_directory_removal::STAGED_DELETE_QUARANTINE_PREFIX)
        })
        || !quarantine_identity_is_valid(quarantine)
        || quarantine.holder.as_ref().is_some_and(|holder| {
            holder.path.parent() != root.parent()
                || !absolute_normal_path(&holder.path)
                || !holder.path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
                    name.starts_with(crate::staged_directory_removal::QUARANTINE_CLEANUP_PREFIX)
                })
                || holder.identity.0 == 0
                || holder.identity.1 == 0
        })
    {
        return Ok(crate::staged_directory_removal::QuarantineReconciliation::Unrecovered);
    }
    let identity = recorded_quarantine_identity(quarantine);
    if quarantine_is_pending(quarantine) {
        return crate::staged_directory_removal::reconcile_pending_quarantine(
            &root,
            &quarantine.path,
            identity.staged,
            !quarantine.snapshot_tree,
        )
        .map_err(prune_error);
    }
    if quarantine.snapshot_tree {
        return crate::staged_directory_removal::reconcile_snapshot_quarantine(
            &root,
            &quarantine.path,
            &identity,
            (!quarantine.snapshot_checkout).then_some(STAGED_CHECKOUT_DIRECTORY),
            quarantine.snapshot_checkout,
        )
        .map_err(prune_error);
    }
    crate::staged_directory_removal::reconcile_staged_directory_quarantine(
        &record.staging,
        &quarantine.path,
        identity.clone(),
        REMOVAL_PROVENANCE_FILE,
        MACOS_FINDER_FILE,
        |holder| {
            let mut recorded = identity;
            recorded.holder = Some(holder);
            record_removal_record_quarantine(marker, record, &quarantine.path, recorded)
        },
    )
    .map_err(prune_error)
}

#[cfg(unix)]
pub(super) fn recorded_quarantine_identity(
    quarantine: &RemovalQuarantine,
) -> crate::staged_directory_removal::StagedQuarantineIdentity {
    crate::staged_directory_removal::StagedQuarantineIdentity {
        staged: (quarantine.staging_device, quarantine.staging_inode),
        quarantine: (quarantine.quarantine_device, quarantine.quarantine_inode),
        stage_token: quarantine.stage_token_identity,
        sidecar: quarantine.sidecar_identity,
        holder: quarantine.holder.clone(),
    }
}

#[cfg(unix)]
pub(super) fn append_existing_quarantine_paths(
    quarantine: &RemovalQuarantine,
    unrecovered_markers: &mut Vec<String>,
) -> Result<(), Error> {
    let paths = std::iter::once(quarantine.path.as_path())
        .chain(quarantine.holder.as_ref().map(|holder| holder.path.as_path()));
    for path in paths {
        if present(std::fs::symlink_metadata(path))?.is_some() {
            unrecovered_markers.push(path_as_string(path, PRUNE_OPERATION)?);
        }
    }
    Ok(())
}

#[cfg(unix)]
fn staged_tree_depth_refusal(staging_path: &Path, error: &std::io::Error) -> Option<Error> {
    let deep_path = crate::merge_cleanup::staged_tree_depth_path(error)?;
    Some(Error::WorktreeStagedDeletionFailed {
        staging_path: staging_path.to_path_buf(),
        detail: format!(
            "{STAGED_TREE_DEPTH_REFUSAL} of {} components at {}",
            crate::staged_directory_removal::MAX_STAGED_TREE_DEPTH,
            deep_path.display()
        ),
        cause: StagedDeletionCause::StagedTreeDepth,
    })
}

pub(super) fn staged_deletion_failure(staging_path: &Path, error: &std::io::Error) -> Error {
    #[cfg(unix)]
    if let Some(refusal) = staged_tree_depth_refusal(staging_path, error) {
        return refusal;
    }
    Error::WorktreeStagedDeletionFailed {
        staging_path: staging_path.to_path_buf(),
        detail: format!("{}: {error}", staging_path.display()),
        cause: StagedDeletionCause::Other,
    }
}

pub(super) fn staged_tree_io_error(staging_path: &Path, error: &std::io::Error) -> Error {
    #[cfg(unix)]
    if let Some(refusal) = staged_tree_depth_refusal(staging_path, error) {
        return refusal;
    }
    #[cfg(not(unix))]
    let _ = staging_path;
    worktree_err(PRUNE_OPERATION, &error.to_string())
}

pub(super) fn record_staged_depth_refusal(
    result: Result<Option<String>, Error>,
    marker: &Path,
    depth_capped: &mut Vec<String>,
) -> Result<Option<String>, Error> {
    match result {
        Err(Error::WorktreeStagedDeletionFailed {
            cause: StagedDeletionCause::StagedTreeDepth,
            ..
        }) => {
            depth_capped.push(path_as_string(marker, PRUNE_OPERATION)?);
            Ok(None)
        }
        other => other,
    }
}

pub(super) fn remove_recorded_staging_directory(
    record: &RemovalRecord,
    marker: &Path,
) -> Result<bool, Error> {
    remove_staging_repository_identity(&record.staging, marker)?;
    #[cfg(not(unix))]
    let _ = marker;
    #[cfg(unix)]
    let snapshot_removed = !record.provenance_file
        || !staging_contents_match(&record.staging, Some(REMOVAL_PROVENANCE_FILE))?;
    #[cfg(unix)]
    let removed = if snapshot_removed {
        remove_identity_bound_staging_tree(
            &record.staging,
            (record.staging_identity.device, record.staging_identity.inode),
            record.provenance_file.then_some(REMOVAL_PROVENANCE_FILE),
            marker,
        )
    } else {
        crate::staged_directory_removal::remove_staged_directory_until_done(|| {
            crate::staged_directory_removal::remove_staged_directory_without_checkout_recorded(
                &record.staging,
                REMOVAL_PROVENANCE_FILE,
                MACOS_FINDER_FILE,
                (record.staging_identity.device, record.staging_identity.inode),
                |path, identity| record_removal_record_quarantine(marker, record, path, identity),
            )
        })
    };
    #[cfg(not(unix))]
    let removed = crate::staged_directory_removal::remove_staged_directory_without_checkout(
        &record.staging,
        record.provenance_file.then_some(REMOVAL_PROVENANCE_FILE),
        MACOS_FINDER_FILE,
    );
    let removed = removed.map_err(|error| staged_tree_io_error(&record.staging, &error))?;
    #[cfg(unix)]
    if removed {
        let RemovalRecordRead::Checkout(updated) = read_removal_record(marker) else {
            return Ok(false);
        };
        if let Some(quarantine) = &updated.quarantine
            && !matches!(
                reconcile_recorded_checkout_quarantine(marker, &updated, quarantine)?,
                crate::staged_directory_removal::QuarantineReconciliation::Removed
            )
        {
            return Ok(false);
        }
    }
    Ok(removed)
}

#[cfg(unix)]
pub(super) fn remove_identity_bound_staging_tree(
    staging: &Path,
    stage_identity: (u64, u64),
    protected: Option<&str>,
    marker: &Path,
) -> std::io::Result<bool> {
    let parent = staging.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let name = staging
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(std::io::ErrorKind::InvalidInput)?;
    crate::staged_directory_removal::remove_staged_directory_until_done(|| {
        let attempt = || -> std::io::Result<()> {
            let recorded = match read_removal_record(marker) {
                RemovalRecordRead::Checkout(record) => record.quarantine,
                RemovalRecordRead::Provenance(provenance) => provenance.quarantine,
                _ => return Err(std::io::ErrorKind::InvalidData.into()),
            };
            if let Some(quarantine) = recorded
                && quarantine.snapshot_tree
                && !quarantine.snapshot_checkout
            {
                if (quarantine.staging_device, quarantine.staging_inode) != stage_identity {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                let reconciliation = if quarantine_is_pending(&quarantine) {
                    crate::staged_directory_removal::reconcile_pending_quarantine(
                        staging,
                        &quarantine.path,
                        stage_identity,
                        false,
                    )?
                } else {
                    crate::staged_directory_removal::reconcile_snapshot_quarantine(
                        staging,
                        &quarantine.path,
                        &recorded_quarantine_identity(&quarantine),
                        Some(STAGED_CHECKOUT_DIRECTORY),
                        false,
                    )?
                };
                match reconciliation {
                    crate::staged_directory_removal::QuarantineReconciliation::Removed => {
                        return Ok(());
                    }
                    crate::staged_directory_removal::QuarantineReconciliation::Staged => {}
                    crate::staged_directory_removal::QuarantineReconciliation::Unrecovered => {
                        return Err(std::io::ErrorKind::InvalidData.into());
                    }
                }
            }
            let parent_metadata = std::fs::symlink_metadata(parent)?;
            if !parent_metadata.is_dir() {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            let parent_identity = (parent_metadata.dev(), parent_metadata.ino());
            let entries = crate::staged_directory_removal::record_staged_checkout_snapshot(
                parent,
                name,
                parent_identity,
                stage_identity,
            )?;
            crate::staged_directory_removal::remove_snapshot_directory_bound_all_recorded(
                staging,
                &entries,
                parent_identity,
                stage_identity,
                protected,
                |path, identity| record_snapshot_quarantine(marker, path, identity, false),
            )
        };
        match attempt() {
            Ok(()) => Ok(true),
            Err(error) if is_declined_removal_attempt(&error) => Ok(false),
            Err(error) => Err(error),
        }
    })
}

pub(super) fn remove_staging_repository_identity(
    staging: &Path,
    marker: &Path,
) -> Result<(), Error> {
    let path = staging.join(REMOVAL_REPOSITORY_IDENTITY_FILE);
    let common = marker
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| invalid_worktree(PRUNE_OPERATION, INVALID_REMOVAL_PROVENANCE))?;
    if !staging_repository_identity_matches(&path, common)? {
        return Ok(());
    }
    std::fs::remove_file(path).map_err(prune_error)
}

#[cfg(unix)]
fn is_late_write(error: &std::io::Error) -> bool {
    matches!(
        error.get_ref().and_then(|inner| inner.downcast_ref::<Error>()),
        Some(Error::MergeCleanupValidation {
            check: MergeCleanupCheck::WrittenAfterVerification,
            ..
        })
    )
}

#[cfg(unix)]
fn is_declined_removal_attempt(error: &std::io::Error) -> bool {
    !crate::merge_cleanup::is_staged_tree_depth_error(error)
        && !is_late_write(error)
        && matches!(
            error.kind(),
            std::io::ErrorKind::DirectoryNotEmpty
                | std::io::ErrorKind::InvalidData
                | std::io::ErrorKind::NotFound
        )
}
