use engine_git::MICROVM_WORKTREE_GIT_DIRECTORY;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat, openat, readlinkat, statat};
#[cfg(target_os = "linux")]
use rustix::fs::{StatxFlags, statx};
use rustix::io::Errno;
use shared_errors::{
    Error, HostFailureCause, HostFileType, HostMetadata, HostOperation, HostPredicate,
    MicroVmStage, Result,
};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const FILE_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::NONBLOCK).union(OFlags::CLOEXEC);
const SINGLE_LINK: u64 = 1;
const MAX_SCAN_ATTEMPTS: usize = 3;
const MAX_LINK_HOPS: usize = 40;
const RUN_GIT_ENTRIES: [&str; 2] = [".git", MICROVM_WORKTREE_GIT_DIRECTORY];

enum ScanFailure {
    Changed(Box<HostFailureCause>),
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
    let mut first_change = None;
    for _ in 0..MAX_SCAN_ATTEMPTS {
        match scan_once(directory, device, stage) {
            Ok(directories) => return Ok(directories),
            Err(ScanFailure::Changed(cause)) => {
                if first_change.is_none() {
                    first_change = Some(cause);
                }
            }
            Err(ScanFailure::Refused(error)) => return Err(error),
        }
    }
    let cause =
        first_change.ok_or_else(|| rejection(stage, Path::new(""), HostPredicate::SameIdentity))?;
    Err(Error::MicroVmHostRejected { cause })
}

fn scan_once(
    directory: &File,
    device: u64,
    stage: MicroVmStage,
) -> ScanResult<BTreeMap<PathBuf, (u64, u64)>> {
    let root_path = Path::new("");
    #[cfg(target_os = "linux")]
    let root_mount = mount_id(directory, root_path, stage)?;
    let root = File::from(
        openat(directory, OsStr::new("."), DIRECTORY_FLAGS, Mode::empty())
            .map_err(|error| entry_failure(error, stage, root_path, HostPredicate::Open))?,
    );
    let held = directory.metadata().map_err(|error| io_failure(error, stage, root_path))?;
    let opened = root.metadata().map_err(|error| io_failure(error, stage, root_path))?;
    if held.dev() != opened.dev() || held.ino() != opened.ino() {
        return Err(metadata_rejection(
            stage,
            root_path,
            HostPredicate::SameIdentity,
            metadata(&opened),
            metadata(&held),
        )
        .into());
    }
    let mut pending = vec![(root, PathBuf::new())];
    let mut directories = BTreeMap::new();
    while let Some((parent, path)) = pending.pop() {
        let before = parent.metadata().map_err(|error| io_failure(error, stage, &path))?;
        if !before.is_dir() || before.dev() != device {
            return Err(metadata_rejection(
                stage,
                &path,
                HostPredicate::SameDevice,
                metadata(&before),
                HostMetadata {
                    device: Some(device),
                    file_type: Some(HostFileType::Directory),
                    ..HostMetadata::default()
                },
            )
            .into());
        }
        directories.insert(path.clone(), (before.dev(), before.ino()));
        let entries = Dir::read_from(&parent)
            .map_err(|error| entry_failure(error, stage, &path, HostPredicate::ReadDirectory))?;
        for entry in entries {
            let entry = entry.map_err(|error| {
                entry_failure(error, stage, &path, HostPredicate::ReadDirectory)
            })?;
            let name = entry.file_name().to_bytes();
            if name == b"." || name == b".." {
                continue;
            }
            let name = OsStr::from_bytes(name);
            let entry_path = path.join(name);
            let stat = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|error| entry_failure(error, stage, &entry_path, HostPredicate::Stat))?;
            #[cfg(target_os = "linux")]
            check_mount(
                mount_id_at(&parent, name, AtFlags::SYMLINK_NOFOLLOW, &entry_path, stage)?,
                root_mount,
                stage,
                &entry_path,
            )?;
            if stat.st_dev as u64 != device {
                return Err(metadata_rejection(
                    stage,
                    &entry_path,
                    HostPredicate::SameDevice,
                    stat_metadata(&stat),
                    HostMetadata { device: Some(device), ..HostMetadata::default() },
                )
                .into());
            }
            let flags = match FileType::from_raw_mode(stat.st_mode) {
                FileType::Directory => DIRECTORY_FLAGS,
                FileType::RegularFile if stat.st_nlink as u64 == SINGLE_LINK => FILE_FLAGS,
                FileType::RegularFile => {
                    return Err(ScanFailure::Changed(Box::new(metadata_cause(
                        stage,
                        &entry_path,
                        HostPredicate::SingleLink,
                        stat_metadata(&stat),
                        HostMetadata {
                            links: Some(SINGLE_LINK),
                            file_type: Some(HostFileType::Regular),
                            ..HostMetadata::default()
                        },
                    ))));
                }
                FileType::Symlink => {
                    check_link(
                        directory,
                        &entry_path,
                        stat_metadata(&stat),
                        device,
                        #[cfg(target_os = "linux")]
                        root_mount,
                        stage,
                    )?;
                    continue;
                }
                _ => {
                    return Err(metadata_rejection(
                        stage,
                        &entry_path,
                        HostPredicate::SupportedType,
                        stat_metadata(&stat),
                        HostMetadata::default(),
                    )
                    .into());
                }
            };
            let opened =
                File::from(openat(&parent, name, flags, Mode::empty()).map_err(|error| {
                    entry_failure(error, stage, &entry_path, HostPredicate::Open)
                })?);
            let opened_metadata =
                opened.metadata().map_err(|error| io_failure(error, stage, &entry_path))?;
            #[cfg(target_os = "linux")]
            check_mount(mount_id(&opened, &entry_path, stage)?, root_mount, stage, &entry_path)?;
            let current = statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|error| entry_failure(error, stage, &entry_path, HostPredicate::Stat))?;
            let file_type = FileType::from_raw_mode(stat.st_mode);
            if opened_metadata.dev() != device
                || FileType::from_raw_mode(opened_metadata.mode() as _) != file_type
            {
                return Err(metadata_rejection(
                    stage,
                    &entry_path,
                    HostPredicate::SupportedType,
                    metadata(&opened_metadata),
                    stat_metadata(&stat),
                )
                .into());
            }
            if current.st_dev as u64 != device {
                return Err(metadata_rejection(
                    stage,
                    &entry_path,
                    HostPredicate::SupportedType,
                    stat_metadata(&current),
                    stat_metadata(&stat),
                )
                .into());
            }
            if !same_identity(&stat, &opened_metadata) {
                return Err(ScanFailure::Changed(Box::new(metadata_cause(
                    stage,
                    &entry_path,
                    HostPredicate::SameIdentity,
                    metadata(&opened_metadata),
                    stat_metadata(&stat),
                ))));
            }
            if !same_identity(&current, &opened_metadata) {
                return Err(ScanFailure::Changed(Box::new(metadata_cause(
                    stage,
                    &entry_path,
                    HostPredicate::SameIdentity,
                    stat_metadata(&current),
                    metadata(&opened_metadata),
                ))));
            }
            if opened_metadata.is_dir() {
                pending.push((opened, entry_path));
            } else if !opened_metadata.is_file() || opened_metadata.nlink() != SINGLE_LINK {
                return Err(metadata_rejection(
                    stage,
                    &entry_path,
                    HostPredicate::SingleLink,
                    metadata(&opened_metadata),
                    HostMetadata {
                        links: Some(SINGLE_LINK),
                        file_type: Some(HostFileType::Regular),
                        ..HostMetadata::default()
                    },
                )
                .into());
            }
        }
        let after = parent.metadata().map_err(|error| io_failure(error, stage, &path))?;
        if before.dev() != after.dev() || before.ino() != after.ino() {
            return Err(metadata_rejection(
                stage,
                &path,
                HostPredicate::SameIdentity,
                metadata(&after),
                metadata(&before),
            )
            .into());
        }
    }
    Ok(directories)
}

fn check_link(
    root: &File,
    path: &Path,
    link: HostMetadata,
    device: u64,
    #[cfg(target_os = "linux")] mount: u64,
    stage: MicroVmStage,
) -> ScanResult<()> {
    let refused = |predicate, error: Option<Errno>| {
        let mut cause = metadata_cause(stage, path, predicate, link, HostMetadata::default());
        cause.os_error = error.map(Errno::raw_os_error);
        ScanFailure::Refused(Error::MicroVmHostRejected { cause: Box::new(cause) })
    };
    let mut parents = vec![root.try_clone().map_err(|error| io_failure(error, stage, path))?];
    let mut missing = 0_usize;
    let mut hops = 0_usize;
    let mut pending = Vec::new();
    push_components(&mut pending, path.as_os_str().as_bytes());
    while let Some(name) = pending.pop() {
        match name.as_bytes() {
            b"" | b"." => continue,
            b".." if missing > 0 => {
                missing -= 1;
                continue;
            }
            b".." => {
                parents.pop();
                if parents.is_empty() {
                    return Err(refused(HostPredicate::SupportedType, None));
                }
                continue;
            }
            _ if missing > 0 => {
                missing += 1;
                continue;
            }
            _ => {}
        }
        if parents.len() == 1
            && RUN_GIT_ENTRIES.iter().any(|entry| name.eq_ignore_ascii_case(entry))
        {
            return Err(refused(HostPredicate::GitDataLink, None));
        }
        let parent = parents.last().ok_or_else(|| refused(HostPredicate::SupportedType, None))?;
        let stat = match statat(parent, name.as_os_str(), AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => {
                missing = 1;
                continue;
            }
            Err(error) => return Err(entry_failure(error, stage, path, HostPredicate::Stat)),
        };
        #[cfg(target_os = "linux")]
        check_mount(
            mount_id_at(parent, &name, AtFlags::SYMLINK_NOFOLLOW, path, stage)?,
            mount,
            stage,
            path,
        )?;
        if stat.st_dev as u64 != device {
            return Err(refused(HostPredicate::SameDevice, None));
        }
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory => {
                let opened = openat(parent, name.as_os_str(), DIRECTORY_FLAGS, Mode::empty())
                    .map_err(|error| entry_failure(error, stage, path, HostPredicate::Open))?;
                parents.push(File::from(opened));
            }
            FileType::Symlink => {
                hops += 1;
                if hops > MAX_LINK_HOPS {
                    return Err(refused(HostPredicate::SupportedType, Some(Errno::LOOP)));
                }
                let target = readlinkat(parent, name.as_os_str(), Vec::new())
                    .map_err(|error| entry_failure(error, stage, path, HostPredicate::Open))?;
                if target.to_bytes().starts_with(b"/") {
                    return Err(refused(HostPredicate::SupportedType, None));
                }
                push_components(&mut pending, target.to_bytes());
            }
            _ => missing = 1,
        }
    }
    Ok(())
}

fn push_components(pending: &mut Vec<OsString>, path: &[u8]) {
    pending.extend(
        path.split(|byte| *byte == b'/').rev().map(|name| OsStr::from_bytes(name).to_os_string()),
    );
}

#[cfg(target_os = "linux")]
fn check_mount(observed: u64, expected: u64, stage: MicroVmStage, path: &Path) -> ScanResult<()> {
    if observed != expected {
        return Err(metadata_rejection(
            stage,
            path,
            HostPredicate::SameMount,
            HostMetadata { mount: Some(observed), ..HostMetadata::default() },
            HostMetadata { mount: Some(expected), ..HostMetadata::default() },
        )
        .into());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn mount_id(directory: &File, path: &Path, stage: MicroVmStage) -> ScanResult<u64> {
    mount_id_at(directory, OsStr::new(""), AtFlags::EMPTY_PATH, path, stage)
}

#[cfg(target_os = "linux")]
fn mount_id_at(
    directory: &File,
    name: &OsStr,
    flags: AtFlags,
    path: &Path,
    stage: MicroVmStage,
) -> ScanResult<u64> {
    let stat = statx(directory, name, flags, StatxFlags::MNT_ID)
        .map_err(|error| entry_failure(error, stage, path, HostPredicate::Stat))?;
    if stat.stx_mask & StatxFlags::MNT_ID.bits() == 0 {
        return Err(rejection(stage, path, HostPredicate::SameMount).into());
    }
    Ok(stat.stx_mnt_id)
}

fn entry_failure(
    error: Errno,
    stage: MicroVmStage,
    path: &Path,
    predicate: HostPredicate,
) -> ScanFailure {
    let mut cause = cause(stage, path, predicate);
    cause.os_error = Some(error.raw_os_error());
    if matches!(error, Errno::NOENT | Errno::LOOP | Errno::NOTDIR) {
        ScanFailure::Changed(Box::new(cause))
    } else {
        ScanFailure::Refused(Error::MicroVmHostRejected { cause: Box::new(cause) })
    }
}

fn io_failure(error: std::io::Error, stage: MicroVmStage, path: &Path) -> Error {
    let mut cause = cause(stage, path, HostPredicate::Metadata);
    cause.os_error = error.raw_os_error();
    Error::MicroVmHostRejected { cause: Box::new(cause) }
}

fn same_identity(stat: &Stat, metadata: &Metadata) -> bool {
    i128::from(stat.st_dev) == i128::from(metadata.dev())
        && i128::from(stat.st_ino) == i128::from(metadata.ino())
        && i128::from(stat.st_nlink) == i128::from(metadata.nlink())
        && FileType::from_raw_mode(stat.st_mode) == FileType::from_raw_mode(metadata.mode() as _)
}

fn file_type(value: FileType) -> HostFileType {
    match value {
        FileType::Directory => HostFileType::Directory,
        FileType::RegularFile => HostFileType::Regular,
        FileType::Symlink => HostFileType::Symlink,
        _ => HostFileType::Other,
    }
}

pub(super) fn metadata(value: &Metadata) -> HostMetadata {
    HostMetadata {
        device: Some(value.dev()),
        inode: Some(value.ino()),
        owner: Some(value.uid()),
        file_type: Some(file_type(FileType::from_raw_mode(value.mode() as _))),
        links: Some(value.nlink()),
        mount: None,
    }
}

fn stat_metadata(value: &Stat) -> HostMetadata {
    #[cfg(target_os = "macos")]
    let device = value.st_dev as u64;
    #[cfg(not(target_os = "macos"))]
    let device = value.st_dev;
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    let links = value.st_nlink;
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    let links = u64::from(value.st_nlink);
    HostMetadata {
        device: Some(device),
        inode: Some(value.st_ino),
        owner: Some(value.st_uid),
        file_type: Some(file_type(FileType::from_raw_mode(value.st_mode))),
        links: Some(links),
        mount: None,
    }
}

fn cause(stage: MicroVmStage, path: &Path, predicate: HostPredicate) -> HostFailureCause {
    HostFailureCause::new(HostOperation::Scan, stage, predicate)
        .at_path(path.as_os_str().as_bytes())
}

fn metadata_cause(
    stage: MicroVmStage,
    path: &Path,
    predicate: HostPredicate,
    observed: HostMetadata,
    expected: HostMetadata,
) -> HostFailureCause {
    let mut cause = cause(stage, path, predicate);
    cause.observed = Some(observed);
    cause.expected = Some(expected);
    cause.expected_types = match expected.file_type {
        Some(file_type) => vec![file_type],
        None if predicate == HostPredicate::SupportedType => {
            vec![HostFileType::Directory, HostFileType::Regular]
        }
        None => Vec::new(),
    };
    cause
}

fn metadata_rejection(
    stage: MicroVmStage,
    path: &Path,
    predicate: HostPredicate,
    observed: HostMetadata,
    expected: HostMetadata,
) -> Error {
    Error::MicroVmHostRejected {
        cause: Box::new(metadata_cause(stage, path, predicate, observed, expected)),
    }
}

fn rejection(stage: MicroVmStage, path: &Path, predicate: HostPredicate) -> Error {
    Error::MicroVmHostRejected { cause: Box::new(cause(stage, path, predicate)) }
}
