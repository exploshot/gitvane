use super::*;

const STAGED_DELETE_RETRY_DELAY: Duration = Duration::from_millis(5);

pub fn remove_staged_directory_with(
    path: &Path,
    mut remove: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let mut attempts_remaining = MAX_STAGED_DELETE_ATTEMPTS;
    loop {
        attempts_remaining -= 1;
        match remove(path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error)
                if error.kind() == io::ErrorKind::DirectoryNotEmpty && attempts_remaining > 0 =>
            {
                thread::sleep(STAGED_DELETE_RETRY_DELAY);
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(unix)]
pub fn remove_staged_directory_tree_no_follow(
    path: &Path,
    expected_identity: (u64, u64),
) -> io::Result<()> {
    let parent_path = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let parent = open(parent_path, flags, Mode::empty()).map_err(io::Error::from)?;
    for attempt in 0..MAX_STAGED_DELETE_ATTEMPTS {
        let removal = (|| {
            let directory = openat(&parent, name, flags, Mode::empty()).map_err(io::Error::from)?;
            let metadata = fstat(&directory).map_err(io::Error::from)?;
            if stat_identity(&metadata)? != expected_identity {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if let Some(building) = validate_guest_stage_precommit(&directory, path)? {
                remove_directory_entries_no_follow(&directory, path, 0)?;
                let building_name = OsStr::new(crate::agent_worktrees::GUEST_SETUP_MERGE_BUILDING);
                let building_path = path.join(building_name);
                for entry in Dir::read_from(&directory).map_err(io::Error::from)? {
                    let entry = entry.map_err(io::Error::from)?;
                    let name = OsStr::from_bytes(entry.file_name().to_bytes());
                    if name.as_bytes() != CURRENT_DIRECTORY_ENTRY
                        && name.as_bytes() != PARENT_DIRECTORY_ENTRY
                        && name != building_name
                    {
                        return Err(guest_stage_error(
                            &path.join(name),
                            io::ErrorKind::InvalidData.into(),
                        ));
                    }
                }
                let bound = snapshot_stat(&directory, building_name)
                    .map_err(|error| guest_stage_error(&building_path, error))?;
                if stat_identity(&bound)? != stat_identity(&building)?
                    || !FileType::from_raw_mode(bound.st_mode).is_file()
                    || bound.st_size != 0
                {
                    return Err(guest_stage_error(
                        &building_path,
                        io::ErrorKind::InvalidData.into(),
                    ));
                }
                unlinkat(&directory, building_name, AtFlags::empty())
                    .map_err(|error| guest_stage_error(&building_path, error.into()))?;
            }
            let bound = snapshot_stat(&parent, name)?;
            if stat_identity(&bound)? != expected_identity {
                return Err(io::ErrorKind::InvalidData.into());
            }
            unlinkat(&parent, name, AtFlags::REMOVEDIR).map_err(io::Error::from)
        })();
        match removal {
            Ok(()) => return require_guest_stage_absent(&parent, name, path, None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return require_guest_stage_absent(&parent, name, path, Some(error));
            }
            Err(error)
                if error.kind() == io::ErrorKind::DirectoryNotEmpty
                    && attempt + 1 < MAX_STAGED_DELETE_ATTEMPTS =>
            {
                thread::sleep(STAGED_DELETE_RETRY_DELAY);
            }
            Err(error) => return Err(error),
        }
    }
    Err(guest_stage_error(path, io::ErrorKind::DirectoryNotEmpty.into()))
}

#[cfg(unix)]
fn validate_guest_stage_precommit(directory: &OwnedFd, path: &Path) -> io::Result<Option<Stat>> {
    use crate::agent_worktrees::{
        GUEST_SETUP_MERGE_BUILDING, GUEST_SETUP_MERGE_DELETE, GUEST_SETUP_MERGE_INSTALL,
        GUEST_SETUP_MERGE_NEXT, GUEST_SETUP_MERGE_OLD, GUEST_SETUP_MERGE_READY,
        GUEST_SETUP_MERGE_SETTLED,
    };

    for marker in [GUEST_SETUP_MERGE_READY, GUEST_SETUP_MERGE_SETTLED] {
        match statat(directory, marker, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => {}
            Ok(_) => return Err(guest_stage_error(path, io::ErrorKind::InvalidData.into())),
            Err(error) => return Err(guest_stage_error(path, error.into())),
        }
    }
    let mut building = None;
    let mut entries_present = false;
    for entry in Dir::read_from(directory).map_err(io::Error::from)? {
        let entry = entry.map_err(io::Error::from)?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name.as_bytes() == CURRENT_DIRECTORY_ENTRY || name.as_bytes() == PARENT_DIRECTORY_ENTRY {
            continue;
        }
        entries_present = true;
        let entry_path = path.join(name);
        let metadata = snapshot_stat(directory, name)
            .map_err(|error| guest_stage_error(&entry_path, error))?;
        let kind = FileType::from_raw_mode(metadata.st_mode);
        match name.to_str() {
            Some(GUEST_SETUP_MERGE_BUILDING) if kind.is_file() && metadata.st_size == 0 => {
                building = Some(metadata);
            }
            Some(GUEST_SETUP_MERGE_NEXT) if kind.is_dir() => {}
            Some(GUEST_SETUP_MERGE_INSTALL | GUEST_SETUP_MERGE_DELETE) if kind.is_dir() => {
                let manifest = openat(
                    directory,
                    name,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|error| guest_stage_error(&entry_path, error.into()))?;
                let opened = fstat(&manifest).map_err(io::Error::from)?;
                if stat_identity(&opened)? != stat_identity(&metadata)? {
                    return Err(guest_stage_error(path, io::ErrorKind::InvalidData.into()));
                }
                for child in Dir::read_from(&manifest).map_err(io::Error::from)? {
                    let child = child.map_err(io::Error::from)?;
                    let child_name = OsStr::from_bytes(child.file_name().to_bytes());
                    if child_name.as_bytes() == CURRENT_DIRECTORY_ENTRY
                        || child_name.as_bytes() == PARENT_DIRECTORY_ENTRY
                    {
                        continue;
                    }
                    let child_metadata = snapshot_stat(&manifest, child_name)
                        .map_err(|error| guest_stage_error(&entry_path.join(child_name), error))?;
                    if !FileType::from_raw_mode(child_metadata.st_mode).is_file()
                        || child_metadata.st_size != 0
                    {
                        return Err(guest_stage_error(path, io::ErrorKind::InvalidData.into()));
                    }
                }
            }
            Some(GUEST_SETUP_MERGE_OLD) if kind.is_dir() => {
                let old = openat(
                    directory,
                    name,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|error| guest_stage_error(&entry_path, error.into()))?;
                let opened = fstat(&old).map_err(io::Error::from)?;
                if stat_identity(&opened)? != stat_identity(&metadata)? {
                    return Err(guest_stage_error(path, io::ErrorKind::InvalidData.into()));
                }
                for child in Dir::read_from(&old).map_err(io::Error::from)? {
                    let child = child.map_err(io::Error::from)?;
                    let child_name = child.file_name().to_bytes();
                    if child_name != CURRENT_DIRECTORY_ENTRY && child_name != PARENT_DIRECTORY_ENTRY
                    {
                        return Err(guest_stage_error(path, io::ErrorKind::InvalidData.into()));
                    }
                }
            }
            _ => return Err(guest_stage_error(&entry_path, io::ErrorKind::InvalidData.into())),
        }
    }
    if building.is_none() && entries_present {
        return Err(guest_stage_error(path, io::ErrorKind::InvalidData.into()));
    }
    Ok(building)
}

#[cfg(unix)]
fn guest_stage_error(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        GuestStageEntryError { path: path.to_path_buf(), detail: error.to_string() },
    )
}

#[cfg(unix)]
#[derive(Debug)]
pub struct GuestStageEntryError {
    pub path: std::path::PathBuf,
    detail: String,
}

#[cfg(unix)]
impl std::fmt::Display for GuestStageEntryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.path.display(), self.detail)
    }
}

#[cfg(unix)]
impl std::error::Error for GuestStageEntryError {}

#[cfg(unix)]
fn require_guest_stage_absent(
    parent: &OwnedFd,
    name: &OsStr,
    path: &Path,
    removal_error: Option<io::Error>,
) -> io::Result<()> {
    match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => Ok(()),
        Ok(_) => match removal_error {
            Some(error) => Err(error),
            None => Err(guest_stage_error(path, io::ErrorKind::InvalidData.into())),
        },
        Err(error) => Err(guest_stage_error(path, error.into())),
    }
}

#[cfg(unix)]
fn remove_directory_entries_no_follow(
    directory: &OwnedFd,
    path: &Path,
    depth: usize,
) -> io::Result<()> {
    if depth >= MAX_STAGED_TREE_DEPTH {
        return Err(guest_stage_error(path, io::ErrorKind::InvalidData.into()));
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    for entry in Dir::read_from(directory).map_err(io::Error::from)? {
        let entry = entry.map_err(io::Error::from)?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name.as_bytes() == CURRENT_DIRECTORY_ENTRY || name.as_bytes() == PARENT_DIRECTORY_ENTRY {
            continue;
        }
        let entry_path = path.join(name);
        let metadata = snapshot_stat(directory, name)
            .map_err(|error| guest_stage_error(&entry_path, error))?;
        let kind = FileType::from_raw_mode(metadata.st_mode);
        if depth == 0 {
            match name.to_str() {
                Some(crate::agent_worktrees::GUEST_SETUP_MERGE_BUILDING)
                    if kind.is_file() && metadata.st_size == 0 =>
                {
                    continue;
                }
                Some(crate::agent_worktrees::GUEST_SETUP_MERGE_NEXT)
                | Some(crate::agent_worktrees::GUEST_SETUP_MERGE_OLD)
                | Some(crate::agent_worktrees::GUEST_SETUP_MERGE_INSTALL)
                | Some(crate::agent_worktrees::GUEST_SETUP_MERGE_DELETE)
                    if kind.is_dir() => {}
                _ => return Err(guest_stage_error(&entry_path, io::ErrorKind::InvalidData.into())),
            }
        }
        if depth == 1
            && matches!(
                path.file_name().and_then(|name| name.to_str()),
                Some(
                    crate::agent_worktrees::GUEST_SETUP_MERGE_INSTALL
                        | crate::agent_worktrees::GUEST_SETUP_MERGE_DELETE
                )
            )
            && (!kind.is_file() || metadata.st_size != 0)
        {
            return Err(guest_stage_error(&entry_path, io::ErrorKind::InvalidData.into()));
        }
        if depth == 0 && name == OsStr::new(crate::agent_worktrees::GUEST_SETUP_MERGE_OLD) {
            let bound = snapshot_stat(directory, name)
                .map_err(|error| guest_stage_error(&entry_path, error))?;
            if stat_identity(&bound)? != stat_identity(&metadata)? {
                return Err(guest_stage_error(&entry_path, io::ErrorKind::InvalidData.into()));
            }
            unlinkat(directory, name, AtFlags::REMOVEDIR)
                .map_err(|error| guest_stage_error(&entry_path, error.into()))?;
            continue;
        }
        if kind.is_dir() {
            let child = openat(directory, name, flags, Mode::empty())
                .map_err(|error| guest_stage_error(&entry_path, error.into()))?;
            let opened = fstat(&child).map_err(io::Error::from)?;
            if stat_identity(&opened)? != stat_identity(&metadata)? {
                return Err(guest_stage_error(&entry_path, io::ErrorKind::InvalidData.into()));
            }
            remove_directory_entries_no_follow(&child, &entry_path, depth + 1)?;
            let bound = snapshot_stat(directory, name)
                .map_err(|error| guest_stage_error(&entry_path, error))?;
            if stat_identity(&bound)? != stat_identity(&metadata)? {
                return Err(guest_stage_error(&entry_path, io::ErrorKind::InvalidData.into()));
            }
            unlinkat(directory, name, AtFlags::REMOVEDIR)
                .map_err(|error| guest_stage_error(&entry_path, error.into()))?;
        } else if kind.is_file() {
            let bound = snapshot_stat(directory, name)
                .map_err(|error| guest_stage_error(&entry_path, error))?;
            if stat_identity(&bound)? != stat_identity(&metadata)? {
                return Err(guest_stage_error(&entry_path, io::ErrorKind::InvalidData.into()));
            }
            unlinkat(directory, name, AtFlags::empty())
                .map_err(|error| guest_stage_error(&entry_path, error.into()))?;
        } else {
            return Err(guest_stage_error(&entry_path, io::ErrorKind::InvalidData.into()));
        }
    }
    Ok(())
}

pub fn remove_staged_directory_until_done(
    mut remove: impl FnMut() -> io::Result<bool>,
) -> io::Result<bool> {
    for attempt in 0..MAX_STAGED_DELETE_ATTEMPTS {
        if remove()? {
            return Ok(true);
        }
        if attempt + 1 < MAX_STAGED_DELETE_ATTEMPTS {
            thread::sleep(STAGED_DELETE_RETRY_DELAY);
        }
    }
    Ok(false)
}

#[cfg(unix)]
pub fn remove_staged_directory_without_checkout(
    path: &Path,
    provenance_name: Option<&str>,
    sidecar_name: &str,
    expected_identity: (u64, u64),
) -> io::Result<bool> {
    remove_staged_directory_direct_with(
        path,
        provenance_name,
        sidecar_name,
        Some(expected_identity),
    )
}

#[cfg(unix)]
pub fn remove_staged_directory_without_checkout_recorded(
    path: &Path,
    provenance_name: &str,
    sidecar_name: &str,
    expected_identity: (u64, u64),
    record_quarantine: impl FnMut(&Path, StagedQuarantineIdentity) -> io::Result<()>,
) -> io::Result<bool> {
    remove_staged_directory_without_checkout_bound_with(
        path,
        Some(provenance_name),
        sidecar_name,
        Some(expected_identity),
        record_quarantine,
    )
}

#[cfg(not(unix))]
pub fn remove_staged_directory_without_checkout(
    path: &Path,
    provenance_name: Option<&str>,
    sidecar_name: &str,
) -> io::Result<bool> {
    if provenance_name.is_some() {
        return Ok(false);
    }
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    }
    let mut sidecar_present = false;
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let entry_name = entry.file_name();
        if entry_name == std::ffi::OsStr::new(sidecar_name) {
            if !entry.file_type()?.is_file() {
                return Ok(false);
            }
            sidecar_present = true;
        } else {
            return Ok(false);
        }
    }
    if sidecar_present {
        std::fs::remove_file(path.join(sidecar_name))?;
    }
    match std::fs::remove_dir(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn remove_staged_directory_direct_with(
    path: &Path,
    provenance_name: Option<&str>,
    sidecar_name: &str,
    expected_identity: Option<(u64, u64)>,
) -> io::Result<bool> {
    let parent_path = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let parent = open(parent_path, flags, Mode::empty()).map_err(io::Error::from)?;
    let directory = match openat(&parent, name, flags, Mode::empty()) {
        Ok(directory) => directory,
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let identity = stat_identity(&fstat(&directory).map_err(io::Error::from)?)?;
    if expected_identity.is_some_and(|expected| expected != identity) {
        return Ok(false);
    }
    let mut token_identity = None;
    if let Some(provenance) = provenance_name {
        let token = match openat(
            &directory,
            provenance,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(token) => token,
            Err(Errno::NOENT | Errno::LOOP | Errno::ISDIR) => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        let metadata = fstat(&token).map_err(io::Error::from)?;
        if !FileType::from_raw_mode(metadata.st_mode).is_file() {
            return Ok(false);
        }
        let mut bytes = Vec::new();
        std::fs::File::from(token)
            .take(name.as_bytes().len() as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes != name.as_bytes() {
            return Ok(false);
        }
        token_identity = Some(stat_identity(&metadata)?);
    }
    let mut sidecar_identity = None;
    for entry in Dir::read_from(&directory).map_err(io::Error::from)? {
        let entry = entry.map_err(io::Error::from)?;
        let entry_name = OsStr::from_bytes(entry.file_name().to_bytes());
        if entry_name.as_bytes() == CURRENT_DIRECTORY_ENTRY
            || entry_name.as_bytes() == PARENT_DIRECTORY_ENTRY
        {
            continue;
        }
        if entry_name != OsStr::new(sidecar_name)
            && !provenance_name.is_some_and(|provenance| entry_name == OsStr::new(provenance))
        {
            return Ok(false);
        }
        let metadata =
            statat(&directory, entry_name, AtFlags::SYMLINK_NOFOLLOW).map_err(io::Error::from)?;
        if !FileType::from_raw_mode(metadata.st_mode).is_file() {
            return Ok(false);
        }
        if entry_name == OsStr::new(sidecar_name) {
            sidecar_identity = Some(stat_identity(&metadata)?);
        }
    }
    let current = match statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(current) => current,
        Err(Errno::NOENT | Errno::NOTDIR) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if stat_identity(&current)? != identity {
        return Ok(false);
    }
    if let Some(sidecar_identity) = sidecar_identity {
        let sidecar = OsStr::new(sidecar_name);
        let current = match statat(&directory, sidecar, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(current) => current,
            Err(Errno::NOENT) => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        if stat_identity(&current)? != sidecar_identity {
            return Ok(false);
        }
        unlinkat(&directory, sidecar, AtFlags::empty()).map_err(io::Error::from)?;
        match statat(&directory, sidecar, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => return Ok(false),
            Err(Errno::NOENT) => {}
            Err(error) => return Err(error.into()),
        }
    }
    if let Some(provenance) = provenance_name {
        for entry in Dir::read_from(&directory).map_err(io::Error::from)? {
            let entry = entry.map_err(io::Error::from)?;
            let entry_name = OsStr::from_bytes(entry.file_name().to_bytes());
            if entry_name.as_bytes() != CURRENT_DIRECTORY_ENTRY
                && entry_name.as_bytes() != PARENT_DIRECTORY_ENTRY
                && entry_name != OsStr::new(provenance)
            {
                return Ok(false);
            }
        }
        let current = match statat(&directory, provenance, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(current) => current,
            Err(Errno::NOENT) => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        if Some(stat_identity(&current)?) != token_identity {
            return Ok(false);
        }
        unlinkat(&directory, OsStr::new(provenance), AtFlags::empty()).map_err(io::Error::from)?;
    }
    let current = match statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(current) => current,
        Err(Errno::NOENT | Errno::NOTDIR) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if stat_identity(&current)? != identity {
        return Ok(false);
    }
    match unlinkat(&parent, name, AtFlags::REMOVEDIR).map_err(io::Error::from) {
        Ok(()) => Ok(true),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::NotFound
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn remove_staged_directory_without_checkout_bound_with(
    path: &Path,
    provenance_name: Option<&str>,
    sidecar_name: &str,
    expected_identity: Option<(u64, u64)>,
    mut record_quarantine: impl FnMut(&Path, StagedQuarantineIdentity) -> io::Result<()>,
) -> io::Result<bool> {
    let Some(parent_path) = path.parent() else {
        return Ok(false);
    };
    let Some(staged_name) = path.file_name() else {
        return Ok(false);
    };
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let parent = match open(parent_path, flags, Mode::empty()) {
        Ok(parent) => parent,
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let directory = match openat(&parent, staged_name, flags, Mode::empty()) {
        Ok(directory) => directory,
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if let Some((device, inode)) = expected_identity {
        let metadata = fstat(&directory).map_err(io::Error::from)?;
        if stat_identity(&metadata)? != (device, inode) {
            return Ok(false);
        }
    }
    let mut token_metadata = None;
    if let Some(provenance_name) = provenance_name {
        let token = match openat(
            &directory,
            provenance_name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(token) => token,
            Err(Errno::NOENT | Errno::LOOP | Errno::ISDIR) => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        let metadata = fstat(&token).map_err(io::Error::from)?;
        if !FileType::from_raw_mode(metadata.st_mode).is_file() {
            return Ok(false);
        }
        let mut provenance = Vec::new();
        std::fs::File::from(token)
            .take(staged_name.as_bytes().len() as u64 + 1)
            .read_to_end(&mut provenance)?;
        if provenance != staged_name.as_bytes() {
            return Ok(false);
        }
        token_metadata = Some(metadata);
    }
    let entries = Dir::read_from(&directory).map_err(io::Error::from)?;
    let mut sidecar_identity = None;
    for entry in entries {
        let entry = entry.map_err(io::Error::from)?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name.as_bytes() == CURRENT_DIRECTORY_ENTRY || name.as_bytes() == PARENT_DIRECTORY_ENTRY {
            continue;
        }
        if !provenance_name.is_some_and(|provenance| name.as_bytes() == provenance.as_bytes())
            && name.as_bytes() != sidecar_name.as_bytes()
        {
            return Ok(false);
        }
        let metadata = match statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(metadata) => metadata,
            Err(Errno::NOENT) => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        if !FileType::from_raw_mode(metadata.st_mode).is_file() {
            return Ok(false);
        }
        if name.as_bytes() == sidecar_name.as_bytes() {
            sidecar_identity = Some(stat_identity(&metadata)?);
        }
    }
    let staged_metadata = fstat(&directory).map_err(io::Error::from)?;
    let current_metadata = match statat(&parent, staged_name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(metadata) => metadata,
        Err(Errno::NOENT | Errno::NOTDIR) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if staged_metadata.st_dev != current_metadata.st_dev
        || staged_metadata.st_ino != current_metadata.st_ino
    {
        return Ok(false);
    }
    let quarantine_path = reserve_quarantine_path(parent_path)?;
    let quarantine_name =
        quarantine_path.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
    record_quarantine(
        &quarantine_path,
        StagedQuarantineIdentity {
            staged: stat_identity(&staged_metadata)?,
            quarantine: PENDING_QUARANTINE_IDENTITY,
            stage_token: None,
            sidecar: None,
            holder: None,
        },
    )?;
    let quarantine_directory = create_reserved_quarantine(&parent, quarantine_name)?;
    let bound_metadata = fstat(&quarantine_directory).map_err(io::Error::from)?;
    let token = openat(
        &quarantine_directory,
        QUARANTINE_STAGE_TOKEN_FILE,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(io::Error::from)?;
    let mut token = std::fs::File::from(token);
    std::io::Write::write_all(&mut token, staged_name.as_bytes())?;
    token.sync_all()?;
    let stage_token_metadata = fstat(&token).map_err(io::Error::from)?;
    std::fs::File::from(
        openat(&quarantine_directory, ".", flags, Mode::empty()).map_err(io::Error::from)?,
    )
    .sync_all()?;
    std::fs::File::open(parent_path)?.sync_all()?;
    let identity = StagedQuarantineIdentity {
        staged: stat_identity(&staged_metadata)?,
        quarantine: stat_identity(&bound_metadata)?,
        stage_token: Some(stat_identity(&stage_token_metadata)?),
        sidecar: sidecar_identity,
        holder: None,
    };
    macro_rules! discard_quarantine {
        () => {
            remove_empty_quarantine(
                &parent,
                &quarantine_directory,
                quarantine_name,
                &quarantine_path,
                staged_name,
                &identity,
                &mut record_quarantine,
            )
        };
    }
    macro_rules! restore_staged_quarantine {
        () => {
            restore_staged_directory(
                &parent,
                staged_name,
                &quarantine_directory,
                quarantine_name,
                &quarantine_path,
                &identity,
                &mut record_quarantine,
            )
        };
    }
    if let Err(error) = record_quarantine(&quarantine_path, identity.clone()) {
        unlinkat(&quarantine_directory, QUARANTINE_STAGE_TOKEN_FILE, AtFlags::empty())
            .map_err(io::Error::from)?;
        unlinkat(&parent, quarantine_name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
        return Err(error);
    }
    if let Some(sidecar_identity) = sidecar_identity {
        let sidecar = OsStr::new(sidecar_name);
        match renameat(&directory, sidecar, &quarantine_directory, sidecar) {
            Ok(()) => {}
            Err(Errno::NOENT | Errno::NOTDIR | Errno::ISDIR) => {
                discard_quarantine!()?;
                return Ok(false);
            }
            Err(error) => return Err(error.into()),
        }
        let moved = snapshot_stat(&quarantine_directory, sidecar)?;
        if stat_identity(&moved)? != sidecar_identity
            || !FileType::from_raw_mode(moved.st_mode).is_file()
        {
            restore_snapshot_entry(
                &quarantine_directory,
                sidecar,
                &directory,
                sidecar,
                &quarantine_path,
            )?;
            discard_quarantine!()?;
            return Ok(false);
        }
        if let Err(error) =
            unlinkat(&quarantine_directory, sidecar, AtFlags::empty()).map_err(io::Error::from)
        {
            restore_snapshot_entry(
                &quarantine_directory,
                sidecar,
                &directory,
                sidecar,
                &quarantine_path,
            )?;
            discard_quarantine!()?;
            return Err(error);
        }
    }
    match renameat(&parent, staged_name, &quarantine_directory, staged_name) {
        Ok(()) => {}
        Err(Errno::NOENT | Errno::NOTDIR) => {
            discard_quarantine!()?;
            return Ok(false);
        }
        Err(error) => {
            discard_quarantine!()?;
            return Err(error.into());
        }
    }
    let moved_metadata = match statat(&quarantine_directory, staged_name, AtFlags::SYMLINK_NOFOLLOW)
    {
        Ok(metadata) => metadata,
        Err(error) => {
            return Err(io::Error::other(format!(
                "{STAGED_DIRECTORY_CHANGED}: {}: {error}",
                quarantine_path.display()
            )));
        }
    };
    if staged_metadata.st_dev != moved_metadata.st_dev
        || staged_metadata.st_ino != moved_metadata.st_ino
    {
        return restore_staged_quarantine!();
    }
    if let Some(provenance_name) = provenance_name {
        match renameat(&directory, provenance_name, &quarantine_directory, provenance_name) {
            Ok(()) => {}
            Err(Errno::NOENT | Errno::NOTDIR | Errno::ISDIR) => {
                return restore_staged_quarantine!();
            }
            Err(error) => return Err(error.into()),
        }
        let moved_token = snapshot_stat(&quarantine_directory, OsStr::new(provenance_name))?;
        let recorded = token_metadata.ok_or(io::ErrorKind::InvalidData)?;
        if stat_identity(&moved_token)? != stat_identity(&recorded)? {
            restore_snapshot_entry(
                &quarantine_directory,
                OsStr::new(provenance_name),
                &directory,
                OsStr::new(provenance_name),
                &quarantine_path,
            )?;
            return restore_staged_quarantine!();
        }
    }
    match unlinkat(&quarantine_directory, staged_name, AtFlags::REMOVEDIR).map_err(io::Error::from)
    {
        Ok(()) => {
            if let Some(provenance_name) = provenance_name {
                unlinkat(&quarantine_directory, OsStr::new(provenance_name), AtFlags::empty())
                    .map_err(io::Error::from)?;
            }
            discard_quarantine!()?;
            std::fs::File::open(parent_path)?.sync_all()?;
            Ok(true)
        }
        Err(error) => {
            if let Some(provenance_name) = provenance_name {
                restore_snapshot_entry(
                    &quarantine_directory,
                    OsStr::new(provenance_name),
                    &directory,
                    OsStr::new(provenance_name),
                    &quarantine_path,
                )?;
            }
            let restored = restore_staged_quarantine!();
            if matches!(
                error.kind(),
                io::ErrorKind::DirectoryNotEmpty
                    | io::ErrorKind::NotFound
                    | io::ErrorKind::NotADirectory
            ) {
                return restored;
            }
            restored?;
            Err(error)
        }
    }
}

#[cfg(unix)]
fn restore_staged_directory(
    parent: &OwnedFd,
    staged_name: &OsStr,
    quarantine_directory: &OwnedFd,
    quarantine_name: &OsStr,
    quarantine_path: &Path,
    identity: &StagedQuarantineIdentity,
    record_quarantine: &mut impl FnMut(&Path, StagedQuarantineIdentity) -> io::Result<()>,
) -> io::Result<bool> {
    match statat(parent, staged_name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => {}
        Ok(_) => {
            return Err(io::Error::other(format!(
                "{STAGED_DIRECTORY_CHANGED}: {}",
                quarantine_path.display()
            )));
        }
        Err(error) => {
            return Err(io::Error::other(format!(
                "{STAGED_DIRECTORY_CHANGED}: {}: {error}",
                quarantine_path.display()
            )));
        }
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let restored = rustix::fs::renameat_with(
        quarantine_directory,
        staged_name,
        parent,
        staged_name,
        rustix::fs::RenameFlags::NOREPLACE,
    );
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let restored = Err(Errno::NOSYS);
    match restored {
        Ok(()) => {
            remove_empty_quarantine(
                parent,
                quarantine_directory,
                quarantine_name,
                quarantine_path,
                staged_name,
                identity,
                record_quarantine,
            )?;
            Ok(false)
        }
        Err(error) => Err(io::Error::other(format!(
            "{STAGED_DIRECTORY_CHANGED}: {}: {error}",
            quarantine_path.display()
        ))),
    }
}
