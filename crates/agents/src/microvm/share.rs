use crate::RepositoryLeaseFence;
use git_engine::{AgentWorktreeIdentity, inspect_agent_worktree};
use rustix::fs::{Mode, OFlags, open, openat};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const FILE_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::NONBLOCK).union(OFlags::CLOEXEC);
pub const MAX_ANCHORED_FILE_BYTES: u64 = 16 * 1024 * 1024;

pub struct WorktreeShare {
    identity: AgentWorktreeIdentity,
    active_checkout: PathBuf,
    fence: RepositoryLeaseFence,
    directory: File,
    device: u64,
    inode: u64,
    owner: u32,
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
        Ok(Self {
            identity: identity.clone(),
            active_checkout: active_checkout.to_path_buf(),
            fence,
            directory,
            device: metadata.dev(),
            inode: metadata.ino(),
            owner: metadata.uid(),
        })
    }

    pub fn revalidate(&self) -> Result<()> {
        check_directory_identity(
            &self.identity.canonical_path,
            self.device,
            self.inode,
            self.owner,
            MicroVmStage::Mount,
        )?;
        validate_owner(&self.identity, &self.active_checkout, MicroVmStage::Mount)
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
    if host.starts_with(&active) || active.starts_with(host) {
        return Err(unsafe_worktree(stage));
    }
    let leased_root = host.parent().ok_or_else(|| unsafe_worktree(stage))?;
    let repository = active.to_str().ok_or_else(|| unsafe_worktree(stage))?;
    let inspected = inspect_agent_worktree(repository, leased_root, identity)
        .map_err(|_| unsafe_worktree(stage))?;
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
