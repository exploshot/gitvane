use super::*;

pub fn prune_worktrees(repo_path: &str) -> Result<WorktreePruneResult, Error> {
    let repo = open_repository(repo_path)?;
    let common = repo
        .commondir()
        .canonicalize()
        .map_err(|error| repository_directory_error(repo.commondir(), error))?;
    let _lease = crate::checkout_reservations::lock(repo_path)?;
    #[cfg(unix)]
    let recovery = crate::merge_cleanup::replay_merge_cleanup_quarantines(&repo)?;
    let names = repo.worktrees().map_err(|err| git_err(LIST_OPERATION, err))?;
    let mut checkout_parents = HashSet::new();
    let opened_checkout = repo.workdir().map(Path::to_path_buf);
    let mut unproved_listing_parents = HashSet::new();
    if let Some(workdir) = &opened_checkout {
        checkout_parents.insert(workdir.clone());
        unproved_listing_parents.insert(workdir.clone());
        if let Some(parent) = workdir.parent() {
            checkout_parents.insert(parent.to_path_buf());
            unproved_listing_parents.insert(parent.to_path_buf());
        }
    }
    for name in names.iter() {
        let name = worktree_name(name)?;
        let worktree = repo.find_worktree(name).map_err(|err| git_err(FIND_OPERATION, err))?;
        if let Some(parent) = worktree.path().parent() {
            checkout_parents.insert(parent.to_path_buf());
            if opened_checkout.as_deref().and_then(Path::parent) == Some(parent) {
                unproved_listing_parents.remove(parent);
            }
        }
    }

    let StagedRemovalRecovery {
        recovered: mut recovered_staged_paths,
        unrecovered: mut unrecovered_staged_paths,
        depth_capped,
        in_progress,
    } = recover_staged_removals(&common, &mut checkout_parents, &mut unproved_listing_parents)?;
    let mut completed_legacy_roots = Vec::new();
    for parent in &checkout_parents {
        if opened_checkout.as_deref() != Some(parent.as_path()) {
            continue;
        }
        let root = parent.join(REMOVAL_STAGING_DIRECTORY);
        let identity = match observe_removal_directory(&root)? {
            RemovalObservation::Missing => continue,
            RemovalObservation::Invalid => {
                unrecovered_staged_paths.push(path_as_string(&root, PRUNE_OPERATION)?);
                continue;
            }
            RemovalObservation::Directory(identity) => identity,
        };
        #[cfg(not(unix))]
        let _ = identity;
        let mut removable = true;
        for entry in std::fs::read_dir(&root).map_err(prune_error)? {
            let entry = entry.map_err(prune_error)?;
            if entry.file_name() != std::ffi::OsStr::new(MACOS_FINDER_FILE)
                || !entry.file_type().map_err(prune_error)?.is_file()
            {
                removable = false;
                break;
            }
        }
        if removable {
            let removed =
                crate::staged_directory_removal::remove_staged_directory_until_done(|| {
                    #[cfg(unix)]
                    {
                        crate::staged_directory_removal::remove_staged_directory_without_checkout(
                            &root,
                            None,
                            MACOS_FINDER_FILE,
                            (identity.device, identity.inode),
                        )
                    }
                    #[cfg(not(unix))]
                    {
                        crate::staged_directory_removal::remove_staged_directory_without_checkout(
                            &root,
                            None,
                            MACOS_FINDER_FILE,
                        )
                    }
                })
                .map_err(prune_error)?;
            if removed {
                completed_legacy_roots.push(path_as_string(&root, PRUNE_OPERATION)?);
            } else {
                unrecovered_staged_paths.push(path_as_string(&root, PRUNE_OPERATION)?);
            }
        }
    }
    recovered_staged_paths.sort();
    recovered_staged_paths.dedup();
    let names = repo.worktrees().map_err(|err| git_err(LIST_OPERATION, err))?;
    let mut pruned = Vec::new();
    for name in names.iter() {
        let name = worktree_name(name)?;
        let worktree = repo.find_worktree(name).map_err(|err| git_err(FIND_OPERATION, err))?;
        #[cfg(unix)]
        if recovery.reserves_checkout(worktree.path())? {
            continue;
        }
        if registration_prunable(&worktree)? {
            let record = worktree_record(&repo, &worktree)?;
            worktree.prune(None).map_err(|err| git_err(PRUNE_OPERATION, err))?;
            pruned.push(record);
        }
    }

    unrecovered_staged_paths.extend(list_unrecovered_staged_removals(
        &common,
        &checkout_parents,
        &unproved_listing_parents,
    )?);
    unrecovered_staged_paths
        .retain(|path| Path::new(path).file_name().is_none_or(|name| !in_progress.contains(name)));
    unrecovered_staged_paths.sort();
    unrecovered_staged_paths.dedup();
    let mut staged_path_outcomes = recovered_staged_paths
        .iter()
        .map(|path| StagedPathOutcome {
            path: path.clone(),
            status: StagedPathStatus::Completed,
            reason: None,
        })
        .chain(completed_legacy_roots.into_iter().map(|path| StagedPathOutcome {
            path,
            status: StagedPathStatus::Completed,
            reason: None,
        }))
        .chain(unrecovered_staged_paths.iter().map(|path| StagedPathOutcome {
            path: path.clone(),
            status: StagedPathStatus::RequiresAttention,
            reason: depth_capped.contains(path).then_some(StagedPathReason::StagedTreeDepth),
        }))
        .collect::<Vec<_>>();
    staged_path_outcomes.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(WorktreePruneResult {
        #[cfg(unix)]
        cleanup_recovery: recovery.outcomes,
        #[cfg(not(unix))]
        cleanup_recovery: Vec::new(),
        pruned_registrations: pruned,
        recovered_staged_paths,
        unrecovered_staged_paths,
        staged_path_outcomes,
    })
}

fn recover_staged_removals(
    common: &Path,
    checkout_parents: &mut HashSet<PathBuf>,
    unproved_listing_parents: &mut HashSet<PathBuf>,
) -> Result<StagedRemovalRecovery, Error> {
    let recovery = common.join(REMOVAL_RECOVERY_DIRECTORY);
    match std::fs::symlink_metadata(&recovery) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            return Ok(StagedRemovalRecovery {
                unrecovered: vec![path_as_string(&recovery, PRUNE_OPERATION)?],
                ..StagedRemovalRecovery::default()
            });
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(StagedRemovalRecovery::default());
        }
        Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    }
    let entries = std::fs::read_dir(&recovery).map_err(prune_error)?;
    let mut recovered = Vec::new();
    let mut unrecovered = Vec::new();
    let mut depth_capped = Vec::new();
    let mut in_progress = HashSet::new();
    for entry in entries {
        let entry = entry.map_err(prune_error)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(REMOVAL_STAGING_PREFIX)
            && !name.starts_with(REMOVAL_ADMIN_STAGING_PREFIX)
        {
            continue;
        }
        let marker = entry.path();
        let record = read_removal_record(&marker);
        #[cfg(unix)]
        let mut quarantine_paths = Vec::new();
        #[cfg(not(unix))]
        let quarantine_paths: Vec<String> = Vec::new();
        let result = match record {
            RemovalRecordRead::Checkout(record)
                if removal_record_matches(common, &marker, &record) =>
            {
                if staged_removal_in_progress(&record.staging)? {
                    in_progress.insert(entry.file_name());
                    continue;
                }
                let parent = record.checkout.parent().ok_or_else(|| {
                    invalid_worktree(PRUNE_OPERATION, WORKTREE_PATH_HAS_NO_PARENT)
                })?;
                checkout_parents.insert(parent.to_path_buf());
                unproved_listing_parents.insert(parent.to_path_buf());
                let result = record_staged_depth_refusal(
                    recover_staged_removal(&record, &marker),
                    &marker,
                    &mut depth_capped,
                )?;
                #[cfg(unix)]
                if result.is_none()
                    && let Some(quarantine) = &record.quarantine
                {
                    append_existing_quarantine_paths(quarantine, &mut quarantine_paths)?;
                }
                result
            }
            RemovalRecordRead::Admin(record)
                if admin_removal_record_matches(common, &marker, &record) =>
            {
                let parent = record.checkout.parent().ok_or_else(|| {
                    invalid_worktree(PRUNE_OPERATION, WORKTREE_PATH_HAS_NO_PARENT)
                })?;
                checkout_parents.insert(parent.to_path_buf());
                unproved_listing_parents.insert(parent.to_path_buf());
                recover_staged_admin(&record, &marker)?
            }
            RemovalRecordRead::Provenance(provenance) => {
                let result = record_staged_depth_refusal(
                    recover_provenance_removal(
                        common,
                        &marker,
                        &provenance,
                        checkout_parents,
                        unproved_listing_parents,
                    ),
                    &marker,
                    &mut depth_capped,
                )?;
                #[cfg(unix)]
                if result.is_none()
                    && let Some(quarantine) = &provenance.quarantine
                {
                    append_existing_quarantine_paths(quarantine, &mut quarantine_paths)?;
                }
                result
            }
            _ => None,
        };
        match result {
            Some(path) => recovered.push(path),
            None => {
                unrecovered.extend(quarantine_paths);
                if !matches!(
                    std::fs::symlink_metadata(&marker),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound
                ) {
                    unrecovered.push(path_as_string(&marker, PRUNE_OPERATION)?);
                }
            }
        }
    }
    recovered.sort();
    unrecovered.sort();
    Ok(StagedRemovalRecovery { recovered, unrecovered, depth_capped, in_progress })
}

pub(super) fn read_removal_record(path: &Path) -> RemovalRecordRead {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return RemovalRecordRead::Invalid;
    };
    if !metadata.is_file() || metadata.len() > MAX_REMOVAL_RECORD_BYTES {
        return RemovalRecordRead::Invalid;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return RemovalRecordRead::Invalid;
    };
    let Ok(opened) = file.metadata() else {
        return RemovalRecordRead::Invalid;
    };
    if !opened.is_file() {
        return RemovalRecordRead::Invalid;
    }
    #[cfg(unix)]
    if metadata.dev() != opened.dev() || metadata.ino() != opened.ino() {
        return RemovalRecordRead::Invalid;
    }
    let mut bytes = Vec::new();
    if file.take(MAX_REMOVAL_RECORD_BYTES + 1).read_to_end(&mut bytes).is_err() {
        return RemovalRecordRead::Invalid;
    }
    if bytes.len() as u64 > MAX_REMOVAL_RECORD_BYTES {
        return RemovalRecordRead::Invalid;
    }
    let Some(name) = path.file_name() else {
        return RemovalRecordRead::Invalid;
    };
    if name.to_string_lossy().starts_with(REMOVAL_ADMIN_STAGING_PREFIX) {
        match serde_json::from_slice(&bytes) {
            Ok(record) => RemovalRecordRead::Admin(record),
            Err(_) => RemovalRecordRead::Invalid,
        }
    } else {
        match serde_json::from_slice::<RemovalRecord>(&bytes) {
            Ok(record) => RemovalRecordRead::Checkout(record),
            Err(_) if bytes.len() as u64 <= MAX_REMOVAL_PROVENANCE_BYTES => {
                match serde_json::from_slice(&bytes) {
                    Ok(provenance) => RemovalRecordRead::Provenance(provenance),
                    Err(_) => RemovalRecordRead::Invalid,
                }
            }
            Err(_) => RemovalRecordRead::Invalid,
        }
    }
}

fn removal_record_matches(common: &Path, marker: &Path, record: &RemovalRecord) -> bool {
    let Some(checkout_parent) = record.checkout.parent() else {
        return false;
    };
    let Some(admin_name) = record.admin.file_name() else {
        return false;
    };
    let legacy_staging_root = checkout_parent.join(REMOVAL_STAGING_DIRECTORY);
    record.version == REMOVAL_RECORD_VERSION
        && record.staging.file_name() != Some(std::ffi::OsStr::new(REMOVAL_STAGING_DIRECTORY))
        && (record.staging.parent() == Some(checkout_parent)
            || (record.provenance_file && record.staging.parent() == Some(common))
            || (record.staging.parent() == Some(legacy_staging_root.as_path())
                && std::fs::symlink_metadata(&legacy_staging_root)
                    .is_ok_and(|metadata| metadata.is_dir())))
        && record.checkout.is_absolute()
        && record.staging.is_absolute()
        && record.admin.is_absolute()
        && record.staged_admin.is_absolute()
        && ![&record.checkout, &record.staging, &record.admin, &record.staged_admin]
            .iter()
            .any(|path| has_parent_component(path))
        && record.staging.file_name() == marker.file_name()
        && removal_path_matches(&record.admin, &common.join(WORKTREE_ADMIN_DIR).join(admin_name))
        && record.staged_admin.parent().is_some_and(|parent| removal_path_matches(parent, common))
        && record
            .staged_admin
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(REMOVAL_ADMIN_STAGING_PREFIX))
}

fn admin_removal_record_matches(common: &Path, marker: &Path, record: &AdminRemovalRecord) -> bool {
    let Some(admin_name) = record.admin.file_name() else {
        return false;
    };
    record.version == REMOVAL_RECORD_VERSION
        && record.checkout.is_absolute()
        && record.checkout.parent().is_some()
        && record.admin.is_absolute()
        && record.staged_admin.is_absolute()
        && ![&record.checkout, &record.admin, &record.staged_admin]
            .iter()
            .any(|path| has_parent_component(path))
        && removal_path_matches(&record.admin, &common.join(WORKTREE_ADMIN_DIR).join(admin_name))
        && record.staged_admin.parent().is_some_and(|parent| removal_path_matches(parent, common))
        && record.staged_admin.file_name() == marker.file_name()
}

fn recover_staged_admin(
    record: &AdminRemovalRecord,
    marker: &Path,
) -> Result<Option<String>, Error> {
    let admin = match_removal_directory(&record.admin, &record.admin_identity)?;
    let staged_admin = match_removal_directory(&record.staged_admin, &record.admin_identity)?;
    if (!record.registration_only
        && !matches!(observe_removal_directory(&record.checkout)?, RemovalObservation::Missing))
        || admin == RemovalMatch::Mismatch
        || staged_admin == RemovalMatch::Mismatch
        || (admin == RemovalMatch::Present && staged_admin == RemovalMatch::Present)
    {
        return Ok(None);
    }
    if record.registration_only {
        let checkout_accessible = match std::fs::read_dir(&record.checkout) {
            Ok(_) => true,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::PermissionDenied
                        | std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::NotADirectory
                ) =>
            {
                false
            }
            Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
        };
        if checkout_accessible {
            let expected_gitdir = format!("{GITDIR_PREFIX}{}", record.admin.display());
            let checkout_gitlink = record.checkout.join(GITLINK_FILE);
            let expected_gitlink = path_as_string(&checkout_gitlink, PRUNE_OPERATION)?;
            let registered_admin = if staged_admin == RemovalMatch::Present {
                &record.staged_admin
            } else if admin == RemovalMatch::Present {
                &record.admin
            } else {
                return Ok(None);
            };
            if !removal_link_matches(&checkout_gitlink, &expected_gitdir, false)
                || !removal_link_matches(
                    &registered_admin.join(GITDIR_FILE),
                    &expected_gitlink,
                    false,
                )
            {
                return Ok(None);
            }
            if staged_admin == RemovalMatch::Present {
                std::fs::rename(&record.staged_admin, &record.admin).map_err(prune_error)?;
            }
            remove_removal_record(marker, PRUNE_OPERATION)?;
            return Ok(Some(path_as_string(&record.staged_admin, PRUNE_OPERATION)?));
        }
    }
    if admin == RemovalMatch::Present {
        let expected = record.checkout.join(GITLINK_FILE);
        let matches = if record.registration_only {
            inaccessible_registration_link_matches(
                &record.admin.join(GITDIR_FILE),
                &expected,
                false,
            )
        } else {
            removal_link_matches(
                &record.admin.join(GITDIR_FILE),
                &path_as_string(&expected, PRUNE_OPERATION)?,
                false,
            )
        };
        if !matches {
            return Ok(None);
        }
        if record.registration_only && admin_modules_present(&record.admin)? {
            return Err(worktree_err(PRUNE_OPERATION, NESTED_REPOSITORY_BLOCKER));
        }
        std::fs::rename(&record.admin, &record.staged_admin).map_err(prune_error)?;
    }
    if staged_admin == RemovalMatch::Present || admin == RemovalMatch::Present {
        let expected = record.checkout.join(GITLINK_FILE);
        let matches = if record.registration_only {
            inaccessible_registration_link_matches(
                &record.staged_admin.join(GITDIR_FILE),
                &expected,
                true,
            )
        } else {
            removal_link_matches(
                &record.staged_admin.join(GITDIR_FILE),
                &path_as_string(&expected, PRUNE_OPERATION)?,
                true,
            )
        };
        if staged_admin == RemovalMatch::Present && !matches {
            return Ok(None);
        }
        if record.registration_only && admin_modules_present(&record.staged_admin)? {
            return Err(worktree_err(PRUNE_OPERATION, NESTED_REPOSITORY_BLOCKER));
        }
        remove_staged_directory(&record.staged_admin).map_err(prune_error)?;
    }
    remove_removal_record(marker, PRUNE_OPERATION)?;
    Ok(Some(path_as_string(&record.staged_admin, PRUNE_OPERATION)?))
}

fn recover_staged_removal(record: &RemovalRecord, marker: &Path) -> Result<Option<String>, Error> {
    #[cfg(unix)]
    if let Some(quarantine) = &record.quarantine {
        match reconcile_recorded_checkout_quarantine(marker, record, quarantine)? {
            crate::staged_directory_removal::QuarantineReconciliation::Unrecovered => {
                return Ok(None);
            }
            crate::staged_directory_removal::QuarantineReconciliation::Removed
                if quarantine.snapshot_checkout =>
            {
                clear_snapshot_checkout_quarantine(
                    marker,
                    &record.staging.join(STAGED_CHECKOUT_DIRECTORY),
                    (record.checkout_identity.device, record.checkout_identity.inode),
                    true,
                )
                .map_err(prune_error)?;
            }
            _ => {}
        }
    }
    let staged = record.staging.join(STAGED_CHECKOUT_DIRECTORY);
    let mut checkout = match_removal_directory(&record.checkout, &record.checkout_identity)?;
    let staging = match_removal_directory(&record.staging, &record.staging_identity)?;
    let staged_checkout = match_removal_directory(&staged, &record.checkout_identity)?;
    let mut admin = match_removal_directory(&record.admin, &record.admin_identity)?;
    let staged_admin = match_removal_directory(&record.staged_admin, &record.admin_identity)?;
    let gitlink = format!("{GITDIR_PREFIX}{}", record.admin.display());
    if staged_admin == RemovalMatch::Missing {
        let added_again = checkout == RemovalMatch::Mismatch
            && removal_link_matches(&record.checkout.join(GITLINK_FILE), &gitlink, false);
        if admin == RemovalMatch::Mismatch || added_again {
            admin = RemovalMatch::Missing;
        }
        if admin == RemovalMatch::Missing && checkout == RemovalMatch::Mismatch {
            checkout = RemovalMatch::Missing;
        }
    }
    if [&checkout, &staging, &staged_checkout, &admin, &staged_admin]
        .iter()
        .any(|state| **state == RemovalMatch::Mismatch)
        || (checkout == RemovalMatch::Present && staged_checkout == RemovalMatch::Present)
        || (admin == RemovalMatch::Present && staged_admin == RemovalMatch::Present)
        || (staged_checkout == RemovalMatch::Present && staging == RemovalMatch::Missing)
        || (staging == RemovalMatch::Present
            && record.provenance_file
            && !staging_provenance_matches(&record.staging, marker)?)
    {
        return Ok(None);
    }
    let expected_admin_link = path_as_string(&record.checkout.join(GITLINK_FILE), PRUNE_OPERATION)?;
    if admin == RemovalMatch::Present
        && !removal_link_matches(&record.admin.join(GITDIR_FILE), &expected_admin_link, false)
    {
        return Ok(None);
    }
    if staged_admin == RemovalMatch::Present
        && !removal_link_matches(&record.staged_admin.join(GITDIR_FILE), &expected_admin_link, true)
    {
        return Ok(None);
    }
    if staged_checkout == RemovalMatch::Present
        && !removal_link_matches(
            &staged.join(GITLINK_FILE),
            &gitlink,
            admin == RemovalMatch::Missing,
        )
    {
        return Ok(None);
    }
    if checkout == RemovalMatch::Present {
        if staged_admin == RemovalMatch::Present || admin == RemovalMatch::Missing {
            return Ok(None);
        }
        if staging == RemovalMatch::Present && !remove_recorded_staging_directory(record, marker)? {
            return Ok(None);
        }
        remove_removal_record(marker, PRUNE_OPERATION)?;
        return Ok(Some(path_as_string(&record.staging, PRUNE_OPERATION)?));
    }
    if admin == RemovalMatch::Present && admin_modules_present(&record.admin)?
        || staged_admin == RemovalMatch::Present && admin_modules_present(&record.staged_admin)?
    {
        return Ok(None);
    }
    if admin == RemovalMatch::Present {
        std::fs::rename(&record.admin, &record.staged_admin).map_err(prune_error)?;
    }
    if staged_checkout == RemovalMatch::Present {
        #[cfg(unix)]
        let removal = remove_recorded_checkout(record, marker);
        #[cfg(not(unix))]
        let removal = remove_recorded_checkout(record, marker);
        match removal {
            Ok(()) => {}
            #[cfg(unix)]
            Err(error) if crate::merge_cleanup::is_staged_tree_depth_error(&error) => {
                return Err(staged_tree_io_error(&record.staging, &error));
            }
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                return Ok(None);
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::InvalidData
                        | std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(staged_tree_io_error(&record.staging, &error)),
        }
    }
    if staging == RemovalMatch::Present && !remove_recorded_staging_directory(record, marker)? {
        return Ok(None);
    }
    if staged_admin == RemovalMatch::Present || admin == RemovalMatch::Present {
        remove_staged_directory(&record.staged_admin).map_err(prune_error)?;
    }
    remove_removal_record(marker, PRUNE_OPERATION)?;
    Ok(Some(path_as_string(&record.staging, PRUNE_OPERATION)?))
}

pub(super) fn staging_contents_match(
    path: &Path,
    provenance_name: Option<&str>,
) -> Result<bool, Error> {
    let Some(entries) = present(std::fs::read_dir(path))? else {
        return Ok(false);
    };
    for entry in entries {
        let entry = entry.map_err(prune_error)?;
        let name = entry.file_name();
        if name.as_os_str() == std::ffi::OsStr::new(STAGED_CHECKOUT_DIRECTORY) {
            continue;
        }
        if (name.as_os_str() != std::ffi::OsStr::new(MACOS_FINDER_FILE)
            && !provenance_name
                .is_some_and(|provenance| name.as_os_str() == std::ffi::OsStr::new(provenance))
            && !provenance_name.is_some_and(|_| {
                name.as_os_str() == std::ffi::OsStr::new(REMOVAL_REPOSITORY_IDENTITY_FILE)
            }))
            || !entry.file_type().map_err(prune_error)?.is_file()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn staging_provenance_matches(staging: &Path, marker: &Path) -> Result<bool, Error> {
    let token = staging.join(REMOVAL_PROVENANCE_FILE);
    let Some(name) = staging.file_name() else {
        return Ok(false);
    };
    let metadata = match std::fs::symlink_metadata(&token) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    };
    if !metadata.is_file() || metadata.len() != name.as_encoded_bytes().len() as u64 {
        return Ok(false);
    }
    let bytes = std::fs::read(&token).map_err(prune_error)?;
    if bytes.as_slice() != name.as_encoded_bytes() {
        return Ok(false);
    }
    let identity = staging.join(REMOVAL_REPOSITORY_IDENTITY_FILE);
    match std::fs::symlink_metadata(&identity) {
        Ok(_) => {
            let common = marker
                .parent()
                .and_then(Path::parent)
                .ok_or_else(|| invalid_worktree(PRUNE_OPERATION, INVALID_REMOVAL_PROVENANCE))?;
            staging_repository_identity_matches(&identity, common)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    }
}

fn recover_provenance_removal(
    common: &Path,
    marker: &Path,
    provenance: &RemovalProvenance,
    checkout_parents: &mut HashSet<PathBuf>,
    unproved_listing_parents: &mut HashSet<PathBuf>,
) -> Result<Option<String>, Error> {
    if !provenance_paths_match(common, marker, provenance)? {
        return Ok(None);
    }
    if provenance.setup_pending {
        return recover_pending_removal_setup(marker, provenance);
    }
    let parent = provenance
        .original_checkout
        .parent()
        .ok_or_else(|| invalid_worktree(PRUNE_OPERATION, WORKTREE_PATH_HAS_NO_PARENT))?;
    checkout_parents.insert(parent.to_path_buf());
    unproved_listing_parents.insert(parent.to_path_buf());
    #[cfg(unix)]
    if let Some(quarantine) = &provenance.quarantine {
        let quarantine_present = present(std::fs::symlink_metadata(&quarantine.path))?.is_some();
        if quarantine_present && !quarantine_provenance_is_verifiable(provenance, quarantine)? {
            return Ok(None);
        }
        match reconcile_recorded_removal_quarantine(marker, provenance, quarantine)
            .map_err(prune_error)?
        {
            crate::staged_directory_removal::QuarantineReconciliation::Staged => {}
            crate::staged_directory_removal::QuarantineReconciliation::Removed => {
                if quarantine.snapshot_checkout {
                    clear_snapshot_checkout_quarantine(
                        marker,
                        &provenance.staging_directory.join(STAGED_CHECKOUT_DIRECTORY),
                        (quarantine.staging_device, quarantine.staging_inode),
                        true,
                    )
                    .map_err(prune_error)?;
                } else {
                    remove_removal_record(marker, PRUNE_OPERATION)?;
                    return Ok(Some(path_as_string(
                        &provenance.staging_directory,
                        PRUNE_OPERATION,
                    )?));
                }
            }
            crate::staged_directory_removal::QuarantineReconciliation::Unrecovered => {
                return Ok(None);
            }
        }
    }
    let Some(validated) = validated_staged_provenance(provenance)? else {
        return Ok(None);
    };
    if validated.staged_checkout_present {
        #[cfg(unix)]
        if !recover_staged_checkout(&provenance.staging_directory, &validated, marker)? {
            return Ok(None);
        }
        #[cfg(not(unix))]
        return Ok(None);
    }
    let identity = provenance.staging_directory.join(REMOVAL_REPOSITORY_IDENTITY_FILE);
    match std::fs::symlink_metadata(&identity) {
        Ok(_) => {
            if !staging_repository_identity_matches(&identity, common)? {
                return Ok(None);
            }
            remove_staging_repository_identity(&provenance.staging_directory, marker)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    }
    #[cfg(unix)]
    let snapshot_removed =
        !staging_contents_match(&provenance.staging_directory, Some(REMOVAL_PROVENANCE_FILE))?;
    #[cfg(unix)]
    let removed = if snapshot_removed {
        remove_identity_bound_staging_tree(
            &provenance.staging_directory,
            validated.staging_identity,
            Some(REMOVAL_PROVENANCE_FILE),
            marker,
        )
    } else {
        crate::staged_directory_removal::remove_staged_directory_until_done(|| {
            crate::staged_directory_removal::remove_staged_directory_without_checkout_recorded(
                &provenance.staging_directory,
                REMOVAL_PROVENANCE_FILE,
                MACOS_FINDER_FILE,
                validated.staging_identity,
                |path, identity| record_removal_quarantine(marker, provenance, path, identity),
            )
        })
    };
    #[cfg(not(unix))]
    let removed = crate::staged_directory_removal::remove_staged_directory_without_checkout(
        &provenance.staging_directory,
        Some(REMOVAL_PROVENANCE_FILE),
        MACOS_FINDER_FILE,
    );
    if !removed.map_err(|error| staged_tree_io_error(&provenance.staging_directory, &error))? {
        return Ok(None);
    }
    #[cfg(unix)]
    if let RemovalRecordRead::Provenance(recorded) = read_removal_record(marker) {
        if let Some(quarantine) = &recorded.quarantine
            && !matches!(
                reconcile_recorded_removal_quarantine(marker, &recorded, quarantine)
                    .map_err(prune_error)?,
                crate::staged_directory_removal::QuarantineReconciliation::Removed
            )
        {
            return Ok(None);
        }
    } else {
        return Ok(None);
    }
    remove_removal_record(marker, PRUNE_OPERATION)?;
    Ok(Some(path_as_string(&provenance.staging_directory, PRUNE_OPERATION)?))
}

fn recover_pending_removal_setup(
    marker: &Path,
    provenance: &RemovalProvenance,
) -> Result<Option<String>, Error> {
    let recoverable = match observe_removal_directory(&provenance.admin)? {
        RemovalObservation::Missing => true,
        RemovalObservation::Directory(_) => {
            matches!(
                observe_removal_directory(&provenance.original_checkout)?,
                RemovalObservation::Directory(_)
            ) && worktree_links_match(&provenance.admin, &provenance.original_checkout)?
        }
        RemovalObservation::Invalid => false,
    };
    if provenance.quarantine.is_some() || !recoverable {
        return Ok(None);
    }
    #[cfg(unix)]
    let mut stage_identity = None;
    let removed = crate::staged_directory_removal::remove_staged_directory_until_done(|| {
        match std::fs::symlink_metadata(&provenance.staging_directory) {
            Ok(metadata) if metadata.is_dir() => {
                #[cfg(unix)]
                {
                    let identity = (metadata.dev(), metadata.ino());
                    if stage_identity.is_some_and(|recorded| recorded != identity) {
                        return Err(std::io::ErrorKind::InvalidData.into());
                    }
                    stage_identity = Some(identity);
                }
            }
            Ok(_) => return Err(std::io::ErrorKind::InvalidData.into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(error),
        }
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(&provenance.staging_directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if ![REMOVAL_PROVENANCE_FILE, REMOVAL_REPOSITORY_IDENTITY_FILE, MACOS_FINDER_FILE]
                .iter()
                .any(|allowed| name == std::ffi::OsStr::new(*allowed))
                || !entry.file_type()?.is_file()
            {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            paths.push(entry.path());
        }
        for path in paths {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        #[cfg(unix)]
        {
            let metadata = std::fs::symlink_metadata(&provenance.staging_directory)?;
            if !metadata.is_dir() || stage_identity != Some((metadata.dev(), metadata.ino())) {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
        }
        match std::fs::remove_dir(&provenance.staging_directory) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => Ok(false),
            Err(error) => Err(error),
        }
    });
    match removed {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => return Ok(None),
        Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    }
    #[cfg(unix)]
    {
        let parent = provenance
            .staging_directory
            .parent()
            .ok_or_else(|| invalid_worktree(PRUNE_OPERATION, INVALID_REMOVAL_STAGING_DIRECTORY))?;
        std::fs::File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(prune_error)?;
    }
    remove_removal_record(marker, PRUNE_OPERATION)?;
    Ok(Some(path_as_string(&provenance.staging_directory, PRUNE_OPERATION)?))
}

#[cfg(unix)]
fn recover_staged_checkout(
    staging: &Path,
    validated: &ValidatedRemovalProvenance,
    marker: &Path,
) -> Result<bool, Error> {
    let Some(checkout_identity) = validated.checkout_identity else {
        return Ok(false);
    };
    match remove_checkout_with_retry(
        staging,
        validated.staging_identity,
        checkout_identity,
        Some(&validated.checkout_entries),
        None,
        marker,
    ) {
        Ok(()) => Ok(true),
        Err(error) if crate::merge_cleanup::is_staged_tree_depth_error(&error) => {
            Err(staged_tree_io_error(staging, &error))
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::InvalidData
                    | std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::NotADirectory
                    | std::io::ErrorKind::DirectoryNotEmpty
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(staged_tree_io_error(staging, &error)),
    }
}

fn provenance_paths_match(
    common: &Path,
    marker: &Path,
    provenance: &RemovalProvenance,
) -> Result<bool, Error> {
    let marker_name = marker.file_name().and_then(|name| name.to_str());
    let Some(name) = marker_name.filter(|name| name.starts_with(REMOVAL_STAGING_PREFIX)) else {
        return Ok(false);
    };
    if name == REMOVAL_STAGING_DIRECTORY {
        return Ok(false);
    }
    if provenance.repository_identity.as_path() != common
        || provenance.token != name
        || provenance.staging_directory.file_name().and_then(|name| name.to_str()) != Some(name)
        || !provenance.original_checkout.parent().is_some_and(|parent| {
            provenance.staging_directory.parent() == Some(parent)
                || provenance.staging_directory.parent()
                    == Some(parent.join(REMOVAL_STAGING_DIRECTORY).as_path())
                || provenance.staging_directory.parent() == Some(common)
        })
        || provenance.admin.parent() != Some(common.join(WORKTREE_ADMIN_DIR).as_path())
        || !absolute_normal_path(&provenance.original_checkout)
        || !absolute_normal_path(&provenance.admin)
        || !absolute_normal_path(&provenance.staging_directory)
        || provenance.quarantine.as_ref().is_some_and(|quarantine| {
            quarantine.path.parent()
                != if quarantine.snapshot_checkout {
                    Some(provenance.staging_directory.as_path())
                } else {
                    provenance.staging_directory.parent()
                }
                || (quarantine.snapshot_checkout && !quarantine.snapshot_tree)
                || !quarantine.path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
                    name.starts_with(
                        crate::staged_directory_removal::STAGED_DELETE_QUARANTINE_PREFIX,
                    )
                })
                || !absolute_normal_path(&quarantine.path)
                || quarantine.path == provenance.staging_directory
                || quarantine.path == provenance.staging_directory.join(STAGED_CHECKOUT_DIRECTORY)
                || quarantine.staging_device == 0
                || quarantine.staging_inode == 0
                || !quarantine_identity_is_valid(quarantine)
                || quarantine
                    .stage_token_identity
                    .is_some_and(|(device, inode)| device == 0 || inode == 0)
                || quarantine
                    .sidecar_identity
                    .is_some_and(|(device, inode)| device == 0 || inode == 0)
                || quarantine.holder.as_ref().is_some_and(|holder| {
                    holder.path.parent() != quarantine.path.parent()
                        || !holder.path.file_name().and_then(|name| name.to_str()).is_some_and(
                            |name| {
                                name.starts_with(
                                    crate::staged_directory_removal::QUARANTINE_CLEANUP_PREFIX,
                                )
                            },
                        )
                        || !absolute_normal_path(&holder.path)
                        || holder.identity.0 == 0
                        || holder.identity.1 == 0
                })
        })
    {
        return Ok(false);
    }
    let staging_root = provenance
        .staging_directory
        .parent()
        .ok_or_else(|| invalid_worktree(PRUNE_OPERATION, INVALID_REMOVAL_PROVENANCE))?;
    let Some(root_metadata) = present(std::fs::symlink_metadata(staging_root))? else {
        return Ok(false);
    };
    if !root_metadata.is_dir() {
        return Ok(false);
    }
    let checkout_parent = provenance
        .original_checkout
        .parent()
        .ok_or_else(|| invalid_worktree(PRUNE_OPERATION, INVALID_REMOVAL_PROVENANCE))?;
    let Some(canonical_parent) = present(checkout_parent.canonicalize())? else {
        return Ok(false);
    };
    let Some(canonical_staging_root) = present(staging_root.canonicalize())? else {
        return Ok(false);
    };
    if canonical_staging_root != canonical_parent
        && canonical_staging_root != canonical_parent.join(REMOVAL_STAGING_DIRECTORY)
        && canonical_staging_root != common
    {
        return Ok(false);
    }
    Ok(true)
}

fn validated_staged_provenance(
    provenance: &RemovalProvenance,
) -> Result<Option<ValidatedRemovalProvenance>, Error> {
    validated_removal_provenance_at(
        provenance,
        &provenance.staging_directory,
        &provenance.staging_directory,
    )
}

#[cfg(unix)]
fn quarantine_provenance_is_verifiable(
    provenance: &RemovalProvenance,
    quarantine: &RemovalQuarantine,
) -> Result<bool, Error> {
    if quarantine.snapshot_tree {
        return Ok(true);
    }
    let expected = (quarantine.staging_device, quarantine.staging_inode);
    let staged = &provenance.staging_directory;
    if quarantine_is_pending(quarantine) {
        return Ok(validated_removal_provenance_at(provenance, staged, staged)?
            .is_some_and(|validated| validated.staging_identity == expected));
    }
    if validated_removal_provenance_at(provenance, staged, staged)?
        .is_some_and(|validated| validated.staging_identity == expected)
    {
        return Ok(true);
    }
    let moved = quarantine.path.join(&provenance.token);
    for token_directory in [&moved, &quarantine.path] {
        if validated_removal_provenance_at(provenance, &moved, token_directory)?
            .is_some_and(|validated| validated.staging_identity == expected)
        {
            return Ok(true);
        }
    }
    crate::staged_directory_removal::recorded_token_only_quarantine_is_verifiable(
        staged,
        &quarantine.path,
        &recorded_quarantine_identity(quarantine),
    )
    .map_err(prune_error)
}

fn validated_removal_provenance_at(
    provenance: &RemovalProvenance,
    staging_directory: &Path,
    token_directory: &Path,
) -> Result<Option<ValidatedRemovalProvenance>, Error> {
    let staging_root = staging_directory
        .parent()
        .ok_or_else(|| invalid_worktree(PRUNE_OPERATION, INVALID_REMOVAL_PROVENANCE))?;
    let Some(root_metadata) = present(std::fs::symlink_metadata(staging_root))? else {
        return Ok(None);
    };
    let Some(staging_metadata) = present(std::fs::symlink_metadata(staging_directory))? else {
        return Ok(None);
    };
    if !root_metadata.is_dir() || !staging_metadata.is_dir() {
        return Ok(None);
    }
    let token_path = token_directory.join(REMOVAL_PROVENANCE_FILE);
    let Some(token_metadata) = present(std::fs::symlink_metadata(&token_path))? else {
        return Ok(None);
    };
    if !token_metadata.is_file() || token_metadata.len() != provenance.token.len() as u64 {
        return Ok(None);
    }
    let Some(token) = present(std::fs::read_to_string(&token_path))? else {
        return Ok(None);
    };
    if token != provenance.token {
        return Ok(None);
    }
    let staged_checkout = staging_directory.join(STAGED_CHECKOUT_DIRECTORY);
    #[cfg(unix)]
    let mut checkout_identity = None;
    #[cfg(unix)]
    let mut checkout_entries = Vec::new();
    let staged_checkout_present = match std::fs::symlink_metadata(&staged_checkout) {
        Ok(metadata) if metadata.is_dir() => {
            #[cfg(unix)]
            {
                checkout_identity = Some((metadata.dev(), metadata.ino()));
            }
            if !staged_checkout_gitlink_matches(
                &staged_checkout.join(GITLINK_FILE),
                &provenance.admin,
            )? {
                return Ok(None);
            }
            #[cfg(unix)]
            {
                let recorded = crate::staged_directory_removal::record_staged_checkout_snapshot(
                    staging_directory,
                    STAGED_CHECKOUT_DIRECTORY,
                    (staging_metadata.dev(), staging_metadata.ino()),
                    (metadata.dev(), metadata.ino()),
                );
                checkout_entries = match recorded {
                    Ok(entries) => entries,
                    Err(error) if crate::merge_cleanup::is_staged_tree_depth_error(&error) => {
                        return Err(staged_tree_io_error(staging_directory, &error));
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::InvalidData
                                | std::io::ErrorKind::NotFound
                                | std::io::ErrorKind::NotADirectory
                        ) =>
                    {
                        return Ok(None);
                    }
                    Err(error) => return Err(staged_tree_io_error(staging_directory, &error)),
                };
            }
            true
        }
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    };
    Ok(Some(ValidatedRemovalProvenance {
        staged_checkout_present,
        #[cfg(unix)]
        staging_identity: (staging_metadata.dev(), staging_metadata.ino()),
        #[cfg(unix)]
        checkout_identity,
        #[cfg(unix)]
        checkout_entries,
    }))
}

pub(super) fn staged_checkout_gitlink_matches(
    gitlink_path: &Path,
    admin: &Path,
) -> Result<bool, Error> {
    let Some(metadata) = present(std::fs::symlink_metadata(gitlink_path))? else {
        return Ok(false);
    };
    if !metadata.is_file() {
        return Ok(false);
    }
    let Some(bytes) = read_link_bytes(gitlink_path, PRUNE_OPERATION)? else {
        return Ok(false);
    };
    if bytes.len() > MAX_WORKTREE_LINK_BYTES {
        return Ok(false);
    }
    let Ok(link) = String::from_utf8(bytes) else {
        return Ok(false);
    };
    Ok(link
        .trim_end_matches('\n')
        .strip_prefix(GITDIR_PREFIX)
        .is_some_and(|path| removal_path_matches(Path::new(path), admin)))
}

pub(super) fn absolute_normal_path(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
}

fn list_unrecovered_staged_removals(
    common: &Path,
    checkout_parents: &HashSet<PathBuf>,
    unproved_listing_parents: &HashSet<PathBuf>,
) -> Result<Vec<String>, Error> {
    let mut paths = HashSet::new();
    for entry in std::fs::read_dir(common).map_err(prune_error)? {
        let entry = entry.map_err(prune_error)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(REMOVAL_ADMIN_STAGING_PREFIX)
            || (name != REMOVAL_RECOVERY_DIRECTORY
                && name != REMOVAL_STAGING_DIRECTORY
                && name.starts_with(REMOVAL_STAGING_PREFIX)
                && listed_staging_belongs_to_repository(common, &entry.path(), &name, false)?)
        {
            paths.insert(path_as_string(&entry.path(), PRUNE_OPERATION)?);
        }
    }
    for parent in checkout_parents {
        let staging_root = parent.join(REMOVAL_STAGING_DIRECTORY);
        let staging_root_is_directory = match std::fs::symlink_metadata(&staging_root) {
            Ok(metadata) if metadata.is_dir() => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Ok(_) => false,
            Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
        };
        for root in [parent.as_path(), staging_root.as_path()] {
            if root == staging_root.as_path() && !staging_root_is_directory {
                continue;
            }
            let Some(entries) = present(std::fs::read_dir(root))? else {
                continue;
            };
            for entry in entries {
                let entry = entry.map_err(prune_error)?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if (!name.starts_with(REMOVAL_STAGING_PREFIX)
                    && !name.starts_with(
                        crate::staged_directory_removal::STAGED_DELETE_QUARANTINE_PREFIX,
                    )
                    && !name
                        .starts_with(crate::staged_directory_removal::QUARANTINE_CLEANUP_PREFIX))
                    || name == REMOVAL_STAGING_DIRECTORY
                {
                    continue;
                }
                if !listed_staging_belongs_to_repository(
                    common,
                    &entry.path(),
                    &name,
                    root == staging_root.as_path() || !unproved_listing_parents.contains(parent),
                )? {
                    continue;
                }
                paths.insert(path_as_string(&entry.path(), PRUNE_OPERATION)?);
            }
        }
    }
    let mut paths = paths.into_iter().collect::<Vec<_>>();
    paths.sort();
    Ok(paths)
}

fn listed_staging_belongs_to_repository(
    common: &Path,
    path: &Path,
    name: &str,
    require_proof: bool,
) -> Result<bool, Error> {
    let Some(entry_metadata) = present(std::fs::symlink_metadata(path))? else {
        return Ok(false);
    };
    let mut just_created = false;
    if entry_metadata.is_dir() {
        just_created = match present(std::fs::read_dir(path))? {
            Some(mut entries) => entries.next().transpose().map_err(prune_error)?.is_none(),
            None => true,
        };
        let identity = path.join(REMOVAL_REPOSITORY_IDENTITY_FILE);
        if present(std::fs::symlink_metadata(&identity))?.is_some() {
            return staging_repository_identity_matches(&identity, common);
        }
    }
    let recovery = common.join(REMOVAL_RECOVERY_DIRECTORY);
    let entries = match std::fs::read_dir(recovery) {
        Ok(entries) => Some(entries),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(worktree_err(PRUNE_OPERATION, &error.to_string())),
    };
    if let Some(entries) = entries {
        for entry in entries {
            let entry = entry.map_err(prune_error)?;
            let marker = entry.path();
            match read_removal_record(&marker) {
                RemovalRecordRead::Checkout(record)
                    if removal_record_matches(common, &marker, &record) =>
                {
                    if record.staging == path
                        || record.quarantine.as_ref().is_some_and(|quarantine| {
                            quarantine.path == path
                                || quarantine
                                    .holder
                                    .as_ref()
                                    .is_some_and(|holder| holder.path == path)
                        })
                    {
                        return Ok(true);
                    }
                }
                RemovalRecordRead::Provenance(record)
                    if provenance_paths_match(common, &marker, &record)?
                        && (record.staging_directory == path
                            || record.quarantine.as_ref().is_some_and(|quarantine| {
                                quarantine.path == path
                                    || quarantine
                                        .holder
                                        .as_ref()
                                        .is_some_and(|holder| holder.path == path)
                            })) =>
                {
                    return Ok(true);
                }
                _ => {}
            }
        }
    }
    if require_proof || just_created || !name.starts_with(REMOVAL_STAGING_PREFIX) {
        return Ok(false);
    }
    Ok(present(std::fs::symlink_metadata(path.join(REMOVAL_PROVENANCE_FILE)))?.is_none())
}

pub(super) fn staging_repository_identity_matches(
    path: &Path,
    common: &Path,
) -> Result<bool, Error> {
    let Some(metadata) = present(std::fs::symlink_metadata(path))? else {
        return Ok(false);
    };
    let expected = common.as_os_str().as_encoded_bytes();
    if !metadata.is_file() || metadata.len() != expected.len() as u64 {
        return Ok(false);
    }
    let Some(file) = present(std::fs::File::open(path))? else {
        return Ok(false);
    };
    let opened = file.metadata().map_err(prune_error)?;
    if !opened.is_file() || opened.len() != metadata.len() {
        return Ok(false);
    }
    #[cfg(unix)]
    if (opened.dev(), opened.ino()) != (metadata.dev(), metadata.ino()) {
        return Ok(false);
    }
    let mut bytes = Vec::new();
    file.take(expected.len() as u64 + 1).read_to_end(&mut bytes).map_err(prune_error)?;
    Ok(bytes == expected)
}
