use crate::RepositoryLeaseFence;
use git_engine::{AgentWorktreeIdentity, inspect_agent_worktree};
use rustix::fs::{Mode, OFlags, open, openat};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const FILE_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::NONBLOCK).union(OFlags::CLOEXEC);
pub const MAX_ANCHORED_FILE_BYTES: u64 = 16 * 1024 * 1024;
const SINGLE_LINK: u64 = 1;
#[cfg(target_os = "linux")]
const MOUNTINFO_PATH: &str = "/proc/self/mountinfo";
#[cfg(target_os = "linux")]
const MOUNTPOINT_FIELD: usize = 4;
#[cfg(target_os = "linux")]
const OCTAL_DIGITS: usize = 3;
#[cfg(target_os = "linux")]
const OCTAL_RADIX: u8 = 8;

pub struct WorktreeShare {
    identity: AgentWorktreeIdentity,
    active_checkout: PathBuf,
    fence: RepositoryLeaseFence,
    directory: File,
    device: u64,
    inode: u64,
    owner: u32,
    directories: BTreeMap<PathBuf, (u64, u64)>,
}

pub struct AnchoredReader<'a> {
    share: &'a WorktreeShare,
}

pub struct AnchoredFile {
    pub bytes: Vec<u8>,
    pub mode: u32,
    pub modified: SystemTime,
}

impl WorktreeShare {
    pub fn prepare(
        identity: &AgentWorktreeIdentity,
        active_checkout: &Path,
        fence: RepositoryLeaseFence,
    ) -> Result<Self> {
        let directory = open_directory(&identity.canonical_path, MicroVmStage::Preflight)?;
        validate_owner(identity, active_checkout, MicroVmStage::Preflight)?;
        let metadata =
            directory.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Preflight))?;
        check_directory_identity(
            &identity.canonical_path,
            metadata.dev(),
            metadata.ino(),
            metadata.uid(),
            MicroVmStage::Preflight,
        )?;
        let directories = validate_contents(
            &directory,
            &identity.canonical_path,
            metadata.dev(),
            MicroVmStage::Preflight,
        )?;
        Ok(Self {
            identity: identity.clone(),
            active_checkout: active_checkout.to_path_buf(),
            fence,
            directory,
            device: metadata.dev(),
            inode: metadata.ino(),
            owner: metadata.uid(),
            directories,
        })
    }

    pub fn revalidate(&self) -> Result<()> {
        self.scan().map(|_| ())
    }

    pub fn revalidate_after_mount(&self) -> Result<()> {
        if self.scan()? != self.directories {
            return Err(unsafe_worktree(MicroVmStage::Mount));
        }
        Ok(())
    }

    fn scan(&self) -> Result<BTreeMap<PathBuf, (u64, u64)>> {
        let held = self.directory.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        if held.dev() != self.device || held.ino() != self.inode || held.uid() != self.owner {
            return Err(unsafe_worktree(MicroVmStage::Mount));
        }
        check_directory_identity(
            &self.identity.canonical_path,
            self.device,
            self.inode,
            self.owner,
            MicroVmStage::Mount,
        )?;
        validate_owner(&self.identity, &self.active_checkout, MicroVmStage::Mount)?;
        validate_contents(
            &self.directory,
            &self.identity.canonical_path,
            self.device,
            MicroVmStage::Mount,
        )
    }

    pub fn reader(&self) -> AnchoredReader<'_> {
        AnchoredReader { share: self }
    }

    pub fn fence(&self) -> RepositoryLeaseFence {
        self.fence
    }

    pub(crate) fn directory(&self) -> Result<&File> {
        self.revalidate()?;
        Ok(&self.directory)
    }
}

fn validate_contents(
    directory: &File,
    root: &Path,
    device: u64,
    stage: MicroVmStage,
) -> Result<BTreeMap<PathBuf, (u64, u64)>> {
    #[cfg(target_os = "linux")]
    validate_mounts(root, stage)?;
    let mut pending =
        vec![(directory.try_clone().map_err(|_| unsafe_worktree(stage))?, root.to_path_buf())];
    let mut directories = BTreeMap::new();
    while let Some((parent, path)) = pending.pop() {
        let before = parent.metadata().map_err(|_| unsafe_worktree(stage))?;
        let path_before = fs::symlink_metadata(&path).map_err(|_| unsafe_worktree(stage))?;
        if !before.is_dir()
            || before.dev() != device
            || path_before.dev() != before.dev()
            || path_before.ino() != before.ino()
        {
            return Err(unsafe_worktree(stage));
        }
        directories.insert(path.clone(), (before.dev(), before.ino()));
        for entry in fs::read_dir(&path).map_err(|_| unsafe_worktree(stage))? {
            let entry = entry.map_err(|_| unsafe_worktree(stage))?;
            let name = entry.file_name();
            let opened = File::from(
                openat(&parent, name.as_os_str(), FILE_FLAGS, Mode::empty())
                    .map_err(|_| unsafe_worktree(stage))?,
            );
            let metadata = opened.metadata().map_err(|_| unsafe_worktree(stage))?;
            if metadata.dev() != device {
                return Err(unsafe_worktree(stage));
            }
            if metadata.is_dir() {
                pending.push((opened, path.join(name)));
            } else if !metadata.is_file() || metadata.nlink() != SINGLE_LINK {
                return Err(unsafe_worktree(stage));
            }
        }
        let after = parent.metadata().map_err(|_| unsafe_worktree(stage))?;
        let path_after = fs::symlink_metadata(&path).map_err(|_| unsafe_worktree(stage))?;
        if before.dev() != after.dev()
            || before.ino() != after.ino()
            || path_after.dev() != after.dev()
            || path_after.ino() != after.ino()
        {
            return Err(unsafe_worktree(stage));
        }
    }
    Ok(directories)
}

#[cfg(target_os = "linux")]
fn validate_mounts(root: &Path, stage: MicroVmStage) -> Result<()> {
    let mountinfo = fs::read(MOUNTINFO_PATH).map_err(|_| unsafe_worktree(stage))?;
    let mut population = 0;
    for line in mountinfo.split(|byte| *byte == b'\n').filter(|line| !line.is_empty()) {
        population += 1;
        let mountpoint = line
            .split(|byte| *byte == b' ')
            .nth(MOUNTPOINT_FIELD)
            .ok_or_else(|| unsafe_worktree(stage))?;
        let path = decode_mountpoint(mountpoint, stage)?;
        if path.starts_with(root) {
            return Err(unsafe_worktree(stage));
        }
    }
    if population == 0 {
        return Err(unsafe_worktree(stage));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn decode_mountpoint(bytes: &[u8], stage: MicroVmStage) -> Result<PathBuf> {
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            let end = index + 1 + OCTAL_DIGITS;
            let digits = bytes.get(index + 1..end).ok_or_else(|| unsafe_worktree(stage))?;
            let mut value = 0_u8;
            for digit in digits {
                if !(b'0'..=b'7').contains(digit) {
                    return Err(unsafe_worktree(stage));
                }
                value = value
                    .checked_mul(OCTAL_RADIX)
                    .and_then(|value| value.checked_add(*digit - b'0'))
                    .ok_or_else(|| unsafe_worktree(stage))?;
            }
            decoded.push(value);
            index = end;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    Ok(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
}

impl AnchoredReader<'_> {
    pub fn read(&self, relative: &Path) -> Result<AnchoredFile> {
        let mut components = relative.components().peekable();
        if relative.is_absolute() || components.peek().is_none() {
            return Err(unsafe_worktree(MicroVmStage::Mount));
        }
        let mut parent = self
            .share
            .directory()?
            .try_clone()
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        while let Some(component) = components.next() {
            let Component::Normal(name) = component else {
                return Err(unsafe_worktree(MicroVmStage::Mount));
            };
            if components.peek().is_some() {
                parent = File::from(
                    openat(&parent, name, DIRECTORY_FLAGS, Mode::empty())
                        .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?,
                );
            } else {
                let mut file = File::from(
                    openat(&parent, name, FILE_FLAGS, Mode::empty())
                        .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?,
                );
                let metadata = file.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
                if !metadata.is_file() {
                    return Err(unsafe_worktree(MicroVmStage::Mount));
                }
                if metadata.len() > MAX_ANCHORED_FILE_BYTES {
                    return Err(unsafe_worktree(MicroVmStage::Mount));
                }
                let mut bytes = Vec::new();
                file.by_ref()
                    .take(MAX_ANCHORED_FILE_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
                if bytes.len() as u64 != metadata.len() {
                    return Err(unsafe_worktree(MicroVmStage::Mount));
                }
                let after = file.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
                if after.dev() != metadata.dev()
                    || after.ino() != metadata.ino()
                    || after.len() != metadata.len()
                    || after.mode() != metadata.mode()
                    || after.modified().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?
                        != metadata.modified().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?
                {
                    return Err(unsafe_worktree(MicroVmStage::Mount));
                }
                self.share.revalidate()?;
                return Ok(AnchoredFile {
                    bytes,
                    mode: metadata.mode(),
                    modified: metadata
                        .modified()
                        .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?,
                });
            }
        }
        Err(unsafe_worktree(MicroVmStage::Mount))
    }
}

fn validate_owner(
    identity: &AgentWorktreeIdentity,
    active_checkout: &Path,
    stage: MicroVmStage,
) -> Result<()> {
    let active = active_checkout.canonicalize().map_err(|_| unsafe_worktree(stage))?;
    let host = &identity.canonical_path;
    if active.starts_with(host) {
        return Err(unsafe_worktree(stage));
    }
    let repository = active.to_str().ok_or_else(|| unsafe_worktree(stage))?;
    let inspected =
        inspect_agent_worktree(repository, identity).map_err(|_| unsafe_worktree(stage))?;
    if !inspected.identity_matches {
        return Err(unsafe_worktree(stage));
    }
    Ok(())
}

fn open_directory(path: &Path, stage: MicroVmStage) -> Result<File> {
    if !path.is_absolute() {
        return Err(unsafe_worktree(stage));
    }
    let mut parent = File::from(
        open(Path::new("/"), DIRECTORY_FLAGS, Mode::empty()).map_err(|_| unsafe_worktree(stage))?,
    );
    let mut populated = false;
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                parent = File::from(
                    openat(&parent, name, DIRECTORY_FLAGS, Mode::empty())
                        .map_err(|_| unsafe_worktree(stage))?,
                );
                populated = true;
            }
            _ => return Err(unsafe_worktree(stage)),
        }
    }
    if !populated {
        return Err(unsafe_worktree(stage));
    }
    Ok(parent)
}

fn check_directory_identity(
    path: &Path,
    device: u64,
    inode: u64,
    owner: u32,
    stage: MicroVmStage,
) -> Result<()> {
    let current = open_directory(path, stage)?;
    let metadata = current.metadata().map_err(|_| unsafe_worktree(stage))?;
    if metadata.dev() != device || metadata.ino() != inode || metadata.uid() != owner {
        return Err(unsafe_worktree(stage));
    }
    Ok(())
}

fn unsafe_worktree(stage: MicroVmStage) -> Error {
    Error::MicroVmRefused { stage, reason: MicroVmRefusal::UnsafeWorktree }
}
