use crate::RepositoryLeaseFence;
use git_engine::{
    AgentWorktreeIdentity, discard_unstarted_microvm_worktree_gitdir, inspect_agent_worktree,
    stage_microvm_worktree_gitdir,
};
use rustix::fs::{
    AtFlags, FileType, Mode, OFlags, RawMode, fchmod, open, openat, statat, unlinkat,
};
#[cfg(target_os = "linux")]
use rustix::fs::{CWD, linkat};
#[cfg(target_os = "macos")]
use rustix::fs::{CloneFlags, fclonefileat};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use std::collections::BTreeMap;
#[cfg(target_os = "linux")]
use std::fs;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

mod scan;

use super::protocol::{HOST_NONCE_BYTES, MountIdentity};
pub(crate) use scan::scan_held_tree;

const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const FILE_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::NONBLOCK).union(OFlags::CLOEXEC);
const CHALLENGE_FILE_PREFIX: &str = ".gitvane-share-";
const MOUNT_NONCE_FILE: &str = ".gitvane-mount-nonce";
const MOUNT_NONCE_MODE: RawMode = 0o600;
const STAGED_READ_BUFFER_BYTES: usize = 64 * 1024;
const STAGED_FILE_PREFIX: &str = ".gitvane-staged-";

struct StagedFile {
    name: String,
    device: u64,
    inode: u64,
}

pub struct ShareChallenge {
    directory: File,
    name: String,
    expected: String,
}

impl ShareChallenge {
    pub fn expected(&self) -> &str {
        &self.expected
    }

    pub fn remove(&mut self) -> Result<()> {
        unlinkat(&self.directory, self.name.as_str(), AtFlags::empty())
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        Ok(())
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
    mount_nonce: Option<[u8; HOST_NONCE_BYTES]>,
    staged_files: Vec<StagedFile>,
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
        let mut share = Self {
            identity: identity.clone(),
            active_checkout: active_checkout.to_path_buf(),
            fence,
            directory,
            device: metadata.dev(),
            inode: metadata.ino(),
            owner: metadata.uid(),
            directories,
            mount_nonce: None,
            staged_files: Vec::new(),
        };
        if let Err(error) = share.create_mount_nonce() {
            return Err(match share.clear_mount_identity() {
                Ok(()) => error,
                Err(cleanup) => error.with_cleanup(cleanup),
            });
        }
        if let Err(error) = stage_microvm_worktree_gitdir(&identity.canonical_path) {
            return Err(match share.clear_mount_identity() {
                Ok(()) => error,
                Err(cleanup) => error.with_cleanup(cleanup),
            });
        }
        share.directories = match share.scan() {
            Ok(directories) => directories,
            Err(error) => {
                return Err(match share.discard_unstarted() {
                    Ok(()) => error,
                    Err(cleanup) => error.with_cleanup(cleanup),
                });
            }
        };
        Ok(share)
    }

    pub fn discard_unstarted(&mut self) -> Result<()> {
        let staged = self
            .directory
            .metadata()
            .map_err(|_| unsafe_worktree(MicroVmStage::Reconcile))
            .and_then(|metadata| {
                check_directory_identity(
                    &self.identity.canonical_path,
                    metadata.dev(),
                    metadata.ino(),
                    metadata.uid(),
                    MicroVmStage::Reconcile,
                )
            })
            .and_then(|()| {
                validate_owner(&self.identity, &self.active_checkout, MicroVmStage::Reconcile)
            })
            .and_then(|()| {
                discard_unstarted_microvm_worktree_gitdir(&self.identity.canonical_path)
            });
        let cleanup = self.release();
        match (staged, cleanup) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
            (Err(error), Err(cleanup)) => Err(error.with_cleanup(cleanup)),
        }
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

    pub fn has_staged_file(&self, name: &str) -> bool {
        self.staged_files.iter().any(|staged| staged.name == name)
    }

    // see NGG-68
    pub fn mount_identity(&self) -> Result<MountIdentity> {
        let nonce =
            self.mount_nonce.as_ref().ok_or_else(|| unsafe_worktree(MicroVmStage::Mount))?;
        let mounted = self.reader().read(Path::new(MOUNT_NONCE_FILE))?;
        if mounted.bytes.len() != nonce.len()
            || mounted.bytes.iter().zip(nonce).fold(0_u8, |difference, (a, b)| difference | (a ^ b))
                != 0
        {
            return Err(unsafe_worktree(MicroVmStage::Mount));
        }
        Ok(MountIdentity { sha256: format!("{:x}", Sha256::digest(nonce)) })
    }

    pub fn stage_file(
        &mut self,
        name: &str,
        mode: RawMode,
        expected_digest: &str,
        expected_bytes: usize,
        write: impl FnOnce(&mut File) -> std::io::Result<()>,
    ) -> Result<()> {
        let mut components = Path::new(name).components();
        if !matches!(components.next(), Some(Component::Normal(_)))
            || components.next().is_some()
            || name.as_bytes().contains(&b'/')
            || name.as_bytes().contains(&0)
        {
            return Err(unsafe_worktree(MicroVmStage::Mount));
        }
        self.revalidate()?;
        match statat(&self.directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => return Err(unsafe_worktree(MicroVmStage::Mount)),
            Err(rustix::io::Errno::NOENT) => {}
            Err(_) => return Err(unsafe_worktree(MicroVmStage::Mount)),
        }
        let mut nonce = [0_u8; HOST_NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        let temporary = format!("{STAGED_FILE_PREFIX}{}", hex_bytes(&nonce));
        let staged_start = self.staged_files.len();
        let mut file = File::from(
            openat(
                &self.directory,
                temporary.as_str(),
                OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(MOUNT_NONCE_MODE),
            )
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?,
        );
        let metadata = file.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        self.staged_files.push(StagedFile {
            name: temporary.clone(),
            device: metadata.dev(),
            inode: metadata.ino(),
        });
        let written = write(&mut file)
            .and_then(|()| file.sync_all())
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))
            .and_then(|()| {
                fchmod(&file, Mode::from_raw_mode(mode))
                    .map_err(|_| unsafe_worktree(MicroVmStage::Mount))
            })
            .and_then(|()| file.sync_all().map_err(|_| unsafe_worktree(MicroVmStage::Mount)))
            .and_then(|()| {
                let (digest, bytes) = Self::file_digest(&mut file)?;
                if digest != expected_digest || bytes != expected_bytes {
                    return Err(unsafe_worktree(MicroVmStage::Mount));
                }
                Ok(())
            })
            .and_then(|()| self.publish_verified_file(&mut file, name, mode));
        if let Err(error) = written {
            return Err(match self.remove_staged_files_since(staged_start) {
                Ok(()) => error,
                Err(cleanup) => error.with_cleanup(cleanup),
            });
        }
        let published = (|| {
            let mut file = File::from(
                openat(&self.directory, name, FILE_FLAGS, Mode::empty())
                    .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?,
            );
            let metadata = file.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
            if let Some(staged) = self.staged_files.iter().find(|staged| staged.name == name) {
                if staged.device != metadata.dev() || staged.inode != metadata.ino() {
                    return Err(unsafe_worktree(MicroVmStage::Mount));
                }
            } else {
                self.staged_files.push(StagedFile {
                    name: name.to_owned(),
                    device: metadata.dev(),
                    inode: metadata.ino(),
                });
            }
            let (digest, bytes) = Self::file_digest(&mut file)?;
            if digest != expected_digest || bytes != expected_bytes {
                return Err(unsafe_worktree(MicroVmStage::Mount));
            }
            Ok(())
        })();
        if let Err(error) = published {
            return Err(match self.remove_staged_files_since(staged_start) {
                Ok(()) => error,
                Err(cleanup) => error.with_cleanup(cleanup),
            });
        }
        let temporary_file = self
            .staged_files
            .iter()
            .find(|staged| staged.name == temporary)
            .ok_or_else(|| unsafe_worktree(MicroVmStage::Mount))?;
        if let Err(error) = Self::remove_staged_file(&self.directory, temporary_file) {
            return Err(match self.remove_staged_files_since(staged_start) {
                Ok(()) => error,
                Err(cleanup) => error.with_cleanup(cleanup),
            });
        }
        self.staged_files.retain(|staged| staged.name != temporary);
        if let Err(error) =
            self.directory.sync_all().map_err(|_| unsafe_worktree(MicroVmStage::Mount))
        {
            return Err(match self.remove_staged_files_since(staged_start) {
                Ok(()) => error,
                Err(cleanup) => error.with_cleanup(cleanup),
            });
        }
        Ok(())
    }

    fn publish_verified_file(&mut self, file: &mut File, name: &str, mode: RawMode) -> Result<()> {
        #[cfg(target_os = "linux")]
        {
            let _ = mode;
            let source = format!("/proc/self/fd/{}", file.as_raw_fd());
            linkat(CWD, source.as_str(), &self.directory, name, AtFlags::SYMLINK_FOLLOW)
                .map_err(|_| unsafe_worktree(MicroVmStage::Mount))
        }
        #[cfg(target_os = "macos")]
        {
            match fclonefileat(&*file, &self.directory, name, CloneFlags::empty()) {
                Ok(()) => Ok(()),
                Err(
                    rustix::io::Errno::NOTSUP
                    | rustix::io::Errno::OPNOTSUPP
                    | rustix::io::Errno::NOSYS,
                ) => {
                    let mut published = File::from(
                        openat(
                            &self.directory,
                            name,
                            OFlags::WRONLY
                                | OFlags::CREATE
                                | OFlags::EXCL
                                | OFlags::NOFOLLOW
                                | OFlags::CLOEXEC,
                            Mode::from_raw_mode(MOUNT_NONCE_MODE),
                        )
                        .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?,
                    );
                    let metadata =
                        published.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
                    self.staged_files.push(StagedFile {
                        name: name.to_owned(),
                        device: metadata.dev(),
                        inode: metadata.ino(),
                    });
                    file.seek(SeekFrom::Start(0))
                        .and_then(|_| std::io::copy(file, &mut published))
                        .and_then(|_| published.sync_all())
                        .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
                    fchmod(&published, Mode::from_raw_mode(mode))
                        .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
                    published.sync_all().map_err(|_| unsafe_worktree(MicroVmStage::Mount))
                }
                Err(_) => Err(unsafe_worktree(MicroVmStage::Mount)),
            }
        }
    }

    pub fn staged_file_digest(&self, name: &str) -> Result<(String, usize)> {
        self.revalidate()?;
        let staged = self
            .staged_files
            .iter()
            .find(|staged| staged.name == name)
            .ok_or_else(|| unsafe_worktree(MicroVmStage::Mount))?;
        let mut file = File::from(
            openat(&self.directory, name, FILE_FLAGS, Mode::empty())
                .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?,
        );
        let metadata = file.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        if metadata.dev() != staged.device || metadata.ino() != staged.inode {
            return Err(unsafe_worktree(MicroVmStage::Mount));
        }
        Self::file_digest(&mut file)
    }

    fn file_digest(file: &mut File) -> Result<(String, usize)> {
        if !file.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?.is_file() {
            return Err(unsafe_worktree(MicroVmStage::Mount));
        }
        file.seek(SeekFrom::Start(0)).map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        let mut digest = Sha256::new();
        let mut buffer = vec![0_u8; STAGED_READ_BUFFER_BYTES];
        let mut bytes = 0_usize;
        loop {
            let read = file.read(&mut buffer).map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
            bytes = bytes.saturating_add(read);
        }
        Ok((format!("{:x}", digest.finalize()), bytes))
    }

    pub fn remove_staged_files(&mut self) -> Result<()> {
        self.remove_staged_files_since(0)
    }

    pub fn release(&mut self) -> Result<()> {
        let nonce = self.clear_mount_identity();
        let staged = self.remove_staged_files();
        match (nonce, staged) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
            (Err(error), Err(cleanup)) => Err(error.with_cleanup(cleanup)),
        }
    }

    fn remove_staged_files_since(&mut self, first: usize) -> Result<()> {
        let names = self.staged_files.split_off(first);
        let mut failure: Option<Error> = None;
        let mut remaining = Vec::new();
        for staged in names {
            if let Err(error) = Self::remove_staged_file(&self.directory, &staged) {
                remaining.push(staged);
                failure = Some(match failure.take() {
                    Some(first) => first.with_cleanup(error),
                    None => error,
                });
            }
        }
        self.staged_files.extend(remaining);
        failure.map_or(Ok(()), Err)
    }

    fn remove_staged_file(directory: &File, staged: &StagedFile) -> Result<()> {
        let file = match openat(directory, staged.name.as_str(), FILE_FLAGS, Mode::empty()) {
            Ok(file) => File::from(file),
            Err(rustix::io::Errno::NOENT) => return Ok(()),
            _ => return Err(unsafe_worktree(MicroVmStage::Mount)),
        };
        let metadata = file.metadata().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        if !metadata.is_file() || metadata.dev() != staged.device || metadata.ino() != staged.inode
        {
            return Err(unsafe_worktree(MicroVmStage::Mount));
        }
        match unlinkat(directory, staged.name.as_str(), AtFlags::empty()) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => Ok(()),
            Err(_) => Err(unsafe_worktree(MicroVmStage::Mount)),
        }
    }

    pub fn clear_mount_identity(&mut self) -> Result<()> {
        if self.mount_nonce.is_some() {
            unlinkat(&self.directory, MOUNT_NONCE_FILE, AtFlags::empty())
                .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
            self.mount_nonce = None;
        }
        Ok(())
    }

    fn create_mount_nonce(&mut self) -> Result<()> {
        self.remove_stale_mount_nonce()?;
        let mut nonce = [0_u8; HOST_NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        let mut file = File::from(
            openat(
                &self.directory,
                MOUNT_NONCE_FILE,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(MOUNT_NONCE_MODE),
            )
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?,
        );
        self.mount_nonce = Some(nonce);
        fchmod(&file, Mode::from_raw_mode(MOUNT_NONCE_MODE))
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        file.write_all(&nonce).map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        file.sync_all().map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        Ok(())
    }

    fn remove_stale_mount_nonce(&self) -> Result<()> {
        let existing = match statat(&self.directory, MOUNT_NONCE_FILE, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(existing) => existing,
            Err(rustix::io::Errno::NOENT) => return Ok(()),
            Err(_) => return Err(unsafe_worktree(MicroVmStage::Mount)),
        };
        if FileType::from_raw_mode(existing.st_mode) != FileType::RegularFile {
            return Err(unsafe_worktree(MicroVmStage::Mount));
        }
        unlinkat(&self.directory, MOUNT_NONCE_FILE, AtFlags::empty())
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        Ok(())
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
            Mode::from_raw_mode(MOUNT_NONCE_MODE),
        )
        .map_err(|_| unsafe_worktree(MicroVmStage::Mount))?;
        let mut challenge = ShareChallenge { directory, name, expected: hex_bytes(&contents) };
        let mut file = File::from(file);
        let written = file
            .write_all(&contents)
            .and_then(|()| file.sync_all())
            .map_err(|_| unsafe_worktree(MicroVmStage::Mount));
        if let Err(error) = written {
            challenge.remove()?;
            return Err(error);
        }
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

impl Drop for WorktreeShare {
    fn drop(&mut self) {
        let _ = self.release();
    }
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
                Read::by_ref(&mut file)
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
