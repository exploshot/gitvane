use super::*;

#[cfg(unix)]
pub fn reconcile_pending_quarantine(
    staged: &Path,
    quarantine: &Path,
    expected_staged: (u64, u64),
    allow_stage_token: bool,
) -> io::Result<QuarantineReconciliation> {
    let parent_path = staged.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let quarantine_name = quarantine.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let name = quarantine_name.as_bytes();
    let nonce = name.strip_prefix(STAGED_DELETE_QUARANTINE_PREFIX.as_bytes());
    if quarantine.parent() != Some(parent_path)
        || !nonce.is_some_and(|bytes| {
            bytes.len() == QUARANTINE_NONCE_BYTES * 2
                && bytes.iter().all(|byte| byte.is_ascii_hexdigit())
        })
    {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let parent = open(parent_path, flags, Mode::empty()).map_err(io::Error::from)?;
    let staged_name = staged.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    if observed_bound_directory(&parent, staged_name, expected_staged)? != Some(true) {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    let directory = match openat(&parent, quarantine_name, flags, Mode::empty()) {
        Ok(directory) => directory,
        Err(Errno::NOENT) => return Ok(QuarantineReconciliation::Staged),
        Err(Errno::NOTDIR | Errno::LOOP) => {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        Err(error) => return Err(error.into()),
    };
    let identity = stat_identity(&fstat(&directory).map_err(io::Error::from)?)?;
    if observed_bound_directory(&parent, quarantine_name, identity)? != Some(true) {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    let mut allowed = Vec::new();
    for entry in Dir::read_from(&directory).map_err(io::Error::from)? {
        let entry = entry.map_err(io::Error::from)?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name.as_bytes() == CURRENT_DIRECTORY_ENTRY || name.as_bytes() == PARENT_DIRECTORY_ENTRY {
            continue;
        }
        if name != OsStr::new(FINDER_FILE)
            && !(allow_stage_token && name == OsStr::new(QUARANTINE_STAGE_TOKEN_FILE))
        {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        let metadata = snapshot_stat(&directory, name)?;
        if !FileType::from_raw_mode(metadata.st_mode).is_file() {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        if name == OsStr::new(QUARANTINE_STAGE_TOKEN_FILE) {
            let token = openat(
                &directory,
                name,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(io::Error::from)?;
            let mut bytes = Vec::new();
            std::fs::File::from(token)
                .take(staged_name.as_bytes().len() as u64 + 1)
                .read_to_end(&mut bytes)?;
            if !staged_name.as_bytes().starts_with(&bytes) {
                return Ok(QuarantineReconciliation::Unrecovered);
            }
        }
        allowed.push((name.to_os_string(), stat_identity(&metadata)?));
    }
    for (name, expected) in allowed {
        if observed_bound_directory(&parent, quarantine_name, identity)? != Some(true) {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        let current = snapshot_stat(&directory, &name)?;
        if stat_identity(&current)? != expected
            || !FileType::from_raw_mode(current.st_mode).is_file()
        {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        unlinkat(&directory, &name, AtFlags::empty()).map_err(io::Error::from)?;
    }
    if observed_bound_directory(&parent, quarantine_name, identity)? != Some(true) {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    match unlinkat(&parent, quarantine_name, AtFlags::REMOVEDIR) {
        Ok(()) => {
            std::fs::File::open(parent_path)?.sync_all()?;
            Ok(QuarantineReconciliation::Staged)
        }
        Err(Errno::NOTEMPTY) => Ok(QuarantineReconciliation::Unrecovered),
        Err(error) => Err(error.into()),
    }
}

#[cfg(unix)]
pub fn reconcile_snapshot_quarantine(
    staged: &Path,
    quarantine: &Path,
    expected: &StagedQuarantineIdentity,
    forbidden_entry: Option<&str>,
    preserve_present: bool,
) -> io::Result<QuarantineReconciliation> {
    let parent_path = staged.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if quarantine.parent() != Some(parent_path)
        || expected.stage_token.is_some()
        || expected.sidecar.is_some()
        || expected.holder.is_some()
    {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    if let Some(forbidden_entry) = forbidden_entry {
        for path in [
            staged.join(forbidden_entry),
            quarantine.join(SNAPSHOT_ROOT_QUARANTINE_NAME).join(forbidden_entry),
        ] {
            match std::fs::symlink_metadata(path) {
                Ok(_) => return Ok(QuarantineReconciliation::Unrecovered),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    let parent = match open(
        parent_path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(parent) => parent,
        Err(Errno::NOENT) => return Ok(QuarantineReconciliation::Removed),
        Err(Errno::NOTDIR | Errno::LOOP) => {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        Err(error) => return Err(error.into()),
    };
    let staged_name = staged.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let quarantine_name = quarantine.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let staged_present = observed_bound_directory(&parent, staged_name, expected.staged)?;
    let quarantine_present =
        observed_bound_directory(&parent, quarantine_name, expected.quarantine)?;
    if staged_present.is_none() || quarantine_present.is_none() {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    if !quarantine_present.ok_or(io::ErrorKind::InvalidData)? {
        if staged_present.ok_or(io::ErrorKind::InvalidData)? {
            return Ok(QuarantineReconciliation::Staged);
        }
        std::fs::File::open(parent_path)?.sync_all()?;
        return Ok(QuarantineReconciliation::Removed);
    }
    for (name, identity) in [(staged_name, expected.staged), (quarantine_name, expected.quarantine)]
    {
        if name == staged_name && preserve_present {
            continue;
        }
        if !observed_bound_directory(&parent, name, identity)?.ok_or(io::ErrorKind::InvalidData)? {
            continue;
        }
        let removed = remove_staged_directory_until_done(|| {
            match remove_bound_tree(&parent, name, identity, Path::new(""), &|_, _| Ok(())) {
                Ok(()) => Ok(true),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::DirectoryNotEmpty
                            | io::ErrorKind::NotFound
                            | io::ErrorKind::InvalidData
                    ) =>
                {
                    Ok(false)
                }
                Err(error) => Err(error),
            }
        })?;
        if !removed {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
    }
    std::fs::File::open(parent_path)?.sync_all()?;
    Ok(if preserve_present && staged_present.ok_or(io::ErrorKind::InvalidData)? {
        QuarantineReconciliation::Staged
    } else {
        QuarantineReconciliation::Removed
    })
}

#[cfg(unix)]
pub(crate) fn reconcile_recorded_snapshot_quarantine(
    staged: &Path,
    quarantine: &Path,
    expected: &StagedQuarantineIdentity,
    entries: &[SnapshotEntry],
) -> io::Result<QuarantineReconciliation> {
    let parent_path = staged.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if quarantine.parent() != Some(parent_path) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut paths = std::collections::BTreeSet::new();
    for entry in entries {
        validate_snapshot_relative(&entry.relative)?;
        if entry.root_identity != Some(expected.staged)
            || entry.metadata.is_none()
            || !paths.insert(&entry.relative)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let parent = match open(parent_path, flags, Mode::empty()) {
        Ok(parent) => parent,
        Err(Errno::NOENT) => return Ok(QuarantineReconciliation::Removed),
        Err(error) => return Err(error.into()),
    };
    let staged_name = staged.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let quarantine_name = quarantine.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let staged_present = observed_bound_directory(&parent, staged_name, expected.staged)?
        .ok_or(io::ErrorKind::InvalidData)?;
    let quarantine_present =
        observed_bound_directory(&parent, quarantine_name, expected.quarantine)?
            .ok_or(io::ErrorKind::InvalidData)?;
    if !quarantine_present && !staged_present {
        return Ok(QuarantineReconciliation::Removed);
    }
    let quarantine_directory = if quarantine_present {
        let directory =
            openat(&parent, quarantine_name, flags, Mode::empty()).map_err(io::Error::from)?;
        if stat_identity(&fstat(&directory).map_err(io::Error::from)?)? != expected.quarantine {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Some(directory)
    } else {
        None
    };
    let moved_present = match &quarantine_directory {
        Some(directory) => observed_bound_directory(
            directory,
            OsStr::new(SNAPSHOT_ROOT_QUARANTINE_NAME),
            expected.staged,
        )?
        .ok_or(io::ErrorKind::InvalidData)?,
        None => false,
    };
    if staged_present && moved_present {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let root = if staged_present {
        Some(openat(&parent, staged_name, flags, Mode::empty()).map_err(io::Error::from)?)
    } else if let (true, Some(directory)) = (moved_present, &quarantine_directory) {
        Some(
            openat(directory, SNAPSHOT_ROOT_QUARANTINE_NAME, flags, Mode::empty())
                .map_err(io::Error::from)?,
        )
    } else {
        None
    };
    if let Some(root) = &root
        && stat_identity(&fstat(root).map_err(io::Error::from)?)? != expected.staged
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    remove_recorded_entries(root.as_ref(), quarantine_directory.as_ref(), entries)?;
    if let Some(root) = &root {
        remove_lone_finder_metadata(root)?;
    }
    if staged_present {
        if observed_bound_directory(&parent, staged_name, expected.staged)? != Some(true) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        unlinkat(&parent, staged_name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
    }
    if let Some(directory) = &quarantine_directory {
        if moved_present {
            let name = OsStr::new(SNAPSHOT_ROOT_QUARANTINE_NAME);
            if observed_bound_directory(directory, name, expected.staged)? != Some(true) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            unlinkat(directory, name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
        }
        remove_lone_finder_metadata(directory)?;
        if observed_bound_directory(&parent, quarantine_name, expected.quarantine)? != Some(true) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        unlinkat(&parent, quarantine_name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
    }
    std::fs::File::open(parent_path)?.sync_all()?;
    Ok(QuarantineReconciliation::Removed)
}

#[cfg(unix)]
pub(super) fn snapshot_parent_if_present(
    root: &OwnedFd,
    relative: &Path,
) -> io::Result<Option<OwnedFd>> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut parent = openat(root, ".", flags, Mode::empty()).map_err(io::Error::from)?;
    if let Some(components) = relative.parent() {
        for component in components.components() {
            parent = match openat(&parent, component.as_os_str(), flags, Mode::empty()) {
                Ok(directory) => directory,
                Err(Errno::NOENT) => return Ok(None),
                Err(Errno::NOTDIR | Errno::LOOP) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        shared_errors::Error::MergeCleanupEntryChanged {
                            path: relative.to_path_buf(),
                        },
                    ));
                }
                Err(error) => return Err(error.into()),
            };
        }
    }
    Ok(Some(parent))
}

#[cfg(unix)]
fn is_recorded_finder_file(entry: &SnapshotEntry) -> bool {
    matches!(entry.kind, SnapshotKind::File)
        && entry.relative.file_name() == Some(OsStr::new(FINDER_FILE))
}

#[cfg(unix)]
fn remove_recorded_entries(
    root: Option<&OwnedFd>,
    quarantine_directory: Option<&OwnedFd>,
    entries: &[SnapshotEntry],
) -> io::Result<()> {
    let mut indices = (0..entries.len()).collect::<Vec<_>>();
    indices.sort_by_key(|&index| std::cmp::Reverse(entries[index].relative.components().count()));
    for index in indices {
        let entry = &entries[index];
        let root_parent = root
            .map(|directory| snapshot_parent_if_present(directory, &entry.relative))
            .transpose()?
            .flatten();
        let entry_name = entry.relative.file_name().ok_or(io::ErrorKind::InvalidData)?;
        let in_root = match &root_parent {
            Some(directory) => recorded_entry_is_present(directory, entry_name, entry)?,
            None => false,
        };
        let quarantine_entry = index.to_string();
        let in_quarantine = match quarantine_directory {
            Some(directory) => {
                recorded_entry_is_present(directory, OsStr::new(&quarantine_entry), entry)?
            }
            None => false,
        };
        if in_root && in_quarantine && !is_recorded_finder_file(entry) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let removal_flags = if matches!(entry.kind, SnapshotKind::Directory) {
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        };
        if in_root {
            let directory = root_parent.as_ref().ok_or(io::ErrorKind::InvalidData)?;
            remove_lone_finder_metadata_in_recorded_directory(directory, entry_name, entry)?;
            unlinkat(directory, entry_name, removal_flags).map_err(io::Error::from)?;
        }
        if let (true, Some(directory)) = (in_quarantine, quarantine_directory) {
            remove_lone_finder_metadata_in_recorded_directory(
                directory,
                OsStr::new(&quarantine_entry),
                entry,
            )?;
            unlinkat(directory, quarantine_entry.as_str(), removal_flags)
                .map_err(io::Error::from)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn recorded_entry_is_present(
    parent: &OwnedFd,
    name: &OsStr,
    entry: &SnapshotEntry,
) -> io::Result<bool> {
    let metadata = match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(metadata) => metadata,
        Err(Errno::NOENT) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let changed = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            shared_errors::Error::MergeCleanupEntryChanged { path: entry.relative.clone() },
        )
    };
    validate_snapshot_kind(entry.kind, FileType::from_raw_mode(metadata.st_mode))
        .map_err(|_| changed())?;
    let recorded = entry.metadata.ok_or(io::ErrorKind::InvalidData)?;
    let current = SnapshotMetadata::try_from(&metadata)?;
    if is_recorded_finder_file(entry) {
        return Ok(true);
    }
    let identity_only = matches!(entry.kind, SnapshotKind::Directory);
    let matches = if identity_only {
        (current.device, current.inode) == (recorded.device, recorded.inode)
    } else {
        current == recorded
    };
    if !matches {
        return Err(changed());
    }
    Ok(true)
}

#[cfg(unix)]
fn remove_lone_finder_metadata(directory: &OwnedFd) -> io::Result<()> {
    let mut finder_present = false;
    for entry in Dir::read_from(directory).map_err(io::Error::from)? {
        let entry = entry.map_err(io::Error::from)?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name.as_bytes() == CURRENT_DIRECTORY_ENTRY || name.as_bytes() == PARENT_DIRECTORY_ENTRY {
            continue;
        }
        if name != OsStr::new(FINDER_FILE) {
            return Ok(());
        }
        finder_present = true;
    }
    if !finder_present {
        return Ok(());
    }
    let finder = OsStr::new(FINDER_FILE);
    let metadata = match statat(directory, finder, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(metadata) => metadata,
        Err(Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if !FileType::from_raw_mode(metadata.st_mode).is_file() {
        return Ok(());
    }
    match unlinkat(directory, finder, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(unix)]
fn remove_lone_finder_metadata_in_recorded_directory(
    parent: &OwnedFd,
    name: &OsStr,
    entry: &SnapshotEntry,
) -> io::Result<()> {
    if !matches!(entry.kind, SnapshotKind::Directory) {
        return Ok(());
    }
    let recorded = entry.metadata.ok_or(io::ErrorKind::InvalidData)?;
    let directory = openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    if stat_identity(&fstat(&directory).map_err(io::Error::from)?)?
        != (recorded.device, recorded.inode)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    remove_lone_finder_metadata(&directory)
}

#[cfg(unix)]
pub(crate) fn remove_recorded_snapshot_directory(
    path: &Path,
    expected: (u64, u64),
    entries: &[SnapshotEntry],
) -> io::Result<()> {
    let mut paths = std::collections::BTreeSet::new();
    for entry in entries {
        validate_snapshot_relative(&entry.relative)?;
        if entry.root_identity != Some(expected)
            || entry.metadata.is_none()
            || !paths.insert(&entry.relative)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    let parent_path = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let parent = open(
        parent_path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    match observed_bound_directory(&parent, name, expected)? {
        Some(false) => return Ok(()),
        Some(true) => {}
        None => return Err(io::ErrorKind::InvalidData.into()),
    }
    let root = openat(
        &parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    if stat_identity(&fstat(&root).map_err(io::Error::from)?)? != expected {
        return Err(io::ErrorKind::InvalidData.into());
    }
    remove_recorded_entries(Some(&root), None, entries)?;
    remove_lone_finder_metadata(&root)?;
    if observed_bound_directory(&parent, name, expected)? != Some(true) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    unlinkat(&parent, name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
    std::fs::File::open(parent_path)?.sync_all()
}

#[cfg(unix)]
fn observed_bound_directory(
    parent: &OwnedFd,
    name: &OsStr,
    expected: (u64, u64),
) -> io::Result<Option<bool>> {
    match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(metadata)
            if FileType::from_raw_mode(metadata.st_mode).is_dir()
                && stat_identity(&metadata)? == expected =>
        {
            Ok(Some(true))
        }
        Ok(_) => Ok(None),
        Err(Errno::NOENT) => Ok(Some(false)),
        Err(Errno::NOTDIR | Errno::LOOP) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[cfg(unix)]
pub(crate) fn remove_staged_checkout(
    staging: &Path,
    checkout_name: &str,
    expected_staging: (u64, u64),
    expected_checkout: (u64, u64),
    verified: Option<&VerifiedCheckout>,
) -> io::Result<()> {
    let checkout = staging.join(checkout_name);
    if let Some(deep_path) = path_at_staged_depth_cap(&checkout)? {
        return Err(crate::merge_cleanup::invalid_cleanup(
            &deep_path,
            shared_errors::MergeCleanupCheck::StagedTreeDepth,
        ));
    }
    if let Some(verified) = verified {
        verified.check_tree(&checkout)?;
    }
    let admit = |relative: &Path, metadata: &Stat| match verified {
        Some(verified) => verified.admit(&checkout, relative, metadata),
        None => Ok(()),
    };
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let staging_directory = open(staging, flags, Mode::empty()).map_err(io::Error::from)?;
    if stat_identity(&fstat(&staging_directory).map_err(io::Error::from)?)? != expected_staging {
        return Err(io::ErrorKind::InvalidData.into());
    }
    remove_bound_tree(
        &staging_directory,
        OsStr::new(checkout_name),
        expected_checkout,
        Path::new(""),
        &admit,
    )?;
    std::fs::File::from(staging_directory).sync_all()
}

#[cfg(unix)]
fn remove_bound_tree(
    parent: &OwnedFd,
    name: &OsStr,
    expected: (u64, u64),
    prefix: &Path,
    admit: &dyn Fn(&Path, &Stat) -> io::Result<()>,
) -> io::Result<()> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let directory = openat(parent, name, flags, Mode::empty()).map_err(io::Error::from)?;
    let metadata = fstat(&directory).map_err(io::Error::from)?;
    if stat_identity(&metadata)? != expected {
        return Err(io::ErrorKind::InvalidData.into());
    }
    restore_owner_access(&directory, &metadata)?;
    for entry in Dir::read_from(&directory).map_err(io::Error::from)? {
        let entry = entry.map_err(io::Error::from)?;
        let child_name = OsStr::from_bytes(entry.file_name().to_bytes());
        if child_name.as_bytes() == CURRENT_DIRECTORY_ENTRY
            || child_name.as_bytes() == PARENT_DIRECTORY_ENTRY
        {
            continue;
        }
        let child = snapshot_stat(&directory, child_name)?;
        let relative = prefix.join(child_name);
        admit(&relative, &child)?;
        if FileType::from_raw_mode(child.st_mode).is_dir() {
            let child_identity = stat_identity(&child)?;
            if child_identity.0 != expected.0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            remove_bound_tree(&directory, child_name, child_identity, &relative, admit)?;
            continue;
        }
        unlinkat(&directory, child_name, AtFlags::empty()).map_err(io::Error::from)?;
    }
    let current = snapshot_stat(parent, name)?;
    if stat_identity(&current)? != expected {
        return Err(io::ErrorKind::InvalidData.into());
    }
    unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(io::Error::from)
}

#[cfg(unix)]
pub(crate) fn recorded_token_only_quarantine_is_verifiable(
    staged: &Path,
    quarantine: &Path,
    expected: &StagedQuarantineIdentity,
) -> io::Result<bool> {
    let Some(holder) = &expected.holder else {
        return Ok(false);
    };
    let Some(token_identity) = expected.stage_token else {
        return Ok(false);
    };
    let parent_path = staged.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if quarantine.parent() != Some(parent_path) || holder.path.parent() != Some(parent_path) {
        return Ok(false);
    }
    let staged_name = staged.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let quarantine_name = quarantine.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let holder_name = holder.path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let parent = match open(parent_path, flags, Mode::empty()) {
        Ok(parent) => parent,
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    match statat(&parent, staged_name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => {}
        Ok(_) | Err(Errno::NOTDIR | Errno::LOOP) => return Ok(false),
        Err(error) => return Err(error.into()),
    }
    let holder_directory = match openat(&parent, holder_name, flags, Mode::empty()) {
        Ok(directory) => directory,
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let holder_metadata = fstat(&holder_directory).map_err(io::Error::from)?;
    if stat_identity(&holder_metadata)? != holder.identity
        || !directory_is_empty(&holder_directory)?
    {
        return Ok(false);
    }
    let quarantine_directory = match openat(&parent, quarantine_name, flags, Mode::empty()) {
        Ok(directory) => directory,
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let quarantine_metadata = fstat(&quarantine_directory).map_err(io::Error::from)?;
    if stat_identity(&quarantine_metadata)? != expected.quarantine {
        return Ok(false);
    }
    token_only_quarantine(&quarantine_directory, staged_name, token_identity)
}
