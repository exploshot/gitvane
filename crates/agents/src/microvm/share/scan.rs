use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat, openat, statat};
#[cfg(target_os = "linux")]
use rustix::fs::{StatxFlags, statx};
use rustix::io::Errno;
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const FILE_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::NONBLOCK).union(OFlags::CLOEXEC);
const SINGLE_LINK: u64 = 1;
const MAX_SCAN_ATTEMPTS: usize = 3;

enum ScanFailure {
    Changed,
    Refused(Error),
}

impl From<Error> for ScanFailure {
    fn from(error: Error) -> Self {
        Self::Refused(error)
    }
}

type ScanResult<T> = std::result::Result<T, ScanFailure>;

pub(crate) fn scan_held_tree(
    directory: &File,
    device: u64,
    stage: MicroVmStage,
) -> Result<BTreeMap<PathBuf, (u64, u64)>> {
    scan_with_interleaving(directory, device, stage, |_, _| {})
}

pub(super) fn scan_with_interleaving(
    directory: &File,
    device: u64,
    stage: MicroVmStage,
    mut after_stat: impl FnMut(&File, &OsStr),
) -> Result<BTreeMap<PathBuf, (u64, u64)>> {
    for _ in 0..MAX_SCAN_ATTEMPTS {
        match scan_once(directory, device, stage, &mut after_stat) {
            Ok(directories) => return Ok(directories),
            Err(ScanFailure::Changed) => {}
            Err(ScanFailure::Refused(error)) => return Err(error),
        }
    }
    Err(unsafe_worktree(stage))
}

fn scan_once(
    directory: &File,
    device: u64,
    stage: MicroVmStage,
    after_stat: &mut impl FnMut(&File, &OsStr),
) -> ScanResult<BTreeMap<PathBuf, (u64, u64)>> {
    #[cfg(target_os = "linux")]
    let root_mount = mount_id(directory, stage)?;
    let root = File::from(
        openat(directory, OsStr::new("."), DIRECTORY_FLAGS, Mode::empty())
            .map_err(|_| unsafe_worktree(stage))?,
    );
    let held = directory.metadata().map_err(|_| unsafe_worktree(stage))?;
    let opened = root.metadata().map_err(|_| unsafe_worktree(stage))?;
    if held.dev() != opened.dev() || held.ino() != opened.ino() {
        return Err(unsafe_worktree(stage).into());
    }
    let mut pending = vec![(root, PathBuf::new())];
    let mut directories = BTreeMap::new();
    while let Some((parent, path)) = pending.pop() {
        let before = parent.metadata().map_err(|_| unsafe_worktree(stage))?;
        if !before.is_dir() || before.dev() != device {
            return Err(unsafe_worktree(stage).into());
        }
        directories.insert(path.clone(), (before.dev(), before.ino()));
        let entries = Dir::read_from(&parent).map_err(|_| unsafe_worktree(stage))?;
        for entry in entries {
            let entry = entry.map_err(|_| unsafe_worktree(stage))?;
            let name = entry.file_name().to_bytes();
            if name == b"." || name == b".." {
                continue;
            }
            let name = OsStr::from_bytes(name);
            let stat = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|error| entry_failure(error, stage))?;
            after_stat(&parent, name);
            #[cfg(target_os = "linux")]
            if mount_id_at(&parent, name, AtFlags::SYMLINK_NOFOLLOW, stage)? != root_mount {
                return Err(unsafe_worktree(stage).into());
            }
            if stat.st_dev as u64 != device {
                return Err(unsafe_worktree(stage).into());
            }
            let flags = match FileType::from_raw_mode(stat.st_mode) {
                FileType::Directory => DIRECTORY_FLAGS,
                FileType::RegularFile if stat.st_nlink as u64 == SINGLE_LINK => FILE_FLAGS,
                FileType::RegularFile => return Err(ScanFailure::Changed),
                _ => return Err(unsafe_worktree(stage).into()),
            };
            let opened = File::from(
                openat(&parent, name, flags, Mode::empty())
                    .map_err(|error| entry_failure(error, stage))?,
            );
            let metadata = opened.metadata().map_err(|_| unsafe_worktree(stage))?;
            #[cfg(target_os = "linux")]
            if mount_id(&opened, stage)? != root_mount {
                return Err(unsafe_worktree(stage).into());
            }
            let current = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|error| entry_failure(error, stage))?;
            let file_type = FileType::from_raw_mode(stat.st_mode);
            if metadata.dev() != device
                || current.st_dev as u64 != device
                || FileType::from_raw_mode(current.st_mode) != file_type
                || FileType::from_raw_mode(metadata.mode() as _) != file_type
            {
                return Err(unsafe_worktree(stage).into());
            }
            if !same_identity(&stat, &metadata) || !same_identity(&current, &metadata) {
                return Err(ScanFailure::Changed);
            }
            if metadata.is_dir() {
                pending.push((opened, path.join(name)));
            } else if !metadata.is_file() || metadata.nlink() != SINGLE_LINK {
                return Err(unsafe_worktree(stage).into());
            }
        }
        let after = parent.metadata().map_err(|_| unsafe_worktree(stage))?;
        if before.dev() != after.dev() || before.ino() != after.ino() {
            return Err(unsafe_worktree(stage).into());
        }
    }
    Ok(directories)
}

#[cfg(target_os = "linux")]
fn mount_id(directory: &File, stage: MicroVmStage) -> ScanResult<u64> {
    mount_id_at(directory, OsStr::new(""), AtFlags::EMPTY_PATH, stage)
}

#[cfg(target_os = "linux")]
fn mount_id_at(
    directory: &File,
    name: &OsStr,
    flags: AtFlags,
    stage: MicroVmStage,
) -> ScanResult<u64> {
    let stat = statx(directory, name, flags, StatxFlags::MNT_ID)
        .map_err(|error| entry_failure(error, stage))?;
    if stat.stx_mask & StatxFlags::MNT_ID.bits() == 0 {
        return Err(unsafe_worktree(stage).into());
    }
    Ok(stat.stx_mnt_id)
}

fn entry_failure(error: Errno, stage: MicroVmStage) -> ScanFailure {
    match error {
        Errno::NOENT => ScanFailure::Changed,
        _ => ScanFailure::Refused(unsafe_worktree(stage)),
    }
}

fn same_identity(stat: &Stat, metadata: &Metadata) -> bool {
    i128::from(stat.st_dev) == i128::from(metadata.dev())
        && i128::from(stat.st_ino) == i128::from(metadata.ino())
        && i128::from(stat.st_nlink) == i128::from(metadata.nlink())
        && FileType::from_raw_mode(stat.st_mode) == FileType::from_raw_mode(metadata.mode() as _)
}

fn unsafe_worktree(stage: MicroVmStage) -> Error {
    Error::MicroVmRefused { stage, reason: MicroVmRefusal::UnsafeWorktree }
}
