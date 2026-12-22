use std::io;
#[cfg(unix)]
use std::io::Read;
use std::path::Path;
use std::thread;
use std::time::Duration;

#[cfg(unix)]
use rustix::fs::{
    AtFlags, Dir, FileType, Mode, OFlags, Stat, fchmod, fstat, mkdirat, open, openat, renameat,
    statat, unlinkat,
};
#[cfg(unix)]
use rustix::io::Errno;
#[cfg(unix)]
use std::ffi::OsStr;
#[cfg(unix)]
use std::os::fd::OwnedFd;
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;

pub const MAX_STAGED_DELETE_ATTEMPTS: usize = 64;
const STAGED_DELETE_RETRY_DELAY: Duration = Duration::from_millis(5);
#[cfg(unix)]
const CURRENT_DIRECTORY_ENTRY: &[u8] = b".";
#[cfg(unix)]
const PARENT_DIRECTORY_ENTRY: &[u8] = b"..";
pub const STAGED_DELETE_QUARANTINE_PREFIX: &str = "gitvane-staged-prune-";
pub const PENDING_QUARANTINE_IDENTITY: (u64, u64) = (0, 0);
#[cfg(unix)]
const QUARANTINE_NONCE_BYTES: usize = 16;
pub(crate) const FINDER_FILE: &str = ".DS_Store";
#[cfg(unix)]
const QUARANTINE_STAGE_TOKEN_FILE: &str = "stage-token";
pub const QUARANTINE_CLEANUP_PREFIX: &str = "gitvane-quarantine-cleanup-";
#[cfg(unix)]
const MOUNTED_VOLUME: &str = "another volume is mounted inside the worktree";
#[cfg(unix)]
const STAGED_DIRECTORY_CHANGED: &str = "staged directory changed during removal";
#[cfg(unix)]
pub(crate) const SNAPSHOT_ROOT_QUARANTINE_NAME: &str = "root";
#[cfg(unix)]
pub(crate) const MAX_STAGED_TREE_DEPTH: usize = 128;
#[cfg(unix)]
fn exceeds_staged_depth(relative: &Path) -> bool {
    relative.components().count() >= MAX_STAGED_TREE_DEPTH
}

pub(crate) fn path_at_staged_depth_cap(checkout: &Path) -> io::Result<Option<std::path::PathBuf>> {
    #[cfg(unix)]
    let device = std::os::unix::fs::MetadataExt::dev(&std::fs::symlink_metadata(checkout)?);
    let mut pending = vec![std::path::PathBuf::new()];
    while let Some(prefix) = pending.pop() {
        for entry in std::fs::read_dir(checkout.join(&prefix))? {
            let entry = entry?;
            let relative = prefix.join(entry.file_name());
            if exceeds_staged_depth(&relative) {
                return Ok(Some(checkout.join(relative)));
            }
            if entry.file_type()?.is_dir() {
                #[cfg(unix)]
                if std::os::unix::fs::MetadataExt::dev(&entry.metadata()?) != device {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("{MOUNTED_VOLUME}: {}", entry.path().display()),
                    ));
                }
                pending.push(relative);
            }
        }
    }
    Ok(None)
}

fn reserve_quarantine_path(parent: &Path) -> io::Result<std::path::PathBuf> {
    let mut nonce = [0u8; QUARANTINE_NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(|error| io::Error::other(error.to_string()))?;
    let suffix = nonce.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    Ok(parent.join(format!("{STAGED_DELETE_QUARANTINE_PREFIX}{suffix}")))
}

#[cfg(unix)]
fn create_reserved_quarantine(parent: &OwnedFd, name: &OsStr) -> io::Result<OwnedFd> {
    mkdirat(parent, name, Mode::RWXU).map_err(io::Error::from)?;
    let directory = openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    let created = fstat(&directory).map_err(io::Error::from)?;
    let bound = snapshot_stat(parent, name)?;
    if stat_identity(&created)? != stat_identity(&bound)? {
        return Err(io::ErrorKind::InvalidData.into());
    }
    std::fs::File::from(
        openat(parent, ".", OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
            .map_err(io::Error::from)?,
    )
    .sync_all()?;
    Ok(directory)
}

#[cfg(unix)]
#[derive(Clone, Copy)]
pub enum SnapshotRemovalPhase {
    Recorded,
    RootMoved,
}

#[cfg(unix)]
struct SnapshotBounds<'a> {
    parent: Option<(u64, u64)>,
    root: Option<(u64, u64)>,
    protected: Option<&'a str>,
}

#[derive(Clone)]
pub struct StagedQuarantineIdentity {
    pub staged: (u64, u64),
    pub quarantine: (u64, u64),
    pub stage_token: Option<(u64, u64)>,
    pub sidecar: Option<(u64, u64)>,
    pub holder: Option<StagedQuarantineHolder>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct StagedQuarantineHolder {
    pub path: std::path::PathBuf,
    pub identity: (u64, u64),
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub enum SnapshotKind {
    Directory,
    File,
    Symlink,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct SnapshotEntry {
    pub relative: std::path::PathBuf,
    pub kind: SnapshotKind,
    metadata: Option<SnapshotMetadata>,
    #[cfg(unix)]
    root_identity: Option<(u64, u64)>,
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
fn stat_identity(metadata: &Stat) -> io::Result<(u64, u64)> {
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

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct VerifiedCheckout {
    entries: Vec<SnapshotEntry>,
    discardable: std::collections::BTreeSet<std::path::PathBuf>,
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
    fn admit(&self, checkout: &Path, relative: &Path, metadata: &Stat) -> io::Result<()> {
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
    fn check_tree(&self, checkout: &Path) -> io::Result<()> {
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

#[cfg(unix)]
fn restore_owner_access(directory: &OwnedFd, metadata: &Stat) -> io::Result<()> {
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
pub fn remove_snapshot_directory(
    root: &Path,
    entries: &[SnapshotEntry],
    record_quarantine: impl FnMut(&Path, StagedQuarantineIdentity) -> io::Result<()>,
) -> io::Result<()> {
    remove_snapshot_directory_bound_with_record(
        root,
        entries,
        SnapshotBounds { parent: None, root: None, protected: None },
        |_| Ok(()),
        record_quarantine,
        |_, _| Ok(()),
    )
}

#[cfg(unix)]
pub fn remove_snapshot_directory_with(
    root: &Path,
    entries: &[SnapshotEntry],
    before_move: impl FnMut(&Path) -> io::Result<()>,
    record_quarantine: impl FnMut(&Path, StagedQuarantineIdentity) -> io::Result<()>,
) -> io::Result<()> {
    remove_snapshot_directory_bound_with_record(
        root,
        entries,
        SnapshotBounds { parent: None, root: None, protected: None },
        before_move,
        record_quarantine,
        |_, _| Ok(()),
    )
}

#[cfg(unix)]
pub fn remove_snapshot_directory_bound_all_recorded(
    root: &Path,
    entries: &[SnapshotEntry],
    expected_parent: (u64, u64),
    expected_root: (u64, u64),
    protected_entry: Option<&str>,
    record_quarantine: impl FnMut(&Path, StagedQuarantineIdentity) -> io::Result<()>,
) -> io::Result<()> {
    remove_snapshot_directory_bound_all_recorded_with(
        root,
        entries,
        expected_parent,
        expected_root,
        protected_entry,
        record_quarantine,
        |_, _| Ok(()),
    )
}

#[cfg(unix)]
pub fn remove_snapshot_directory_bound_all_recorded_with(
    root: &Path,
    entries: &[SnapshotEntry],
    expected_parent: (u64, u64),
    expected_root: (u64, u64),
    protected_entry: Option<&str>,
    record_quarantine: impl FnMut(&Path, StagedQuarantineIdentity) -> io::Result<()>,
    after_phase: impl FnMut(SnapshotRemovalPhase, &Path) -> io::Result<()>,
) -> io::Result<()> {
    remove_snapshot_directory_bound_with_record(
        root,
        entries,
        SnapshotBounds {
            parent: Some(expected_parent),
            root: Some(expected_root),
            protected: protected_entry,
        },
        |_| Ok(()),
        record_quarantine,
        after_phase,
    )
}

#[cfg(unix)]
fn remove_snapshot_directory_bound_with_record(
    root: &Path,
    entries: &[SnapshotEntry],
    bounds: SnapshotBounds<'_>,
    mut before_move: impl FnMut(&Path) -> io::Result<()>,
    mut record_quarantine: impl FnMut(&Path, StagedQuarantineIdentity) -> io::Result<()>,
    mut after_phase: impl FnMut(SnapshotRemovalPhase, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let SnapshotBounds { parent: expected_parent, root: expected_root, protected: protected_entry } =
        bounds;
    let parent = open(
        root.parent().ok_or(io::ErrorKind::InvalidInput)?,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    if let Some(expected) = expected_parent {
        let metadata = fstat(&parent).map_err(io::Error::from)?;
        if stat_identity(&metadata)? != expected {
            return Err(io::ErrorKind::InvalidData.into());
        }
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
    if let Some(expected) = expected_root
        && root_identity_value != expected
    {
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
    after_phase(SnapshotRemovalPhase::Recorded, &quarantine_path)?;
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
                before_move(&root.join(&entry.relative))?;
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
        let current_root = match statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(metadata) => metadata,
            Err(error) => {
                restore_protected_snapshot_entry(
                    &quarantine_directory,
                    &root_directory,
                    retained_name.as_deref(),
                    protected_entry,
                    &quarantine_path,
                )?;
                return Err(error.into());
            }
        };
        if current_root.st_dev != root_identity.st_dev
            || current_root.st_ino != root_identity.st_ino
        {
            restore_protected_snapshot_entry(
                &quarantine_directory,
                &root_directory,
                retained_name.as_deref(),
                protected_entry,
                &quarantine_path,
            )?;
            return Err(io::ErrorKind::InvalidData.into());
        }
        if let Err(error) =
            renameat(&parent, name, &quarantine_directory, SNAPSHOT_ROOT_QUARANTINE_NAME)
        {
            restore_protected_snapshot_entry(
                &quarantine_directory,
                &root_directory,
                retained_name.as_deref(),
                protected_entry,
                &quarantine_path,
            )?;
            return Err(error.into());
        }
        after_phase(
            SnapshotRemovalPhase::RootMoved,
            &quarantine_path.join(SNAPSHOT_ROOT_QUARANTINE_NAME),
        )?;
        let moved =
            match snapshot_stat(&quarantine_directory, OsStr::new(SNAPSHOT_ROOT_QUARANTINE_NAME)) {
                Ok(metadata) => metadata,
                Err(error) => {
                    restore_protected_snapshot_entry(
                        &quarantine_directory,
                        &root_directory,
                        retained_name.as_deref(),
                        protected_entry,
                        &quarantine_path,
                    )?;
                    return Err(error);
                }
            };
        if moved.st_dev != root_identity.st_dev || moved.st_ino != root_identity.st_ino {
            restore_protected_snapshot_entry(
                &quarantine_directory,
                &root_directory,
                retained_name.as_deref(),
                protected_entry,
                &quarantine_path,
            )?;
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
            restore_protected_snapshot_entry(
                &quarantine_directory,
                &root_directory,
                retained_name.as_deref(),
                protected_entry,
                &quarantine_path,
            )?;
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
        (Err(error), Ok(())) => Err(error),
        (Ok(()), Err(error)) => Err(error),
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
fn restore_snapshot_entry(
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

#[cfg(not(unix))]
pub fn remove_snapshot_directory(root: &Path, entries: &[SnapshotEntry]) -> io::Result<()> {
    let mut recorded_metadata = recorded_snapshot_metadata(entries)?;
    if recorded_metadata.len() != entries.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    for entry in entries {
        validate_snapshot_relative(&entry.relative)?;
        let recorded = recorded_metadata.get(&entry.relative).ok_or(io::ErrorKind::InvalidData)?;
        let metadata = std::fs::symlink_metadata(root.join(&entry.relative))?;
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
    }
    for entry in entries.iter().rev() {
        let path = root.join(&entry.relative);
        let metadata = std::fs::symlink_metadata(&path)?;
        if Some(&SnapshotMetadata::from_standard(&metadata)?)
            != recorded_metadata.get(&entry.relative)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        match entry.kind {
            SnapshotKind::Directory => std::fs::remove_dir(path)?,
            SnapshotKind::File | SnapshotKind::Symlink => std::fs::remove_file(path)?,
        }
        if let Some(parent) = entry.relative.parent()
            && !parent.as_os_str().is_empty()
        {
            let metadata = std::fs::symlink_metadata(root.join(parent))?;
            recorded_metadata
                .insert(parent.to_path_buf(), SnapshotMetadata::from_standard(&metadata)?);
        }
    }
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
pub fn remove_staged_directory_tree_no_follow(
    path: &Path,
    expected_identity: (u64, u64),
) -> io::Result<()> {
    remove_staged_directory_tree_no_follow_with(path, expected_identity, |_| Ok(()))
}

#[cfg(unix)]
pub fn remove_staged_directory_tree_no_follow_with(
    path: &Path,
    expected_identity: (u64, u64),
    mut before_entry: impl FnMut(&Path) -> io::Result<()>,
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
            before_entry(path)?;
            if let Some(building) = validate_guest_stage_precommit(&directory, path)? {
                remove_directory_entries_no_follow(&directory, path, 0, &mut before_entry)?;
                let building_name = OsStr::new(crate::agent_worktrees::GUEST_SETUP_MERGE_BUILDING);
                let building_path = path.join(building_name);
                before_entry(&building_path)?;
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
    before_entry: &mut impl FnMut(&Path) -> io::Result<()>,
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
            before_entry(&entry_path)?;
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
            remove_directory_entries_no_follow(&child, &entry_path, depth + 1, before_entry)?;
            before_entry(&entry_path)?;
            let bound = snapshot_stat(directory, name)
                .map_err(|error| guest_stage_error(&entry_path, error))?;
            if stat_identity(&bound)? != stat_identity(&metadata)? {
                return Err(guest_stage_error(&entry_path, io::ErrorKind::InvalidData.into()));
            }
            unlinkat(directory, name, AtFlags::REMOVEDIR)
                .map_err(|error| guest_stage_error(&entry_path, error.into()))?;
        } else if kind.is_file() {
            before_entry(&entry_path)?;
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
    remove_staged_directory_without_checkout_with_root_remove(
        path,
        provenance_name,
        sidecar_name,
        expected_identity,
        |parent, name| unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(io::Error::from),
    )
}

#[cfg(unix)]
pub fn remove_staged_directory_without_checkout_with_root_remove(
    path: &Path,
    provenance_name: Option<&str>,
    sidecar_name: &str,
    expected_identity: (u64, u64),
    remove_root: impl FnMut(&OwnedFd, &OsStr) -> io::Result<()>,
) -> io::Result<bool> {
    remove_staged_directory_direct_with(
        path,
        provenance_name,
        sidecar_name,
        Some(expected_identity),
        |directory, name| unlinkat(directory, name, AtFlags::empty()).map_err(io::Error::from),
        remove_root,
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
        |directory, name| unlinkat(directory, name, AtFlags::empty()).map_err(io::Error::from),
        |parent, name| unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(io::Error::from),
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
pub fn remove_staged_directory_without_checkout_with(
    path: &Path,
    provenance_name: Option<&str>,
    sidecar_name: &str,
    record_quarantine: impl FnMut(&Path, StagedQuarantineIdentity) -> io::Result<()>,
    remove_file: impl FnMut(&OwnedFd, &OsStr) -> io::Result<()>,
    remove_dir: impl FnMut(&OwnedFd, &OsStr) -> io::Result<()>,
) -> io::Result<bool> {
    remove_staged_directory_without_checkout_bound_with(
        path,
        provenance_name,
        sidecar_name,
        None,
        record_quarantine,
        remove_file,
        remove_dir,
    )
}

#[cfg(unix)]
fn remove_staged_directory_direct_with(
    path: &Path,
    provenance_name: Option<&str>,
    sidecar_name: &str,
    expected_identity: Option<(u64, u64)>,
    mut remove_file: impl FnMut(&OwnedFd, &OsStr) -> io::Result<()>,
    mut remove_dir: impl FnMut(&OwnedFd, &OsStr) -> io::Result<()>,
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
        remove_file(&directory, sidecar)?;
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
        remove_file(&directory, OsStr::new(provenance))?;
    }
    let current = match statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(current) => current,
        Err(Errno::NOENT | Errno::NOTDIR) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if stat_identity(&current)? != identity {
        return Ok(false);
    }
    match remove_dir(&parent, name) {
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
        if let Err(error) = remove_file(&quarantine_directory, sidecar) {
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
    match remove_dir(&quarantine_directory, staged_name) {
        Ok(()) => {
            if let Some(provenance_name) = provenance_name {
                remove_file(&quarantine_directory, OsStr::new(provenance_name))?;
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

#[cfg(unix)]
pub enum QuarantineReconciliation {
    Staged,
    Removed,
    Unrecovered,
}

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
fn snapshot_parent_if_present(root: &OwnedFd, relative: &Path) -> io::Result<Option<OwnedFd>> {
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

#[cfg(unix)]
pub fn reconcile_staged_directory_quarantine(
    staged: &Path,
    quarantine: &Path,
    expected: StagedQuarantineIdentity,
    provenance_name: &str,
    sidecar_name: &str,
    record_holder: impl FnOnce(StagedQuarantineHolder) -> io::Result<()>,
) -> io::Result<QuarantineReconciliation> {
    reconcile_staged_directory_quarantine_with(
        staged,
        quarantine,
        expected,
        provenance_name,
        sidecar_name,
        record_holder,
        |_, _| Ok(()),
    )
}

#[cfg(unix)]
pub fn reconcile_staged_directory_quarantine_with(
    staged: &Path,
    quarantine: &Path,
    expected: StagedQuarantineIdentity,
    provenance_name: &str,
    sidecar_name: &str,
    record_holder: impl FnOnce(StagedQuarantineHolder) -> io::Result<()>,
    before_remove: impl FnOnce(&OwnedFd, &OsStr) -> io::Result<()>,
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
        before_remove,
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
fn directory_is_empty(directory: &OwnedFd) -> io::Result<bool> {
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
fn token_only_quarantine(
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
fn remove_empty_quarantine(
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
        |_, _| Ok(()),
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
    before_remove: impl FnOnce(&OwnedFd, &OsStr) -> io::Result<()>,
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
        before_remove(&holder, quarantine_name)?;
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
