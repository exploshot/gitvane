use super::*;

#[cfg(unix)]
impl TryFrom<&Stat> for SnapshotMetadata {
    type Error = io::Error;

    fn try_from(metadata: &Stat) -> io::Result<Self> {
        let (device, inode) = stat_identity(metadata)?;
        Ok(Self {
            device,
            inode,
            size: metadata.st_size as i128,
            modified_seconds: metadata.st_mtime as i128,
            modified_nanoseconds: metadata.st_mtime_nsec as i128,
        })
    }
}

#[cfg(unix)]
pub(super) fn stat_identity(metadata: &Stat) -> io::Result<(u64, u64)> {
    #[cfg(target_os = "linux")]
    let device = metadata.st_dev;
    #[cfg(not(target_os = "linux"))]
    let device = u64::try_from(metadata.st_dev).map_err(|_| io::ErrorKind::InvalidData)?;
    Ok((device, metadata.st_ino))
}

#[cfg(not(unix))]
impl SnapshotMetadata {
    fn from_standard(metadata: &std::fs::Metadata) -> io::Result<Self> {
        let modified = metadata.modified()?;
        let duration = modified
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| io::ErrorKind::InvalidData)?;
        Ok(Self {
            size: metadata.len() as i128,
            modified_seconds: duration.as_secs() as i128,
            modified_nanoseconds: duration.subsec_nanos() as i128,
        })
    }
}

impl SnapshotEntry {
    pub fn new(relative: std::path::PathBuf, kind: SnapshotKind) -> Self {
        Self {
            relative,
            kind,
            metadata: None,
            #[cfg(unix)]
            root_identity: None,
        }
    }

    pub fn unchanged_under(&self, root: &Path) -> io::Result<bool> {
        let mut current = self.clone();
        current.record(root)?;
        Ok(current.metadata == self.metadata)
    }

    #[cfg(unix)]
    pub(crate) fn refresh_retained_file(&mut self, root: &Path, retained: &Path) -> io::Result<()> {
        if !matches!(self.kind, SnapshotKind::File) {
            return Ok(());
        }
        let recorded = self.metadata.ok_or(io::ErrorKind::InvalidData)?;
        validate_snapshot_relative(&self.relative)?;
        let observe = |root: &Path| -> io::Result<Option<Stat>> {
            let directory = match open(
                root,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            ) {
                Ok(directory) => directory,
                Err(Errno::NOENT) => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            let Some(parent) = snapshot_parent_if_present(&directory, &self.relative)? else {
                return Ok(None);
            };
            let name = self.relative.file_name().ok_or(io::ErrorKind::InvalidInput)?;
            match statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(metadata) => Ok(Some(metadata)),
                Err(Errno::NOENT) => Ok(None),
                Err(error) => Err(error.into()),
            }
        };
        let Some(current) = observe(root)? else {
            return Ok(());
        };
        if FileType::from_raw_mode(current.st_mode) != FileType::RegularFile {
            return Ok(());
        }
        let metadata = SnapshotMetadata::try_from(&current)?;
        if metadata == recorded
            || (metadata.device, metadata.inode) != (recorded.device, recorded.inode)
        {
            return Ok(());
        }
        if let Some(saved) = observe(retained)?
            && FileType::from_raw_mode(saved.st_mode) == FileType::RegularFile
            && metadata == SnapshotMetadata::try_from(&saved)?
        {
            self.metadata = Some(metadata);
        }
        Ok(())
    }

    pub fn record(&mut self, root: &Path) -> io::Result<()> {
        validate_snapshot_relative(&self.relative)?;
        #[cfg(unix)]
        {
            let root_directory = open(
                root,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(io::Error::from)?;
            let root_metadata = fstat(&root_directory).map_err(io::Error::from)?;
            let (parent, name) = snapshot_parent(&root_directory, &self.relative)?;
            let metadata = snapshot_stat(&parent, name)?;
            validate_snapshot_kind(self.kind, FileType::from_raw_mode(metadata.st_mode))?;
            self.metadata = Some(SnapshotMetadata::try_from(&metadata)?);
            self.root_identity = Some(stat_identity(&root_metadata)?);
        }
        #[cfg(not(unix))]
        {
            let metadata = std::fs::symlink_metadata(root.join(&self.relative))?;
            let matches = match self.kind {
                SnapshotKind::Directory => metadata.is_dir(),
                SnapshotKind::File => metadata.is_file(),
                SnapshotKind::Symlink => metadata.file_type().is_symlink(),
            };
            if !matches {
                return Err(io::ErrorKind::InvalidData.into());
            }
            self.metadata = Some(SnapshotMetadata::from_standard(&metadata)?);
        }
        Ok(())
    }
}

impl VerifiedCheckout {
    pub(crate) fn new(
        mut entries: Vec<SnapshotEntry>,
        discardable: std::collections::BTreeSet<std::path::PathBuf>,
    ) -> Self {
        entries.sort_by(|left, right| left.relative.cmp(&right.relative));
        Self { entries, discardable }
    }

    #[cfg(unix)]
    pub(crate) fn discard(&mut self, relative: impl Into<std::path::PathBuf>) {
        self.discardable.insert(relative.into());
    }

    #[cfg(unix)]
    fn discards(&self, relative: &Path) -> bool {
        relative.ancestors().any(|path| self.discardable.contains(path))
    }

    #[cfg(unix)]
    pub(super) fn admit(
        &self,
        checkout: &Path,
        relative: &Path,
        metadata: &Stat,
    ) -> io::Result<()> {
        let kind = FileType::from_raw_mode(metadata.st_mode);
        if self.discards(relative)
            || (kind.is_file() && relative.file_name() == Some(OsStr::new(FINDER_FILE)))
        {
            return Ok(());
        }
        let known = self
            .entries
            .binary_search_by(|entry| entry.relative.as_path().cmp(relative))
            .ok()
            .and_then(|index| self.entries.get(index));
        let unchanged = match known {
            Some(entry) => {
                validate_snapshot_kind(entry.kind, kind).is_ok()
                    && (kind.is_dir()
                        || entry.metadata == Some(SnapshotMetadata::try_from(metadata)?))
            }
            None => false,
        };
        if unchanged {
            return Ok(());
        }
        Err(crate::merge_cleanup::invalid_cleanup(
            &checkout.join(relative),
            shared_errors::MergeCleanupCheck::WrittenAfterVerification,
        ))
    }

    #[cfg(unix)]
    pub(super) fn check_tree(&self, checkout: &Path) -> io::Result<()> {
        let mut pending = vec![std::path::PathBuf::new()];
        while let Some(prefix) = pending.pop() {
            for entry in std::fs::read_dir(checkout.join(&prefix))? {
                let relative = prefix.join(entry?.file_name());
                let metadata = rustix::fs::lstat(checkout.join(&relative).as_path())
                    .map_err(io::Error::from)?;
                self.admit(checkout, &relative, &metadata)?;
                if FileType::from_raw_mode(metadata.st_mode).is_dir() && !self.discards(&relative) {
                    pending.push(relative);
                }
            }
        }
        Ok(())
    }
}

pub(super) fn validate_snapshot_relative(relative: &Path) -> io::Result<()> {
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

#[cfg(unix)]
fn snapshot_parent<'a>(root: &OwnedFd, relative: &'a Path) -> io::Result<(OwnedFd, &'a OsStr)> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut parent = openat(root, ".", flags, Mode::empty()).map_err(io::Error::from)?;
    if let Some(components) = relative.parent() {
        for component in components.components() {
            parent =
                openat(&parent, component.as_os_str(), flags, Mode::empty()).map_err(|error| {
                    match error {
                        Errno::NOENT | Errno::NOTDIR | Errno::LOOP => {
                            io::ErrorKind::InvalidData.into()
                        }
                        _ => io::Error::from(error),
                    }
                })?;
        }
    }
    let name = relative.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    Ok((parent, name))
}

#[cfg(unix)]
pub(super) fn snapshot_stat(parent: &OwnedFd, name: &OsStr) -> io::Result<Stat> {
    statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|error| match error {
        Errno::NOENT | Errno::NOTDIR | Errno::LOOP => io::ErrorKind::InvalidData.into(),
        _ => io::Error::from(error),
    })
}

#[cfg(unix)]
pub(super) fn validate_snapshot_kind(kind: SnapshotKind, file_type: FileType) -> io::Result<()> {
    let matches = match kind {
        SnapshotKind::Directory => file_type.is_dir(),
        SnapshotKind::File => file_type.is_file(),
        SnapshotKind::Symlink => file_type.is_symlink(),
    };
    if !matches {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn restore_owner_access(directory: &OwnedFd, metadata: &Stat) -> io::Result<()> {
    if metadata.st_uid != rustix::process::geteuid().as_raw() {
        return Ok(());
    }
    let mode = Mode::from_raw_mode(metadata.st_mode);
    if mode.contains(Mode::RWXU) {
        return Ok(());
    }
    fchmod(directory, mode | Mode::RWXU).map_err(io::Error::from)
}

#[cfg(unix)]
fn restore_parent_owner_access(parent: &OwnedFd) -> io::Result<()> {
    let metadata = fstat(parent).map_err(io::Error::from)?;
    restore_owner_access(parent, &metadata)
}

#[cfg(unix)]
fn restore_entry_owner_access(
    parent: &OwnedFd,
    name: &OsStr,
    entry: &Stat,
    kind: SnapshotKind,
) -> io::Result<()> {
    restore_parent_owner_access(parent)?;
    if !matches!(kind, SnapshotKind::Directory) {
        return Ok(());
    }
    let directory = openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    let opened = fstat(&directory).map_err(io::Error::from)?;
    if opened.st_dev != entry.st_dev || opened.st_ino != entry.st_ino {
        return Err(io::ErrorKind::InvalidData.into());
    }
    restore_owner_access(&directory, &opened)
}

#[cfg(unix)]
pub fn record_staged_checkout_snapshot(
    staging: &Path,
    checkout_name: &str,
    expected_staging: (u64, u64),
    expected_checkout: (u64, u64),
) -> io::Result<Vec<SnapshotEntry>> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let staging_directory = open(staging, flags, Mode::empty()).map_err(io::Error::from)?;
    let staging_metadata = fstat(&staging_directory).map_err(io::Error::from)?;
    if stat_identity(&staging_metadata)? != expected_staging {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let checkout =
        openat(&staging_directory, checkout_name, flags, Mode::empty()).map_err(io::Error::from)?;
    let checkout_metadata = fstat(&checkout).map_err(io::Error::from)?;
    if stat_identity(&checkout_metadata)? != expected_checkout {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut pending = vec![(checkout, std::path::PathBuf::new())];
    let mut entries = Vec::new();
    while let Some((directory, prefix)) = pending.pop() {
        for entry in Dir::read_from(&directory).map_err(io::Error::from)? {
            let entry = entry.map_err(io::Error::from)?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name.as_bytes() == CURRENT_DIRECTORY_ENTRY
                || name.as_bytes() == PARENT_DIRECTORY_ENTRY
            {
                continue;
            }
            let metadata = snapshot_stat(&directory, name)?;
            let file_type = FileType::from_raw_mode(metadata.st_mode);
            let kind = if file_type.is_dir() {
                SnapshotKind::Directory
            } else if file_type.is_file() {
                SnapshotKind::File
            } else if file_type.is_symlink() {
                SnapshotKind::Symlink
            } else {
                return Err(io::ErrorKind::InvalidData.into());
            };
            let relative = prefix.join(OsStr::from_bytes(name.as_bytes()));
            if exceeds_staged_depth(&relative) {
                return Err(crate::merge_cleanup::invalid_cleanup(
                    &staging.join(checkout_name).join(&relative),
                    shared_errors::MergeCleanupCheck::StagedTreeDepth,
                ));
            }
            if matches!(kind, SnapshotKind::Directory) {
                let child =
                    openat(&directory, name, flags, Mode::empty()).map_err(io::Error::from)?;
                let opened = fstat(&child).map_err(io::Error::from)?;
                if opened.st_dev != metadata.st_dev || opened.st_ino != metadata.st_ino {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                pending.push((child, relative.clone()));
            }
            entries.push(SnapshotEntry {
                relative,
                kind,
                metadata: Some(SnapshotMetadata::try_from(&metadata)?),
                root_identity: Some(expected_checkout),
            });
        }
    }
    entries.sort_by(|left, right| {
        left.relative
            .components()
            .count()
            .cmp(&right.relative.components().count())
            .then_with(|| left.relative.cmp(&right.relative))
    });
    Ok(entries)
}

#[cfg(unix)]
pub fn remove_snapshot_directory_bound_all_recorded(
    root: &Path,
    entries: &[SnapshotEntry],
    expected_parent: (u64, u64),
    expected_root: (u64, u64),
    protected_entry: Option<&str>,
    mut record_quarantine: impl FnMut(&Path, StagedQuarantineIdentity) -> io::Result<()>,
) -> io::Result<()> {
    let parent = open(
        root.parent().ok_or(io::ErrorKind::InvalidInput)?,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    let metadata = fstat(&parent).map_err(io::Error::from)?;
    if stat_identity(&metadata)? != expected_parent {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let name = root.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let root_directory = openat(
        &parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    let root_identity = fstat(&root_directory).map_err(io::Error::from)?;
    let root_identity_value = stat_identity(&root_identity)?;
    if root_identity_value != expected_root {
        return Err(io::ErrorKind::InvalidData.into());
    }
    for entry in entries {
        validate_snapshot_relative(&entry.relative)?;
        if entry.root_identity != Some(root_identity_value) {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    let mut recorded_metadata = recorded_snapshot_metadata(entries)?;
    if recorded_metadata.len() != entries.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if let Some(protected) = protected_entry
        && !entries.iter().any(|entry| {
            entry.relative == Path::new(protected) && matches!(entry.kind, SnapshotKind::File)
        })
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    for entry in entries {
        let (entry_parent, entry_name) = snapshot_parent(&root_directory, &entry.relative)?;
        let metadata = snapshot_stat(&entry_parent, entry_name)?;
        validate_snapshot_kind(entry.kind, FileType::from_raw_mode(metadata.st_mode))?;
        if recorded_metadata.get(&entry.relative) != Some(&SnapshotMetadata::try_from(&metadata)?) {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    let quarantine_path =
        reserve_quarantine_path(root.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let quarantine_name = quarantine_path.file_name().ok_or(io::ErrorKind::InvalidData)?;
    record_quarantine(
        &quarantine_path,
        StagedQuarantineIdentity {
            staged: root_identity_value,
            quarantine: PENDING_QUARANTINE_IDENTITY,
            stage_token: None,
            sidecar: None,
            holder: None,
        },
    )?;
    let quarantine_directory = create_reserved_quarantine(&parent, quarantine_name)?;
    let bound_metadata = fstat(&quarantine_directory).map_err(io::Error::from)?;
    let recorded = record_quarantine(
        &quarantine_path,
        StagedQuarantineIdentity {
            staged: root_identity_value,
            quarantine: stat_identity(&bound_metadata)?,
            stage_token: None,
            sidecar: None,
            holder: None,
        },
    );
    if let Err(error) = recorded {
        unlinkat(&parent, quarantine_name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
        return Err(error);
    }
    let removal = (|| -> io::Result<()> {
        restore_owner_access(&root_directory, &root_identity)?;
        let mut retained_name = None;
        let order = (0..entries.len())
            .rev()
            .filter(|&index| {
                !protected_entry
                    .is_some_and(|protected| entries[index].relative == Path::new(protected))
            })
            .chain((0..entries.len()).filter(|&index| {
                protected_entry
                    .is_some_and(|protected| entries[index].relative == Path::new(protected))
            }));
        for index in order {
            let entry = &entries[index];
            {
                let recorded =
                    recorded_metadata.get(&entry.relative).ok_or(io::ErrorKind::InvalidData)?;
                let current_root =
                    statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(io::Error::from)?;
                if current_root.st_dev != root_identity.st_dev
                    || current_root.st_ino != root_identity.st_ino
                {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let (parent, name) = snapshot_parent(&root_directory, &entry.relative)?;
                let metadata = snapshot_stat(&parent, name)?;
                validate_snapshot_kind(entry.kind, FileType::from_raw_mode(metadata.st_mode))?;
                if SnapshotMetadata::try_from(&metadata)? != *recorded {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                restore_entry_owner_access(&parent, name, &metadata, entry.kind)?;
                let quarantine_name = index.to_string();
                renameat(&parent, name, &quarantine_directory, &quarantine_name)
                    .map_err(io::Error::from)?;
                let moved = snapshot_stat(&quarantine_directory, OsStr::new(&quarantine_name))?;
                if SnapshotMetadata::try_from(&moved)? != *recorded {
                    restore_snapshot_entry(
                        &quarantine_directory,
                        OsStr::new(&quarantine_name),
                        &parent,
                        name,
                        &quarantine_path,
                    )?;
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let flags = match entry.kind {
                    SnapshotKind::Directory => AtFlags::REMOVEDIR,
                    SnapshotKind::File | SnapshotKind::Symlink => AtFlags::empty(),
                };
                if protected_entry.is_some_and(|protected| entry.relative == Path::new(protected)) {
                    retained_name = Some(quarantine_name);
                } else if let Err(error) = unlinkat(&quarantine_directory, &quarantine_name, flags)
                {
                    restore_snapshot_entry(
                        &quarantine_directory,
                        OsStr::new(&quarantine_name),
                        &parent,
                        name,
                        &quarantine_path,
                    )?;
                    return Err(error.into());
                }
                if let Some(parent_relative) = entry.relative.parent()
                    && !parent_relative.as_os_str().is_empty()
                {
                    let (grandparent, parent_name) =
                        snapshot_parent(&root_directory, parent_relative)?;
                    let parent_metadata = snapshot_stat(&grandparent, parent_name)?;
                    recorded_metadata.insert(
                        parent_relative.to_path_buf(),
                        SnapshotMetadata::try_from(&parent_metadata)?,
                    );
                }
            }
        }
        let restore_protected = || {
            restore_protected_snapshot_entry(
                &quarantine_directory,
                &root_directory,
                retained_name.as_deref(),
                protected_entry,
                &quarantine_path,
            )
        };
        let current_root = match statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(metadata) => metadata,
            Err(error) => {
                restore_protected()?;
                return Err(error.into());
            }
        };
        if current_root.st_dev != root_identity.st_dev
            || current_root.st_ino != root_identity.st_ino
        {
            restore_protected()?;
            return Err(io::ErrorKind::InvalidData.into());
        }
        if let Err(error) =
            renameat(&parent, name, &quarantine_directory, SNAPSHOT_ROOT_QUARANTINE_NAME)
        {
            restore_protected()?;
            return Err(error.into());
        }
        let moved =
            match snapshot_stat(&quarantine_directory, OsStr::new(SNAPSHOT_ROOT_QUARANTINE_NAME)) {
                Ok(metadata) => metadata,
                Err(error) => {
                    restore_protected()?;
                    return Err(error);
                }
            };
        if moved.st_dev != root_identity.st_dev || moved.st_ino != root_identity.st_ino {
            restore_protected()?;
            restore_snapshot_entry(
                &quarantine_directory,
                OsStr::new(SNAPSHOT_ROOT_QUARANTINE_NAME),
                &parent,
                name,
                &quarantine_path,
            )?;
            return Err(io::ErrorKind::InvalidData.into());
        }
        if let Err(error) =
            unlinkat(&quarantine_directory, SNAPSHOT_ROOT_QUARANTINE_NAME, AtFlags::REMOVEDIR)
        {
            restore_protected()?;
            restore_snapshot_entry(
                &quarantine_directory,
                OsStr::new(SNAPSHOT_ROOT_QUARANTINE_NAME),
                &parent,
                name,
                &quarantine_path,
            )?;
            return Err(error.into());
        }
        if let Some(retained) = retained_name {
            unlinkat(&quarantine_directory, retained, AtFlags::empty()).map_err(io::Error::from)?;
        }
        Ok(())
    })();
    let cleanup = unlinkat(&parent, quarantine_name, AtFlags::REMOVEDIR).map_err(io::Error::from);
    match (removal, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(error), Err(cleanup_error)) => Err(io::Error::new(
            error.kind(),
            format!(
                "{error}; {cleanup_error}; {STAGED_DIRECTORY_CHANGED}: {}",
                quarantine_path.display()
            ),
        )),
    }
}

#[cfg(unix)]
fn restore_protected_snapshot_entry(
    quarantine: &OwnedFd,
    root: &OwnedFd,
    retained_name: Option<&str>,
    protected_entry: Option<&str>,
    quarantine_path: &Path,
) -> io::Result<()> {
    if let (Some(retained), Some(protected)) = (retained_name, protected_entry) {
        restore_snapshot_entry(
            quarantine,
            OsStr::new(retained),
            root,
            OsStr::new(protected),
            quarantine_path,
        )?;
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn restore_snapshot_entry(
    quarantine: &OwnedFd,
    quarantine_name: &OsStr,
    parent: &OwnedFd,
    name: &OsStr,
    quarantine_path: &Path,
) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let restored = rustix::fs::renameat_with(
        quarantine,
        quarantine_name,
        parent,
        name,
        rustix::fs::RenameFlags::NOREPLACE,
    );
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let restored = Err(Errno::NOSYS);
    restored.map_err(|error| {
        io::Error::other(format!(
            "{STAGED_DIRECTORY_CHANGED}: {}: {error}",
            quarantine_path.display()
        ))
    })
}

#[cfg(unix)]
fn recorded_snapshot_metadata(
    entries: &[SnapshotEntry],
) -> io::Result<std::collections::BTreeMap<std::path::PathBuf, SnapshotMetadata>> {
    entries
        .iter()
        .map(|entry| {
            entry
                .metadata
                .map(|metadata| (entry.relative.clone(), metadata))
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
        })
        .collect()
}
