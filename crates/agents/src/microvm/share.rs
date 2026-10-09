use crate::RepositoryLeaseFence;
use git_engine::{AgentWorktreeIdentity, inspect_agent_worktree};
use rustix::fs::{AtFlags, Mode, OFlags, open, openat, unlinkat};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use std::collections::BTreeMap;
#[cfg(target_os = "linux")]
use std::fs;
use std::fs::File;
use std::io::Read;
use std::io::Write;
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

mod scan;

use super::protocol::HOST_NONCE_BYTES;
use super::protocol::MountIdentity;
pub(crate) use scan::scan_held_tree;

const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const FILE_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::NONBLOCK).union(OFlags::CLOEXEC);
const CHALLENGE_FILE_PREFIX: &str = ".gitvane-share-";

pub struct ShareChallenge {
    directory: File,
    name: String,
    expected: String,
    removed: bool,
}

impl ShareChallenge {
    pub fn expected(&self) -> &str {
        &self.expected
    }

    pub fn remove(mut self) -> Result<()> {
        unlinkat(&self.directory, self.name.as_str(), AtFlags::empty())
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        self.removed = true;
        Ok(())
    }
}

impl Drop for ShareChallenge {
    fn drop(&mut self) {
        if !self.removed {
            let _ = unlinkat(&self.directory, self.name.as_str(), AtFlags::empty());
        }
    }
}
pub const MAX_ANCHORED_FILE_BYTES: u64 = 16 * 1024 * 1024;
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
            #[cfg(target_os = "linux")]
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
            #[cfg(target_os = "linux")]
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

    pub fn mount_identity(&self) -> Result<MountIdentity> {
        let metadata =
            self.directory.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        if metadata.dev() != self.device || metadata.ino() != self.inode {
            return Err(unsafe_worktree(MicroVmStage::Mount));
        }
        Ok(MountIdentity { device: metadata.dev(), inode: metadata.ino() })
    }

    pub fn challenge(&self, session_nonce: &[u8; HOST_NONCE_BYTES]) -> Result<ShareChallenge> {
        let mut contents = [0_u8; HOST_NONCE_BYTES];
        getrandom::fill(&mut contents).map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        let name = format!("{CHALLENGE_FILE_PREFIX}{}", hex_bytes(session_nonce));
        let directory =
            self.directory.try_clone().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        let file = openat(
            &directory,
            name.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )
        .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        let challenge =
            ShareChallenge { directory, name, expected: hex_bytes(&contents), removed: false };
        let mut file = File::from(file);
        file.write_all(&contents).map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        file.sync_all().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        Ok(challenge)
    }

    pub(crate) fn directory(&self) -> Result<&File> {
        self.revalidate()?;
        Ok(&self.directory)
    }
}

fn hex_bytes(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push(DIGITS[(byte >> 4) as usize] as char);
        hex.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    hex
}

fn validate_contents(
    directory: &File,
    #[cfg(target_os = "linux")] root: &Path,
    device: u64,
    stage: MicroVmStage,
) -> Result<BTreeMap<PathBuf, (u64, u64)>> {
    #[cfg(target_os = "linux")]
    validate_mounts(root, stage)?;
    scan_held_tree(directory, device, stage)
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
