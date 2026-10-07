use std::io;
#[cfg(unix)]
use std::io::Read;
use std::path::Path;
use std::thread;
use std::time::Duration;

#[cfg(unix)]
use rustix::fs::{
    AtFlags, Dir, FileType, Mode, OFlags, Stat, fstat, open, openat, renameat, statat, unlinkat,
};
#[cfg(unix)]
use rustix::io::Errno;
#[cfg(unix)]
use std::ffi::OsStr;
#[cfg(unix)]
use std::os::fd::OwnedFd;
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;

const MAX_STAGED_DELETE_ATTEMPTS: usize = 64;
const STAGED_DELETE_RETRY_DELAY: Duration = Duration::from_millis(5);
#[cfg(unix)]
const CURRENT_DIRECTORY_ENTRY: &[u8] = b".";
#[cfg(unix)]
const PARENT_DIRECTORY_ENTRY: &[u8] = b"..";
#[cfg(unix)]
const STAGED_DELETE_QUARANTINE_PREFIX: &str = "gitvane-staged-prune-";
#[cfg(unix)]
const STAGED_DIRECTORY_CHANGED: &str = "staged directory changed during removal";

#[derive(Clone, Copy)]
pub enum SnapshotKind {
    Directory,
    File,
    Symlink,
}

pub struct SnapshotEntry {
    pub relative: std::path::PathBuf,
    pub kind: SnapshotKind,
    metadata: Option<SnapshotMetadata>,
    #[cfg(unix)]
    root_identity: Option<(u64, u64)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SnapshotMetadata {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    size: i128,
    modified_seconds: i128,
    modified_nanoseconds: i128,
}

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
#[cfg_attr(
    target_os = "linux",
    expect(clippy::useless_conversion, reason = "dev_t is u64 on Linux, i32 on macOS")
)]
fn stat_identity(metadata: &Stat) -> io::Result<(u64, u64)> {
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

fn validate_snapshot_relative(relative: &Path) -> io::Result<()> {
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
fn snapshot_stat(parent: &OwnedFd, name: &OsStr) -> io::Result<Stat> {
    statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|error| match error {
        Errno::NOENT | Errno::NOTDIR | Errno::LOOP => io::ErrorKind::InvalidData.into(),
        _ => io::Error::from(error),
    })
}

#[cfg(unix)]
fn validate_snapshot_kind(kind: SnapshotKind, file_type: FileType) -> io::Result<()> {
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

pub fn remove_snapshot_directory(root: &Path, entries: &[SnapshotEntry]) -> io::Result<()> {
    #[cfg(unix)]
    let parent = open(
        root.parent().ok_or(io::ErrorKind::InvalidInput)?,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    #[cfg(unix)]
    let name = root.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    #[cfg(unix)]
    let root_directory = openat(
        &parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    #[cfg(unix)]
    let root_identity = fstat(&root_directory).map_err(io::Error::from)?;
    #[cfg(unix)]
    let root_identity_value = stat_identity(&root_identity)?;
    for entry in entries {
        validate_snapshot_relative(&entry.relative)?;
        #[cfg(unix)]
        if entry.root_identity != Some(root_identity_value) {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    let mut recorded_metadata = entries
        .iter()
        .map(|entry| {
            entry
                .metadata
                .map(|metadata| (entry.relative.clone(), metadata))
                .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
        })
        .collect::<io::Result<std::collections::BTreeMap<_, _>>>()?;
    if recorded_metadata.len() != entries.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(unix)]
    for entry in entries {
        let (entry_parent, entry_name) = snapshot_parent(&root_directory, &entry.relative)?;
        let metadata = snapshot_stat(&entry_parent, entry_name)?;
        validate_snapshot_kind(entry.kind, FileType::from_raw_mode(metadata.st_mode))?;
        if recorded_metadata.get(&entry.relative) != Some(&SnapshotMetadata::try_from(&metadata)?) {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    for entry in entries.iter().rev() {
        #[cfg(unix)]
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
            let flags = match entry.kind {
                SnapshotKind::Directory => AtFlags::REMOVEDIR,
                SnapshotKind::File | SnapshotKind::Symlink => AtFlags::empty(),
            };
            unlinkat(&parent, name, flags).map_err(io::Error::from)?;
            if let Some(parent_relative) = entry.relative.parent()
                && !parent_relative.as_os_str().is_empty()
            {
                let (grandparent, parent_name) = snapshot_parent(&root_directory, parent_relative)?;
                let parent_metadata = snapshot_stat(&grandparent, parent_name)?;
                recorded_metadata.insert(
                    parent_relative.to_path_buf(),
                    SnapshotMetadata::try_from(&parent_metadata)?,
                );
            }
        }
        #[cfg(not(unix))]
        {
            let recorded =
                recorded_metadata.get(&entry.relative).ok_or(io::ErrorKind::InvalidData)?;
            let path = root.join(&entry.relative);
            let metadata = std::fs::symlink_metadata(&path)?;
            let matches = match entry.kind {
                SnapshotKind::Directory => metadata.is_dir(),
                SnapshotKind::File => metadata.is_file(),
                SnapshotKind::Symlink => metadata.file_type().is_symlink(),
            };
            if !matches {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if SnapshotMetadata::from_standard(&metadata)? != *recorded {
                return Err(io::ErrorKind::InvalidData.into());
            }
            match entry.kind {
                SnapshotKind::Directory => std::fs::remove_dir(&path)?,
                SnapshotKind::File | SnapshotKind::Symlink => std::fs::remove_file(&path)?,
            }
            if let Some(parent_relative) = entry.relative.parent() {
                if !parent_relative.as_os_str().is_empty() {
                    let parent_metadata = std::fs::symlink_metadata(root.join(parent_relative))?;
                    recorded_metadata.insert(
                        parent_relative.to_path_buf(),
                        SnapshotMetadata::from_standard(&parent_metadata)?,
                    );
                }
            }
        }
    }
    #[cfg(unix)]
    {
        let current_root =
            statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(io::Error::from)?;
        if current_root.st_dev != root_identity.st_dev
            || current_root.st_ino != root_identity.st_ino
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        unlinkat(&parent, name, AtFlags::REMOVEDIR).map_err(io::Error::from)
    }
    #[cfg(not(unix))]
    std::fs::remove_dir(root)
}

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
pub fn remove_staged_directory_without_checkout(
    path: &Path,
    provenance_name: Option<&str>,
    sidecar_name: &str,
    expected_identity: (u64, u64),
) -> io::Result<bool> {
    remove_staged_directory_without_checkout_bound_with(
        path,
        provenance_name,
        sidecar_name,
        Some(expected_identity),
        |directory, name| unlinkat(directory, name, AtFlags::empty()).map_err(io::Error::from),
        |parent, name| unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(io::Error::from),
    )
}

#[cfg(not(unix))]
pub fn remove_staged_directory_without_checkout(
    _path: &Path,
    _provenance_name: Option<&str>,
    _sidecar_name: &str,
) -> io::Result<bool> {
    Ok(false)
}

#[cfg(unix)]
pub fn remove_staged_directory_without_checkout_with(
    path: &Path,
    provenance_name: Option<&str>,
    sidecar_name: &str,
    remove_file: impl FnMut(&OwnedFd, &OsStr) -> io::Result<()>,
    remove_dir: impl FnMut(&OwnedFd, &OsStr) -> io::Result<()>,
) -> io::Result<bool> {
    remove_staged_directory_without_checkout_bound_with(
        path,
        provenance_name,
        sidecar_name,
        None,
        remove_file,
        remove_dir,
    )
}

#[cfg(unix)]
fn remove_staged_directory_without_checkout_bound_with(
    path: &Path,
    provenance_name: Option<&str>,
    sidecar_name: &str,
    expected_identity: Option<(u64, u64)>,
    mut remove_file: impl FnMut(&OwnedFd, &OsStr) -> io::Result<()>,
    mut remove_dir: impl FnMut(&OwnedFd, &OsStr) -> io::Result<()>,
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
        if !FileType::from_raw_mode(fstat(&token).map_err(io::Error::from)?.st_mode).is_file() {
            return Ok(false);
        }
        let mut provenance = Vec::new();
        std::fs::File::from(token)
            .take(staged_name.as_bytes().len() as u64 + 1)
            .read_to_end(&mut provenance)?;
        if provenance != staged_name.as_bytes() {
            return Ok(false);
        }
    }
    let entries = Dir::read_from(&directory).map_err(io::Error::from)?;
    for entry in entries {
        let entry = entry.map_err(io::Error::from)?;
        let name = entry.file_name();
        if name.to_bytes() == CURRENT_DIRECTORY_ENTRY || name.to_bytes() == PARENT_DIRECTORY_ENTRY {
            continue;
        }
        if !provenance_name.is_some_and(|provenance| name.to_bytes() == provenance.as_bytes())
            && name.to_bytes() != sidecar_name.as_bytes()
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
    }
    match remove_file(&directory, OsStr::new(sidecar_name)) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::IsADirectory | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(error),
    }
    if let Some(provenance_name) = provenance_name {
        match remove_file(&directory, OsStr::new(provenance_name)) {
            Ok(()) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::IsADirectory
                        | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(false);
            }
            Err(error) => return Err(error),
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
    let quarantine_path = tempfile::Builder::new()
        .prefix(STAGED_DELETE_QUARANTINE_PREFIX)
        .tempdir_in(parent_path)?
        .keep();
    let quarantine_name =
        quarantine_path.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
    let quarantine_directory = match openat(&parent, quarantine_name, flags, Mode::empty()) {
        Ok(directory) => directory,
        Err(error) => {
            unlinkat(&parent, quarantine_name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
            return Err(error.into());
        }
    };
    match renameat(&parent, staged_name, &quarantine_directory, staged_name) {
        Ok(()) => {}
        Err(Errno::NOENT | Errno::NOTDIR) => {
            unlinkat(&parent, quarantine_name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
            return Ok(false);
        }
        Err(error) => {
            unlinkat(&parent, quarantine_name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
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
        return restore_staged_directory(
            &parent,
            staged_name,
            &quarantine_directory,
            quarantine_name,
            &quarantine_path,
        );
    }
    match remove_dir(&quarantine_directory, staged_name) {
        Ok(()) => {
            unlinkat(&parent, quarantine_name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
            Ok(true)
        }
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::DirectoryNotEmpty
                    | io::ErrorKind::NotFound
                    | io::ErrorKind::NotADirectory
            ) =>
        {
            restore_staged_directory(
                &parent,
                staged_name,
                &quarantine_directory,
                quarantine_name,
                &quarantine_path,
            )
        }
        Err(error) => Err(io::Error::new(
            error.kind(),
            format!("{error}; {STAGED_DIRECTORY_CHANGED}: {}", quarantine_path.display()),
        )),
    }
}

#[cfg(unix)]
fn restore_staged_directory(
    parent: &OwnedFd,
    staged_name: &OsStr,
    quarantine_directory: &OwnedFd,
    quarantine_name: &OsStr,
    quarantine_path: &Path,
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
    match renameat(quarantine_directory, staged_name, parent, staged_name) {
        Ok(()) => {
            unlinkat(parent, quarantine_name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
            Ok(false)
        }
        Err(error) => Err(io::Error::other(format!(
            "{STAGED_DIRECTORY_CHANGED}: {}: {error}",
            quarantine_path.display()
        ))),
    }
}
