use super::*;

#[cfg(unix)]
pub fn reconcile_staged_directory_quarantine(
    staged: &Path,
    quarantine: &Path,
    expected: StagedQuarantineIdentity,
    provenance_name: &str,
    sidecar_name: &str,
    record_holder: impl FnOnce(StagedQuarantineHolder) -> io::Result<()>,
) -> io::Result<QuarantineReconciliation> {
    let parent_path = staged.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if quarantine.parent() != Some(parent_path) {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    let staged_name = staged.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let quarantine_name = quarantine.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let parent = match open(parent_path, flags, Mode::empty()) {
        Ok(parent) => parent,
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        Err(error) => return Err(error.into()),
    };
    if let Some(holder) = &expected.holder {
        if holder.path.parent() != Some(parent_path) {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        let holder_name = holder.path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        match openat(&parent, holder_name, flags, Mode::empty()) {
            Ok(directory) => {
                let metadata = fstat(&directory).map_err(io::Error::from)?;
                if stat_identity(&metadata)? != holder.identity {
                    return Ok(QuarantineReconciliation::Unrecovered);
                }
                match statat(&parent, quarantine_name, AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(metadata) if stat_identity(&metadata)? == expected.quarantine => {
                        if !directory_is_empty(&directory)? {
                            return Ok(QuarantineReconciliation::Unrecovered);
                        }
                        match statat(&parent, staged_name, AtFlags::SYMLINK_NOFOLLOW) {
                            Err(Errno::NOENT) => {
                                let Some(token_identity) = expected.stage_token else {
                                    return Ok(QuarantineReconciliation::Unrecovered);
                                };
                                let quarantine_directory =
                                    match openat(&parent, quarantine_name, flags, Mode::empty()) {
                                        Ok(directory) => directory,
                                        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => {
                                            return Ok(QuarantineReconciliation::Unrecovered);
                                        }
                                        Err(error) => return Err(error.into()),
                                    };
                                let bound =
                                    fstat(&quarantine_directory).map_err(io::Error::from)?;
                                if stat_identity(&bound)? != expected.quarantine
                                    || !token_only_quarantine(
                                        &quarantine_directory,
                                        staged_name,
                                        token_identity,
                                    )?
                                    || !directory_identity_matches(
                                        &parent,
                                        holder_name,
                                        holder.identity,
                                    )?
                                    || !directory_identity_matches(
                                        &parent,
                                        quarantine_name,
                                        expected.quarantine,
                                    )?
                                {
                                    return Ok(QuarantineReconciliation::Unrecovered);
                                }
                                #[cfg(any(target_os = "linux", target_os = "macos"))]
                                let moved = rustix::fs::renameat_with(
                                    &parent,
                                    quarantine_name,
                                    &directory,
                                    quarantine_name,
                                    rustix::fs::RenameFlags::NOREPLACE,
                                );
                                #[cfg(not(any(target_os = "linux", target_os = "macos")))]
                                let moved: Result<(), Errno> = Err(Errno::NOSYS);
                                match moved {
                                    Ok(()) => {}
                                    Err(Errno::NOENT | Errno::EXIST | Errno::NOTDIR) => {
                                        return Ok(QuarantineReconciliation::Unrecovered);
                                    }
                                    Err(error) => return Err(error.into()),
                                }
                                return reconcile_quarantine_in_holder(
                                    &parent,
                                    parent_path,
                                    QuarantineEntryNames {
                                        staged: staged_name,
                                        quarantine: quarantine_name,
                                    },
                                    provenance_name,
                                    &directory,
                                    holder_name,
                                    &expected,
                                );
                            }
                            Ok(_) => {}
                            Err(Errno::NOTDIR | Errno::LOOP) => {
                                return Ok(QuarantineReconciliation::Unrecovered);
                            }
                            Err(error) => return Err(error.into()),
                        }
                        if !directory_identity_matches(&parent, holder_name, holder.identity)? {
                            return Ok(QuarantineReconciliation::Unrecovered);
                        }
                        unlinkat(&parent, holder_name, AtFlags::REMOVEDIR)
                            .map_err(io::Error::from)?;
                    }
                    Ok(_) => return Ok(QuarantineReconciliation::Unrecovered),
                    Err(Errno::NOENT) => {
                        return reconcile_quarantine_in_holder(
                            &parent,
                            parent_path,
                            QuarantineEntryNames {
                                staged: staged_name,
                                quarantine: quarantine_name,
                            },
                            provenance_name,
                            &directory,
                            holder_name,
                            &expected,
                        );
                    }
                    Err(Errno::NOTDIR | Errno::LOOP) => {
                        return Ok(QuarantineReconciliation::Unrecovered);
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            Err(Errno::NOENT) => {}
            Err(Errno::NOTDIR | Errno::LOOP) => {
                return Ok(QuarantineReconciliation::Unrecovered);
            }
            Err(error) => return Err(error.into()),
        }
    }
    let original = match statat(&parent, staged_name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(metadata) if stat_identity(&metadata)? == expected.staged => {
            Some(openat(&parent, staged_name, flags, Mode::empty()).map_err(io::Error::from)?)
        }
        Ok(_) => return Ok(QuarantineReconciliation::Unrecovered),
        Err(Errno::NOENT) => None,
        Err(Errno::NOTDIR | Errno::LOOP) => return Ok(QuarantineReconciliation::Unrecovered),
        Err(error) => return Err(error.into()),
    };
    let quarantine_dir = match openat(&parent, quarantine_name, flags, Mode::empty()) {
        Ok(directory) => directory,
        Err(Errno::NOENT) => {
            std::fs::File::open(parent_path)?.sync_all()?;
            return Ok(if original.is_some() {
                QuarantineReconciliation::Staged
            } else {
                QuarantineReconciliation::Removed
            });
        }
        Err(Errno::NOTDIR | Errno::LOOP) => return Ok(QuarantineReconciliation::Unrecovered),
        Err(error) => return Err(error.into()),
    };
    let quarantine_metadata = fstat(&quarantine_dir).map_err(io::Error::from)?;
    if stat_identity(&quarantine_metadata)? != expected.quarantine {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    let Some(stage_token_identity) = expected.stage_token else {
        return Ok(QuarantineReconciliation::Unrecovered);
    };
    if !provenance_matches_with_identity(
        &quarantine_dir,
        QUARANTINE_STAGE_TOKEN_FILE,
        staged_name,
        Some(stage_token_identity),
    )? {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    let mut moved_staged = false;
    let mut moved_provenance = false;
    let mut moved_sidecar = false;
    for entry in Dir::read_from(&quarantine_dir).map_err(io::Error::from)? {
        let entry = entry.map_err(io::Error::from)?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name.as_bytes() == CURRENT_DIRECTORY_ENTRY || name.as_bytes() == PARENT_DIRECTORY_ENTRY {
            continue;
        }
        let metadata = snapshot_stat(&quarantine_dir, name)?;
        let file_type = FileType::from_raw_mode(metadata.st_mode);
        if name == staged_name && file_type.is_dir() {
            if stat_identity(&metadata)? != expected.staged || original.is_some() {
                return Ok(QuarantineReconciliation::Unrecovered);
            }
            moved_staged = true;
        } else if name == OsStr::new(provenance_name) && file_type.is_file() {
            moved_provenance = true;
        } else if name == OsStr::new(sidecar_name) && file_type.is_file() {
            if expected.sidecar != Some(stat_identity(&metadata)?) {
                return Ok(QuarantineReconciliation::Unrecovered);
            }
            moved_sidecar = true;
        } else if name != OsStr::new(QUARANTINE_STAGE_TOKEN_FILE) || !file_type.is_file() {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
    }
    let stage_dir = if moved_staged {
        Some(openat(&quarantine_dir, staged_name, flags, Mode::empty()).map_err(io::Error::from)?)
    } else {
        original
    };
    if let Some(stage_dir) = &stage_dir {
        let metadata = fstat(stage_dir).map_err(io::Error::from)?;
        if stat_identity(&metadata)? != expected.staged {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        let stage_token = provenance_matches(stage_dir, provenance_name, staged_name)?;
        if moved_provenance && stage_token {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        if !stage_token {
            if !moved_provenance
                || !provenance_matches(&quarantine_dir, provenance_name, staged_name)?
            {
                return Ok(QuarantineReconciliation::Unrecovered);
            }
            if restore_snapshot_entry(
                &quarantine_dir,
                OsStr::new(provenance_name),
                stage_dir,
                OsStr::new(provenance_name),
                quarantine,
            )
            .is_err()
            {
                return Ok(QuarantineReconciliation::Unrecovered);
            }
        }
        if moved_sidecar
            && restore_snapshot_entry(
                &quarantine_dir,
                OsStr::new(sidecar_name),
                stage_dir,
                OsStr::new(sidecar_name),
                quarantine,
            )
            .is_err()
        {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        if moved_sidecar {
            let restored = snapshot_stat(stage_dir, OsStr::new(sidecar_name))?;
            if expected.sidecar != Some(stat_identity(&restored)?) {
                restore_snapshot_entry(
                    stage_dir,
                    OsStr::new(sidecar_name),
                    &quarantine_dir,
                    OsStr::new(sidecar_name),
                    quarantine,
                )?;
                return Ok(QuarantineReconciliation::Unrecovered);
            }
        }
        if moved_staged
            && restore_snapshot_entry(
                &quarantine_dir,
                staged_name,
                &parent,
                staged_name,
                quarantine,
            )
            .is_err()
        {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
    } else {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    let current_quarantine = match statat(&parent, quarantine_name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(metadata) => metadata,
        Err(Errno::NOENT | Errno::NOTDIR) => {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        Err(error) => return Err(error.into()),
    };
    if stat_identity(&current_quarantine)? != expected.quarantine {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    match remove_empty_quarantine_with(
        &parent,
        &quarantine_dir,
        parent_path,
        QuarantineEntryNames { staged: staged_name, quarantine: quarantine_name },
        Some(stage_token_identity),
        record_holder,
    ) {
        Ok(()) => {
            std::fs::File::open(parent_path)?.sync_all()?;
            Ok(if stage_dir.is_some() {
                QuarantineReconciliation::Staged
            } else {
                QuarantineReconciliation::Removed
            })
        }
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::DirectoryNotEmpty
                    | io::ErrorKind::NotFound
                    | io::ErrorKind::InvalidData
            ) =>
        {
            Ok(QuarantineReconciliation::Unrecovered)
        }
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
pub(super) fn directory_is_empty(directory: &OwnedFd) -> io::Result<bool> {
    for entry in Dir::read_from(directory).map_err(io::Error::from)? {
        let entry = entry.map_err(io::Error::from)?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name.as_bytes() != CURRENT_DIRECTORY_ENTRY && name.as_bytes() != PARENT_DIRECTORY_ENTRY {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(unix)]
pub(super) fn token_only_quarantine(
    directory: &OwnedFd,
    staged_name: &OsStr,
    token_identity: (u64, u64),
) -> io::Result<bool> {
    if !provenance_matches_with_identity(
        directory,
        QUARANTINE_STAGE_TOKEN_FILE,
        staged_name,
        Some(token_identity),
    )? {
        return Ok(false);
    }
    for entry in Dir::read_from(directory).map_err(io::Error::from)? {
        let entry = entry.map_err(io::Error::from)?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name.as_bytes() != CURRENT_DIRECTORY_ENTRY
            && name.as_bytes() != PARENT_DIRECTORY_ENTRY
            && name != OsStr::new(QUARANTINE_STAGE_TOKEN_FILE)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(unix)]
fn directory_identity_matches(
    parent: &OwnedFd,
    name: &OsStr,
    expected: (u64, u64),
) -> io::Result<bool> {
    match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(metadata) => Ok(FileType::from_raw_mode(metadata.st_mode).is_dir()
            && stat_identity(&metadata)? == expected),
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(unix)]
struct QuarantineEntryNames<'a> {
    staged: &'a OsStr,
    quarantine: &'a OsStr,
}

#[cfg(unix)]
fn reconcile_quarantine_in_holder(
    parent: &OwnedFd,
    parent_path: &Path,
    names: QuarantineEntryNames<'_>,
    provenance_name: &str,
    holder: &OwnedFd,
    holder_name: &OsStr,
    expected: &StagedQuarantineIdentity,
) -> io::Result<QuarantineReconciliation> {
    let QuarantineEntryNames { staged: staged_name, quarantine: quarantine_name } = names;
    let Some(token_identity) = expected.stage_token else {
        return Ok(QuarantineReconciliation::Unrecovered);
    };
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let staged = match openat(parent, staged_name, flags, Mode::empty()) {
        Ok(directory) => {
            let metadata = fstat(&directory).map_err(io::Error::from)?;
            if stat_identity(&metadata)? != expected.staged
                || !provenance_matches(&directory, provenance_name, staged_name)?
            {
                return Ok(QuarantineReconciliation::Unrecovered);
            }
            Some(directory)
        }
        Err(Errno::NOENT) => None,
        Err(Errno::NOTDIR | Errno::LOOP) => {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        Err(error) => return Err(error.into()),
    };
    let quarantine = match openat(holder, quarantine_name, flags, Mode::empty()) {
        Ok(directory) => {
            let metadata = fstat(&directory).map_err(io::Error::from)?;
            if stat_identity(&metadata)? != expected.quarantine {
                return Ok(QuarantineReconciliation::Unrecovered);
            }
            Some(directory)
        }
        Err(Errno::NOENT) => None,
        Err(Errno::NOTDIR | Errno::LOOP) => {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        Err(error) => return Err(error.into()),
    };
    let token_name = OsStr::new(QUARANTINE_STAGE_TOKEN_FILE);
    let mut token_in_holder = false;
    for entry in Dir::read_from(holder).map_err(io::Error::from)? {
        let entry = entry.map_err(io::Error::from)?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name.as_bytes() == CURRENT_DIRECTORY_ENTRY || name.as_bytes() == PARENT_DIRECTORY_ENTRY {
            continue;
        }
        let metadata = snapshot_stat(holder, name)?;
        if name == quarantine_name
            && quarantine.is_some()
            && FileType::from_raw_mode(metadata.st_mode).is_dir()
            && stat_identity(&metadata)? == expected.quarantine
        {
            continue;
        }
        if name == token_name
            && FileType::from_raw_mode(metadata.st_mode).is_file()
            && stat_identity(&metadata)? == token_identity
        {
            token_in_holder = true;
            continue;
        }
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    let mut token_in_quarantine = false;
    if let Some(quarantine) = &quarantine {
        for entry in Dir::read_from(quarantine).map_err(io::Error::from)? {
            let entry = entry.map_err(io::Error::from)?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name.as_bytes() == CURRENT_DIRECTORY_ENTRY
                || name.as_bytes() == PARENT_DIRECTORY_ENTRY
            {
                continue;
            }
            let metadata = snapshot_stat(quarantine, name)?;
            if name == token_name
                && FileType::from_raw_mode(metadata.st_mode).is_file()
                && stat_identity(&metadata)? == token_identity
            {
                token_in_quarantine = true;
                continue;
            }
            return Ok(QuarantineReconciliation::Unrecovered);
        }
    }
    if token_in_holder && token_in_quarantine
        || quarantine.is_some() && !token_in_holder && !token_in_quarantine
    {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    if token_in_quarantine {
        let Some(quarantine) = &quarantine else {
            return Ok(QuarantineReconciliation::Unrecovered);
        };
        if !provenance_matches_with_identity(
            quarantine,
            QUARANTINE_STAGE_TOKEN_FILE,
            staged_name,
            Some(token_identity),
        )? {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        if restore_snapshot_entry(quarantine, token_name, holder, token_name, parent_path).is_err()
        {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
    }
    if (token_in_holder || token_in_quarantine)
        && !provenance_matches_with_identity(
            holder,
            QUARANTINE_STAGE_TOKEN_FILE,
            staged_name,
            Some(token_identity),
        )?
    {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    if quarantine.is_some() {
        if !directory_identity_matches(holder, quarantine_name, expected.quarantine)? {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        match unlinkat(holder, quarantine_name, AtFlags::REMOVEDIR) {
            Ok(()) => {}
            Err(Errno::NOTEMPTY | Errno::EXIST | Errno::NOENT | Errno::NOTDIR) => {
                return Ok(QuarantineReconciliation::Unrecovered);
            }
            Err(error) => return Err(error.into()),
        }
    }
    if token_in_holder || token_in_quarantine {
        if !provenance_matches_with_identity(
            holder,
            QUARANTINE_STAGE_TOKEN_FILE,
            staged_name,
            Some(token_identity),
        )? {
            return Ok(QuarantineReconciliation::Unrecovered);
        }
        unlinkat(holder, token_name, AtFlags::empty()).map_err(io::Error::from)?;
    }
    if !directory_is_empty(holder)? {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    let holder_metadata = fstat(holder).map_err(io::Error::from)?;
    let Some(recorded_holder) = &expected.holder else {
        return Ok(QuarantineReconciliation::Unrecovered);
    };
    if stat_identity(&holder_metadata)? != recorded_holder.identity {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    if !directory_identity_matches(parent, holder_name, recorded_holder.identity)? {
        return Ok(QuarantineReconciliation::Unrecovered);
    }
    unlinkat(parent, holder_name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
    std::fs::File::open(parent_path)?.sync_all()?;
    Ok(if staged.is_some() {
        QuarantineReconciliation::Staged
    } else {
        QuarantineReconciliation::Removed
    })
}

#[cfg(unix)]
pub(super) fn remove_empty_quarantine(
    parent: &OwnedFd,
    quarantine: &OwnedFd,
    quarantine_name: &OsStr,
    quarantine_path: &Path,
    staged_name: &OsStr,
    identity: &StagedQuarantineIdentity,
    record_quarantine: &mut impl FnMut(&Path, StagedQuarantineIdentity) -> io::Result<()>,
) -> io::Result<()> {
    let parent_path = quarantine_path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    remove_empty_quarantine_with(
        parent,
        quarantine,
        parent_path,
        QuarantineEntryNames { staged: staged_name, quarantine: quarantine_name },
        None,
        |holder| {
            let mut recorded = identity.clone();
            recorded.holder = Some(holder);
            record_quarantine(quarantine_path, recorded)
        },
    )
}

#[cfg(unix)]
fn remove_empty_quarantine_with(
    parent: &OwnedFd,
    quarantine: &OwnedFd,
    parent_path: &Path,
    names: QuarantineEntryNames<'_>,
    expected_token: Option<(u64, u64)>,
    record_holder: impl FnOnce(StagedQuarantineHolder) -> io::Result<()>,
) -> io::Result<()> {
    let QuarantineEntryNames { staged: staged_name, quarantine: quarantine_name } = names;
    if !provenance_matches_with_identity(
        quarantine,
        QUARANTINE_STAGE_TOKEN_FILE,
        staged_name,
        expected_token,
    )? {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let quarantine_metadata = fstat(quarantine).map_err(io::Error::from)?;
    let holder_directory =
        tempfile::Builder::new().prefix(QUARANTINE_CLEANUP_PREFIX).tempdir_in(parent_path)?;
    let holder_path = holder_directory.path();
    let holder_name = holder_path.file_name().ok_or(io::ErrorKind::InvalidData)?.to_os_string();
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let created_holder = open(holder_path, flags, Mode::empty()).map_err(io::Error::from)?;
    let holder = openat(parent, &holder_name, flags, Mode::empty()).map_err(io::Error::from)?;
    let created_metadata = fstat(&created_holder).map_err(io::Error::from)?;
    let bound_metadata = fstat(&holder).map_err(io::Error::from)?;
    if stat_identity(&created_metadata)? != stat_identity(&bound_metadata)? {
        return Err(io::ErrorKind::InvalidData.into());
    }
    std::fs::File::from(created_holder).sync_all()?;
    std::fs::File::open(parent_path)?.sync_all()?;
    record_holder(StagedQuarantineHolder {
        path: holder_path.to_path_buf(),
        identity: stat_identity(&bound_metadata)?,
    })?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let moved_quarantine = rustix::fs::renameat_with(
        parent,
        quarantine_name,
        &holder,
        quarantine_name,
        rustix::fs::RenameFlags::NOREPLACE,
    );
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let moved_quarantine: Result<(), Errno> = Err(Errno::NOSYS);
    if let Err(error) = moved_quarantine {
        return Err(error.into());
    }
    let holder_path = holder_directory.keep();
    let mut token_moved = false;
    let removal = (|| -> io::Result<()> {
        let moved = snapshot_stat(&holder, quarantine_name)?;
        if stat_identity(&moved)? != stat_identity(&quarantine_metadata)? {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let token_metadata = snapshot_stat(quarantine, OsStr::new(QUARANTINE_STAGE_TOKEN_FILE))?;
        let token_identity = stat_identity(&token_metadata)?;
        if !FileType::from_raw_mode(token_metadata.st_mode).is_file()
            || expected_token.is_some_and(|identity| identity != token_identity)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        restore_snapshot_entry(
            quarantine,
            OsStr::new(QUARANTINE_STAGE_TOKEN_FILE),
            &holder,
            OsStr::new(QUARANTINE_STAGE_TOKEN_FILE),
            &holder_path,
        )?;
        token_moved = true;
        let moved_token = snapshot_stat(&holder, OsStr::new(QUARANTINE_STAGE_TOKEN_FILE))?;
        if stat_identity(&moved_token)? != stat_identity(&token_metadata)? {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let ready = snapshot_stat(&holder, quarantine_name)?;
        if stat_identity(&ready)? != stat_identity(&quarantine_metadata)? {
            return Err(io::ErrorKind::InvalidData.into());
        }
        unlinkat(&holder, quarantine_name, AtFlags::REMOVEDIR).map_err(io::Error::from)
    })();
    if let Err(error) = removal {
        let current = statat(&holder, quarantine_name, AtFlags::SYMLINK_NOFOLLOW);
        if !matches!(current, Ok(ref metadata) if stat_identity(metadata)? == stat_identity(&quarantine_metadata)?)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if token_moved {
            restore_snapshot_entry(
                &holder,
                OsStr::new(QUARANTINE_STAGE_TOKEN_FILE),
                quarantine,
                OsStr::new(QUARANTINE_STAGE_TOKEN_FILE),
                &holder_path,
            )?;
        }
        restore_snapshot_entry(&holder, quarantine_name, parent, quarantine_name, &holder_path)?;
        unlinkat(parent, &holder_name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
        return Err(error);
    }
    unlinkat(&holder, QUARANTINE_STAGE_TOKEN_FILE, AtFlags::empty()).map_err(io::Error::from)?;
    unlinkat(parent, &holder_name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
    match statat(parent, quarantine_name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => Ok(()),
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(unix)]
fn provenance_matches(directory: &OwnedFd, name: &str, staged_name: &OsStr) -> io::Result<bool> {
    provenance_matches_with_identity(directory, name, staged_name, None)
}

#[cfg(unix)]
fn provenance_matches_with_identity(
    directory: &OwnedFd,
    name: &str,
    staged_name: &OsStr,
    expected: Option<(u64, u64)>,
) -> io::Result<bool> {
    let token = match openat(
        directory,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(token) => token,
        Err(Errno::NOENT | Errno::LOOP | Errno::ISDIR) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let metadata = fstat(&token).map_err(io::Error::from)?;
    let observed_identity = stat_identity(&metadata)?;
    if !FileType::from_raw_mode(metadata.st_mode).is_file()
        || expected.is_some_and(|identity| identity != observed_identity)
    {
        return Ok(false);
    }
    let mut bytes = Vec::new();
    std::fs::File::from(token)
        .take(staged_name.as_bytes().len() as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes == staged_name.as_bytes())
}
