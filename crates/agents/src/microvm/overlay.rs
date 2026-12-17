#[cfg(target_os = "macos")]
use std::ffi::CStr;
use std::fs::{File, Metadata};
use std::io::{Read, Seek, SeekFrom, Write};
#[cfg(target_os = "macos")]
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rustix::fs::{
    AtFlags, Dir, Mode, OFlags, fchmod, fstatvfs, linkat, mkdirat, open, openat, unlinkat,
};
#[cfg(not(target_os = "macos"))]
use rustix::fs::{FallocateFlags, fallocate};
use shared_errors::{
    AgentRunError, Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result, TeardownResidue,
    microvm::ResidueKind,
};
use store::guest_layer_cache::{GUEST_DISK_FILE_MODE, guest_disk_is_read_only};
use store::{AgentEnvironmentCache, SelectedAgentEnvironmentSnapshot};

const MAX_BASE_IMAGE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const HASH_BUFFER_BYTES: usize = 64 * 1024;
const STAT_BLOCK_BYTES: u64 = 512;
const DIRECTORY_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o600;
const UNTRUSTED_MODE_BITS: u32 = 0o077;
const SESSION_MARKER: &str = "gitvane-microvm-scratch-v2";
const MARKER_NAME: &str = ".owner";
const SCRATCH_NAME: &str = "scratch.raw";
pub const HOST_FAILURE_DIAGNOSTIC_NAME: &str = "host-rejection.json";
pub const MAX_HOST_FAILURE_DIAGNOSTIC_BYTES: usize = 64 * 1024;
pub const STAGED_SCRATCH_DIRECTORY_NAME: &str = ".vz-scratch-stage";
pub const STAGED_SCRATCH_FILE_NAME: &str = "scratch-disk";
pub const STAGED_SCRATCH_LINK_COUNT: u64 = 2;
const EXT4_SUPERBLOCK_OFFSET: u64 = 1024;
const EXT4_SUPERBLOCK_BYTES: usize = 1024;
const EXT4_BLOCK_COUNT_OFFSET: usize = 4;
const EXT4_FREE_COUNT_OFFSET: usize = 12;
const EXT4_BLOCK_SHIFT_OFFSET: usize = 24;
const EXT4_MAGIC_OFFSET: usize = 56;
const EXT4_MAGIC: [u8; 2] = [0x53, 0xef];
const EXT4_MAX_BLOCK_SHIFT: u32 = 6;
const EXT4_BASE_BLOCK_BYTES: u64 = 1024;

#[derive(Clone)]
pub struct ScratchRoot {
    path: PathBuf,
    directory: Arc<File>,
}

impl ScratchRoot {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub fn device(&self) -> Result<u64> {
        Ok(self.directory.metadata().map_err(|_| failed(MicroVmStage::Preflight))?.dev())
    }

    #[cfg(target_os = "macos")]
    pub fn mounted_device(&self) -> Result<String> {
        let mut stats = std::mem::MaybeUninit::<libc::statfs>::uninit();
        if unsafe { libc::fstatfs(self.directory.as_raw_fd(), stats.as_mut_ptr()) } != 0 {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree));
        }
        let stats = unsafe { stats.assume_init() };
        let bytes = stats.f_mntfromname.map(|byte| byte as u8);
        let device = CStr::from_bytes_until_nul(&bytes)
            .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
        device
            .to_str()
            .map(str::to_owned)
            .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))
    }

    pub fn new(path: PathBuf) -> Result<Self> {
        let directory = open_directory(&path, MicroVmStage::Preflight)?;
        let metadata = directory.metadata().map_err(|_| failed(MicroVmStage::Preflight))?;
        if metadata.uid() != rustix::process::geteuid().as_raw()
            || metadata.mode() & UNTRUSTED_MODE_BITS != 0
        {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree));
        }
        Ok(Self { path, directory: Arc::new(directory) })
    }
}

#[derive(Clone)]
pub struct BaseImage {
    path: PathBuf,
    expected_sha256: [u8; 32],
}

impl BaseImage {
    pub fn new(path: PathBuf, expected_sha256: [u8; 32]) -> Self {
        Self { path, expected_sha256 }
    }
}

// see NGG-4220: headroom is bounded process-wide, not per filesystem
static OUTSTANDING_UNRESERVED_BYTES: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScratchReservation {
    Reserved,
    Unreserved { headroom: u64 },
}

pub struct ScratchAllocation {
    unreserved_bytes: u64,
}

impl ScratchAllocation {
    pub(crate) fn reserved() -> Self {
        Self { unreserved_bytes: 0 }
    }

    fn release(&mut self) {
        let bytes = std::mem::take(&mut self.unreserved_bytes);
        let _ = OUTSTANDING_UNRESERVED_BYTES.fetch_update(
            Ordering::SeqCst,
            Ordering::SeqCst,
            |outstanding| Some(outstanding.saturating_sub(bytes)),
        );
    }
}

impl Drop for ScratchAllocation {
    fn drop(&mut self) {
        self.release();
    }
}

pub fn admitted_unreserved_total(outstanding: u64, requested: u64, headroom: u64) -> Option<u64> {
    outstanding.checked_add(requested).filter(|total| *total <= headroom)
}

fn account_unreserved(bytes: u64, headroom: u64, stage: MicroVmStage) -> Result<ScratchAllocation> {
    OUTSTANDING_UNRESERVED_BYTES
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |outstanding| {
            admitted_unreserved_total(outstanding, bytes, headroom)
        })
        .map_err(|_| refused(stage, MicroVmRefusal::DiskLimit))?;
    Ok(ScratchAllocation { unreserved_bytes: bytes })
}

#[derive(Clone, Copy)]
pub struct ScratchQuota(u64);

impl ScratchQuota {
    pub fn new(bytes: u64) -> Result<Self> {
        if bytes == 0 || bytes > super::backend::MAX_GUEST_DISK_BYTES {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::DiskLimit));
        }
        Ok(Self(bytes))
    }

    pub fn bytes(self) -> u64 {
        self.0
    }
}

pub struct BlockDevice {
    file: Arc<File>,
    read_only: bool,
}

pub struct StagedScratch {
    path: PathBuf,
    parent: File,
    directory: File,
}

impl StagedScratch {
    pub fn create(source_path: &Path, source: &File) -> Result<Self> {
        let parent_path = source_path.parent().ok_or_else(|| failed(MicroVmStage::Mount))?;
        let parent = File::open(parent_path).map_err(|_| failed(MicroVmStage::Mount))?;
        mkdirat(&parent, STAGED_SCRATCH_DIRECTORY_NAME, Mode::from_raw_mode(DIRECTORY_MODE as _))
            .map_err(|_| failed(MicroVmStage::Mount))?;
        let directory = File::from(
            openat(
                &parent,
                STAGED_SCRATCH_DIRECTORY_NAME,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| {
                let _ = unlinkat(&parent, STAGED_SCRATCH_DIRECTORY_NAME, AtFlags::REMOVEDIR);
                failed(MicroVmStage::Mount)
            })?,
        );
        let source_name = source_path.file_name().ok_or_else(|| failed(MicroVmStage::Mount))?;
        let current_parent = File::open(parent_path).map_err(|_| failed(MicroVmStage::Mount))?;
        if !same_file(&parent, &current_parent) {
            return Err(failed(MicroVmStage::Mount));
        }
        let staged =
            Self { path: parent_path.join(STAGED_SCRATCH_DIRECTORY_NAME), parent, directory };
        linkat(
            &staged.parent,
            source_name,
            &staged.directory,
            STAGED_SCRATCH_FILE_NAME,
            AtFlags::empty(),
        )
        .map_err(|_| failed(MicroVmStage::Mount))?;
        let source_metadata = source.metadata().map_err(|_| failed(MicroVmStage::Mount))?;
        let linked = File::from(
            openat(
                &staged.directory,
                STAGED_SCRATCH_FILE_NAME,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
                Mode::empty(),
            )
            .map_err(|_| failed(MicroVmStage::Mount))?,
        );
        let target_metadata = linked.metadata().map_err(|_| failed(MicroVmStage::Mount))?;
        if !target_metadata.is_file()
            || source_metadata.dev() != target_metadata.dev()
            || source_metadata.ino() != target_metadata.ino()
            || target_metadata.nlink() != STAGED_SCRATCH_LINK_COUNT
        {
            return Err(failed(MicroVmStage::Mount));
        }
        Ok(staged)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn release(&self) -> Result<()> {
        unlinkat(&self.directory, STAGED_SCRATCH_FILE_NAME, AtFlags::empty())
            .map_err(|_| failed(MicroVmStage::Mount))?;
        Ok(())
    }
}

impl Drop for StagedScratch {
    fn drop(&mut self) {
        let _ = unlinkat(&self.directory, STAGED_SCRATCH_FILE_NAME, AtFlags::empty());
        let _ = unlinkat(&self.parent, STAGED_SCRATCH_DIRECTORY_NAME, AtFlags::REMOVEDIR);
    }
}

impl BlockDevice {
    pub fn read_only(&self) -> bool {
        self.read_only
    }

    pub fn file(&self) -> &File {
        &self.file
    }
}

#[derive(Clone)]
pub struct ScratchLayer {
    session: MicroVmSessionId,
    root: ScratchRoot,
    directory: Arc<File>,
    base: Arc<File>,
    scratch: Arc<File>,
    allocation: Arc<Mutex<ScratchAllocation>>,
    creation_metadata: Metadata,
}

impl ScratchLayer {
    pub fn session_id(&self) -> &MicroVmSessionId {
        &self.session
    }

    pub fn scratch_path(&self) -> PathBuf {
        Self::planned_path(&self.root, &self.session)
    }

    pub fn write_host_failure_diagnostic(&self, bytes: &[u8]) -> Result<()> {
        if bytes.len() > MAX_HOST_FAILURE_DIAGNOSTIC_BYTES {
            return Err(diagnostic_write_error(None));
        }
        if !directory_matches(&self.root, &self.session, &self.directory) {
            return Err(diagnostic_write_error(None));
        }
        let fd = openat(
            self.directory.as_ref(),
            HOST_FAILURE_DIAGNOSTIC_NAME,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(FILE_MODE as _),
        )
        .map_err(|error| diagnostic_write_error(Some(error.raw_os_error())))?;
        let mut file = File::from(fd);
        file.write_all(bytes).map_err(|error| diagnostic_write_error(error.raw_os_error()))?;
        file.sync_all().map_err(|error| diagnostic_write_error(error.raw_os_error()))?;
        Ok(())
    }

    pub fn planned_path(root: &ScratchRoot, session: &MicroVmSessionId) -> PathBuf {
        root.path.join(session.as_str()).join(SCRATCH_NAME)
    }

    pub fn create(
        session: &MicroVmSessionId,
        root: &ScratchRoot,
        base: &BaseImage,
        quota: ScratchQuota,
    ) -> Result<Self> {
        if !root_is_current(root) {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree));
        }
        let base_file = Arc::new(verify_base(base, root, session)?);
        let space =
            fstatvfs(root.directory.as_ref()).map_err(|_| failed(MicroVmStage::Preflight))?;
        let available = space
            .f_bavail
            .checked_mul(space.f_frsize)
            .ok_or_else(|| refused(MicroVmStage::Preflight, MicroVmRefusal::DiskLimit))?;
        if quota.0 > available {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::DiskLimit));
        }
        mkdirat(
            root.directory.as_ref(),
            session.as_str(),
            Mode::from_raw_mode(DIRECTORY_MODE as _),
        )
        .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
        match initialize(root.directory.as_ref(), session, quota) {
            Ok((directory, scratch, allocation, creation_metadata)) => Ok(Self {
                session: session.clone(),
                root: root.clone(),
                directory: Arc::new(directory),
                base: base_file,
                scratch: Arc::new(scratch),
                allocation: Arc::new(Mutex::new(allocation)),
                creation_metadata,
            }),
            Err(error) => {
                let residue = discard_directory(root, session, None)?;
                if !residue.is_empty() {
                    return Err(Error::MicroVmTeardown { session_id: session.clone(), residue });
                }
                Err(error)
            }
        }
    }

    pub fn base_device(&self) -> BlockDevice {
        BlockDevice { file: self.base.clone(), read_only: true }
    }

    pub fn scratch_device(&self) -> BlockDevice {
        BlockDevice { file: self.scratch.clone(), read_only: false }
    }

    pub(crate) fn is_fresh_blank(&self, file: &File) -> Result<bool> {
        let current = file.metadata().map_err(|_| failed(MicroVmStage::Boot))?;
        let original = &self.creation_metadata;
        Ok(current.dev() == original.dev()
            && current.ino() == original.ino()
            && current.len() == original.len()
            && current.mode() == original.mode()
            && current.uid() == original.uid()
            && current.nlink() == original.nlink()
            && current.blocks() == original.blocks()
            && current.mtime() == original.mtime()
            && current.mtime_nsec() == original.mtime_nsec()
            && current.ctime() == original.ctime()
            && current.ctime_nsec() == original.ctime_nsec())
    }

    pub fn restore_environment(
        &self,
        cache: &AgentEnvironmentCache,
        selected: &SelectedAgentEnvironmentSnapshot,
    ) -> Result<Option<File>> {
        let unavailable =
            || Error::AgentRun { reason: AgentRunError::EnvironmentRestoreUnavailable };
        let mut destination = self.scratch.try_clone().map_err(|_| unavailable())?;
        let Some(source) = cache
            .restore_selected_into_with_source(selected, &mut destination)
            .map_err(|_| unavailable())?
        else {
            return Ok(None);
        };
        let mut magic = [0_u8; EXT4_MAGIC.len()];
        let count = self
            .scratch
            .read_at(&mut magic, EXT4_SUPERBLOCK_OFFSET + EXT4_MAGIC_OFFSET as u64)
            .map_err(|_| unavailable())?;
        if count != magic.len() || magic != EXT4_MAGIC {
            return Err(unavailable());
        }
        Ok(Some(source))
    }

    pub fn reset_environment(&self) -> Result<()> {
        let bytes = self.scratch.metadata().map_err(|_| failed(MicroVmStage::Boot))?.len();
        let mut slot = self.allocation.lock().map_err(|_| failed(MicroVmStage::Boot))?;
        slot.release();
        self.scratch.set_len(0).map_err(|_| failed(MicroVmStage::Boot))?;
        *slot = allocate_scratch(&self.scratch, bytes, MicroVmStage::Boot)?;
        Ok(())
    }

    pub fn publish_environment(&self, cache: &AgentEnvironmentCache, key: &str) -> Result<()> {
        let length = self.scratch.metadata().map_err(|_| failed(MicroVmStage::Stream))?.len();
        let mut snapshot = cache.stage_image()?;
        let mut offset = 0;
        let mut buffer = [0_u8; HASH_BUFFER_BYTES];
        while offset < length {
            let remaining = (length - offset).min(buffer.len() as u64) as usize;
            let count = self
                .scratch
                .read_at(&mut buffer[..remaining], offset)
                .map_err(|_| failed(MicroVmStage::Stream))?;
            if count == 0 {
                return Err(failed(MicroVmStage::Stream));
            }
            snapshot.write_all(&buffer[..count]).map_err(|_| failed(MicroVmStage::Stream))?;
            offset += count as u64;
        }
        snapshot.as_file().sync_all().map_err(|_| failed(MicroVmStage::Stream))?;
        cache.publish(key, snapshot.path())
    }

    pub fn used_bytes(&self) -> Result<u64> {
        used_bytes_file(&self.scratch)
    }

    pub fn discard(self) -> Result<Vec<TeardownResidue>> {
        let released = self
            .allocation
            .lock()
            .map(|mut slot| slot.release())
            .map_err(|_| failed(MicroVmStage::Reconcile));
        let residue = discard_directory(&self.root, &self.session, Some(self.directory.as_ref()));
        released?;
        residue
    }

    pub fn reclaim_orphans(
        root: &ScratchRoot,
        live: &[MicroVmSessionId],
    ) -> Result<Vec<TeardownResidue>> {
        let mut residue = Vec::new();
        let entries =
            Dir::read_from(root.directory.as_ref()).map_err(|_| failed(MicroVmStage::Reconcile))?;
        for entry in entries {
            let entry = entry.map_err(|_| failed(MicroVmStage::Reconcile))?;
            let name = entry.file_name().to_bytes();
            if name == b"." || name == b".." {
                continue;
            }
            let path = root.path.join(std::ffi::OsStr::from_bytes(name));
            let Ok(name) = std::str::from_utf8(name) else {
                residue.push(overlay_residue(&path));
                continue;
            };
            let Ok(session) = MicroVmSessionId::try_from(name.to_owned()) else {
                residue.push(overlay_residue(&path));
                continue;
            };
            if live.contains(&session) {
                continue;
            }
            residue.extend(discard_directory(root, &session, None)?);
        }
        Ok(residue)
    }

    pub fn reclaim_recorded(
        session: &MicroVmSessionId,
        recorded_path: &Path,
    ) -> Result<Vec<TeardownResidue>> {
        let parent = recorded_path
            .parent()
            .ok_or_else(|| refused(MicroVmStage::Reconcile, MicroVmRefusal::UnsafeWorktree))?;
        let root_path = parent
            .parent()
            .ok_or_else(|| refused(MicroVmStage::Reconcile, MicroVmRefusal::UnsafeWorktree))?;
        if !root_path.is_absolute()
            || root_path
                .components()
                .any(|component| !matches!(component, Component::RootDir | Component::Normal(_)))
            || recorded_path != root_path.join(session.as_str()).join(SCRATCH_NAME)
        {
            return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::UnsafeWorktree));
        }
        match std::fs::symlink_metadata(root_path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(failed(MicroVmStage::Reconcile)),
            Ok(_) => {}
        }
        let root = ScratchRoot::new(root_path.to_path_buf())?;
        discard_directory(&root, session, None)
    }

    pub fn recorded_used_bytes(session: &MicroVmSessionId, recorded_path: &Path) -> Result<u64> {
        let parent = recorded_path
            .parent()
            .ok_or_else(|| refused(MicroVmStage::Reconcile, MicroVmRefusal::UnsafeWorktree))?;
        let root_path = parent
            .parent()
            .ok_or_else(|| refused(MicroVmStage::Reconcile, MicroVmRefusal::UnsafeWorktree))?;
        let root = ScratchRoot::new(root_path.to_path_buf())?;
        if recorded_path != Self::planned_path(&root, session) {
            return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::UnsafeWorktree));
        }
        let directory = File::from(
            openat(
                root.directory.as_ref(),
                session.as_str(),
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| failed(MicroVmStage::Reconcile))?,
        );
        if !owned_directory(&directory, session) || !directory_matches(&root, session, &directory) {
            return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::UnsafeWorktree));
        }
        let scratch = File::from(
            openat(
                &directory,
                SCRATCH_NAME,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
                Mode::empty(),
            )
            .map_err(|_| failed(MicroVmStage::Reconcile))?,
        );
        let metadata = scratch.metadata().map_err(|_| failed(MicroVmStage::Reconcile))?;
        if !metadata.is_file()
            || metadata.nlink() != 1
            || metadata.uid() != rustix::process::geteuid().as_raw()
        {
            return Err(refused(MicroVmStage::Reconcile, MicroVmRefusal::UnsafeWorktree));
        }
        used_bytes_file(&scratch)
    }
}

fn used_bytes_file(file: &File) -> Result<u64> {
    let mut superblock = [0_u8; EXT4_SUPERBLOCK_BYTES];
    file.read_exact_at(&mut superblock, EXT4_SUPERBLOCK_OFFSET)
        .map_err(|_| failed(MicroVmStage::Stop))?;
    let capacity = file.metadata().map_err(|_| failed(MicroVmStage::Stop))?.len();
    if superblock.iter().all(|byte| *byte == 0) {
        let mut buffer = [0_u8; HASH_BUFFER_BYTES];
        let mut offset = 0;
        while offset < capacity {
            let remaining = (capacity - offset).min(buffer.len() as u64) as usize;
            let count = file
                .read_at(&mut buffer[..remaining], offset)
                .map_err(|_| failed(MicroVmStage::Stop))?;
            if count == 0 || buffer[..count].iter().any(|byte| *byte != 0) {
                return Err(failed(MicroVmStage::Stop));
            }
            offset += count as u64;
        }
        return Ok(0);
    }
    ext4_used_bytes(&superblock, capacity)
}

fn ext4_used_bytes(superblock: &[u8; EXT4_SUPERBLOCK_BYTES], capacity: u64) -> Result<u64> {
    if superblock[EXT4_MAGIC_OFFSET..EXT4_MAGIC_OFFSET + EXT4_MAGIC.len()] != EXT4_MAGIC {
        return Err(failed(MicroVmStage::Stop));
    }
    let blocks = u32::from_le_bytes(
        superblock[EXT4_BLOCK_COUNT_OFFSET..EXT4_BLOCK_COUNT_OFFSET + 4]
            .try_into()
            .map_err(|_| failed(MicroVmStage::Stop))?,
    ) as u64;
    let free = u32::from_le_bytes(
        superblock[EXT4_FREE_COUNT_OFFSET..EXT4_FREE_COUNT_OFFSET + 4]
            .try_into()
            .map_err(|_| failed(MicroVmStage::Stop))?,
    ) as u64;
    let shift = u32::from_le_bytes(
        superblock[EXT4_BLOCK_SHIFT_OFFSET..EXT4_BLOCK_SHIFT_OFFSET + 4]
            .try_into()
            .map_err(|_| failed(MicroVmStage::Stop))?,
    );
    if shift > EXT4_MAX_BLOCK_SHIFT {
        return Err(failed(MicroVmStage::Stop));
    }
    let block_bytes =
        EXT4_BASE_BLOCK_BYTES.checked_shl(shift).ok_or_else(|| failed(MicroVmStage::Stop))?;
    let total = blocks.checked_mul(block_bytes).ok_or_else(|| failed(MicroVmStage::Stop))?;
    if blocks == 0 || free > blocks || total > capacity {
        return Err(failed(MicroVmStage::Stop));
    }
    (blocks - free).checked_mul(block_bytes).ok_or_else(|| failed(MicroVmStage::Stop))
}

fn initialize(
    root: &File,
    session: &MicroVmSessionId,
    quota: ScratchQuota,
) -> Result<(File, File, ScratchAllocation, Metadata)> {
    let directory = File::from(
        openat(
            root,
            session.as_str(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| failed(MicroVmStage::Preflight))?,
    );
    fchmod(&directory, Mode::from_raw_mode(DIRECTORY_MODE as _))
        .map_err(|_| failed(MicroVmStage::Preflight))?;
    let identity = directory.metadata().map_err(|_| failed(MicroVmStage::Preflight))?;
    let mut marker = File::from(
        openat(
            &directory,
            MARKER_NAME,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(FILE_MODE as _),
        )
        .map_err(|_| failed(MicroVmStage::Preflight))?,
    );
    fchmod(&marker, Mode::from_raw_mode(FILE_MODE as _))
        .map_err(|_| failed(MicroVmStage::Preflight))?;
    marker
        .write_all(marker_contents(session, &identity).as_bytes())
        .map_err(|_| failed(MicroVmStage::Preflight))?;
    marker.sync_all().map_err(|_| failed(MicroVmStage::Preflight))?;
    let scratch = File::from(
        openat(
            &directory,
            SCRATCH_NAME,
            OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(FILE_MODE as _),
        )
        .map_err(|_| failed(MicroVmStage::Preflight))?,
    );
    fchmod(&scratch, Mode::from_raw_mode(FILE_MODE as _))
        .map_err(|_| failed(MicroVmStage::Preflight))?;
    let allocation = allocate_scratch(&scratch, quota.0, MicroVmStage::Preflight)?;
    directory.sync_all().map_err(|_| failed(MicroVmStage::Preflight))?;
    let creation_metadata = scratch.metadata().map_err(|_| failed(MicroVmStage::Preflight))?;
    Ok((directory, scratch, allocation, creation_metadata))
}

pub(crate) fn allocate_scratch(
    file: &File,
    bytes: u64,
    stage: MicroVmStage,
) -> Result<ScratchAllocation> {
    allocate_scratch_with(file, bytes, stage, reserve_scratch)
}

fn allocate_scratch_with(
    file: &File,
    bytes: u64,
    stage: MicroVmStage,
    reserve: impl FnOnce(&File, u64, MicroVmStage) -> Result<()>,
) -> Result<ScratchAllocation> {
    match materialize_scratch(file, bytes, stage, reserve)? {
        ScratchReservation::Reserved => Ok(ScratchAllocation::reserved()),
        ScratchReservation::Unreserved { headroom } => account_unreserved(bytes, headroom, stage),
    }
}

pub(crate) fn materialize_scratch_unaccounted(
    file: &File,
    bytes: u64,
    stage: MicroVmStage,
) -> Result<()> {
    materialize_scratch(file, bytes, stage, reserve_scratch).map(drop)
}

fn materialize_scratch(
    file: &File,
    bytes: u64,
    stage: MicroVmStage,
    reserve: impl FnOnce(&File, u64, MicroVmStage) -> Result<()>,
) -> Result<ScratchReservation> {
    let insufficient = || refused(stage, MicroVmRefusal::DiskLimit);
    let original = file.metadata().map_err(|_| insufficient())?;
    if !original.is_file()
        || original.len() != 0
        || bytes == 0
        || bytes > super::backend::MAX_GUEST_DISK_BYTES
    {
        return Err(insufficient());
    }
    reserve(file, bytes, stage)?;
    ensure_scratch_allocation(file, bytes, stage)
}

#[cfg(feature = "test-support")]
pub fn allocate_scratch_with_reservation_for_test(
    file: &File,
    bytes: u64,
    stage: MicroVmStage,
    reserve: impl FnOnce(&File, u64, MicroVmStage) -> Result<()>,
) -> Result<ScratchAllocation> {
    allocate_scratch_with(file, bytes, stage, reserve)
}

fn reserve_scratch(file: &File, bytes: u64, stage: MicroVmStage) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let length =
            libc::off_t::try_from(bytes).map_err(|_| refused(stage, MicroVmRefusal::DiskLimit))?;
        let mut allocation: libc::fstore_t = unsafe { std::mem::zeroed() };
        allocation.fst_flags = libc::F_ALLOCATEALL;
        allocation.fst_posmode = libc::F_PEOFPOSMODE;
        allocation.fst_length = length;
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PREALLOCATE, &mut allocation) } != 0 {
            return Err(refused(stage, MicroVmRefusal::DiskLimit));
        }
        file.set_len(bytes).map_err(|_| refused(stage, MicroVmRefusal::DiskLimit))?;
    }
    #[cfg(not(target_os = "macos"))]
    match fallocate(file, FallocateFlags::empty(), 0, bytes) {
        Ok(()) => {}
        Err(rustix::io::Errno::OPNOTSUPP) => {
            file.set_len(bytes).map_err(|_| refused(stage, MicroVmRefusal::DiskLimit))?;
        }
        Err(_) => return Err(refused(stage, MicroVmRefusal::DiskLimit)),
    }
    Ok(())
}

fn scratch_allocation_complete(file: &File, bytes: u64, stage: MicroVmStage) -> Result<bool> {
    let metadata = file.metadata().map_err(|_| refused(stage, MicroVmRefusal::DiskLimit))?;
    if metadata.len() != bytes {
        return Err(refused(stage, MicroVmRefusal::DiskLimit));
    }
    let allocated = metadata
        .blocks()
        .checked_mul(STAT_BLOCK_BYTES)
        .ok_or_else(|| refused(stage, MicroVmRefusal::DiskLimit))?;
    Ok(allocated >= bytes)
}

fn filesystem_headroom(file: &File, bytes: u64, stage: MicroVmStage) -> Result<Option<u64>> {
    let space = fstatvfs(file).map_err(|_| refused(stage, MicroVmRefusal::DiskLimit))?;
    let available = space
        .f_bavail
        .checked_mul(space.f_frsize)
        .ok_or_else(|| refused(stage, MicroVmRefusal::DiskLimit))?;
    Ok((available >= bytes).then_some(available))
}

fn ensure_scratch_allocation(
    file: &File,
    bytes: u64,
    stage: MicroVmStage,
) -> Result<ScratchReservation> {
    file.sync_all().map_err(|_| refused(stage, MicroVmRefusal::DiskLimit))?;
    if scratch_allocation_complete(file, bytes, stage)? {
        return Ok(ScratchReservation::Reserved);
    }
    let mut buffer = [0_u8; HASH_BUFFER_BYTES];
    let mut offset = 0;
    while offset < bytes {
        let count = (bytes - offset).min(buffer.len() as u64) as usize;
        file.read_exact_at(&mut buffer[..count], offset)
            .map_err(|_| refused(stage, MicroVmRefusal::DiskLimit))?;
        file.write_all_at(&buffer[..count], offset)
            .map_err(|_| refused(stage, MicroVmRefusal::DiskLimit))?;
        offset += count as u64;
    }
    file.sync_all().map_err(|_| refused(stage, MicroVmRefusal::DiskLimit))?;
    if scratch_allocation_complete(file, bytes, stage)? {
        return Ok(ScratchReservation::Reserved);
    }
    filesystem_headroom(file, bytes, stage)?
        .map(|headroom| ScratchReservation::Unreserved { headroom })
        .ok_or_else(|| refused(stage, MicroVmRefusal::DiskLimit))
}

#[cfg(feature = "test-support")]
pub fn ensure_scratch_allocation_for_test(
    file: &File,
    bytes: u64,
    stage: MicroVmStage,
) -> Result<ScratchReservation> {
    ensure_scratch_allocation(file, bytes, stage)
}

fn discard_directory(
    root: &ScratchRoot,
    session: &MicroVmSessionId,
    expected: Option<&File>,
) -> Result<Vec<TeardownResidue>> {
    let path = root.path.join(session.as_str());
    let directory = match openat(
        root.directory.as_ref(),
        session.as_str(),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(rustix::io::Errno::NOENT) => {
            if let Some(expected) = expected {
                let metadata = expected.metadata().map_err(|_| failed(MicroVmStage::Stop))?;
                if metadata.nlink() != 0 {
                    return Ok(vec![overlay_residue(&path)]);
                }
            }
            return Ok(Vec::new());
        }
        Err(_) => return Ok(vec![overlay_residue(&path)]),
    };
    if let Some(expected) = expected
        && !same_file(&directory, expected)
    {
        return Ok(vec![overlay_residue(&path)]);
    }
    if !owned_directory(&directory, session) {
        return Ok(vec![overlay_residue(&path)]);
    }
    if !directory_matches(root, session, &directory) {
        return Ok(vec![overlay_residue(&path)]);
    }
    if !discard_staged_scratch(&directory) {
        return Ok(vec![overlay_residue(&path.join(STAGED_SCRATCH_DIRECTORY_NAME))]);
    }
    let Ok(entries) = Dir::read_from(&directory) else {
        return Ok(vec![overlay_residue(&path)]);
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return Ok(vec![overlay_residue(&path)]);
        };
        let name = entry.file_name().to_bytes();
        if name != b"."
            && name != b".."
            && name != SCRATCH_NAME.as_bytes()
            && name != MARKER_NAME.as_bytes()
            && name != HOST_FAILURE_DIAGNOSTIC_NAME.as_bytes()
        {
            return Ok(vec![overlay_residue(&path)]);
        }
    }
    if !directory_matches(root, session, &directory) {
        return Ok(vec![overlay_residue(&path)]);
    }
    let mut residue = Vec::new();
    match safe_file(&directory, SCRATCH_NAME) {
        None => {}
        Some(false) => residue.push(overlay_residue(&path.join(SCRATCH_NAME))),
        Some(true) => match unlinkat(&directory, SCRATCH_NAME, AtFlags::empty()) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => {}
            Err(_) => residue.push(overlay_residue(&path.join(SCRATCH_NAME))),
        },
    }
    if !residue.is_empty() || !directory_matches(root, session, &directory) {
        residue.push(overlay_residue(&path));
        return Ok(residue);
    }
    match safe_file(&directory, HOST_FAILURE_DIAGNOSTIC_NAME) {
        Some(true) => return Ok(residue),
        Some(false) => {
            residue.push(overlay_residue(&path.join(HOST_FAILURE_DIAGNOSTIC_NAME)));
            return Ok(residue);
        }
        None => {}
    }
    match safe_file(&directory, MARKER_NAME) {
        None => {}
        Some(false) => residue.push(overlay_residue(&path.join(MARKER_NAME))),
        Some(true) => match unlinkat(&directory, MARKER_NAME, AtFlags::empty()) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => {}
            Err(_) => residue.push(overlay_residue(&path.join(MARKER_NAME))),
        },
    }
    if !directory_matches(root, session, &directory) {
        residue.push(overlay_residue(&path));
        return Ok(residue);
    }
    match unlinkat(root.directory.as_ref(), session.as_str(), AtFlags::REMOVEDIR) {
        Ok(()) | Err(rustix::io::Errno::NOENT) => {}
        Err(_) => {
            residue.push(overlay_residue(&path));
            if restore_marker(&directory, session).is_err() {
                residue.push(overlay_residue(&path.join(MARKER_NAME)));
            }
        }
    }
    Ok(residue)
}

fn discard_staged_scratch(directory: &File) -> bool {
    let staged = match openat(
        directory,
        STAGED_SCRATCH_DIRECTORY_NAME,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => File::from(fd),
        Err(rustix::io::Errno::NOENT) => return true,
        Err(_) => return false,
    };
    let Ok(metadata) = staged.metadata() else {
        return false;
    };
    if metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & UNTRUSTED_MODE_BITS != 0
    {
        return false;
    }
    let Ok(entries) = Dir::read_from(&staged) else {
        return false;
    };
    let mut has_link = false;
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let name = entry.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        if name != STAGED_SCRATCH_FILE_NAME.as_bytes() || has_link {
            return false;
        }
        has_link = true;
    }
    if has_link {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let Ok(original) = openat(directory, SCRATCH_NAME, flags, Mode::empty()) else {
            return false;
        };
        let Ok(link) = openat(&staged, STAGED_SCRATCH_FILE_NAME, flags, Mode::empty()) else {
            return false;
        };
        let original = File::from(original);
        let link = File::from(link);
        let (Ok(original_metadata), Ok(link_metadata)) = (original.metadata(), link.metadata())
        else {
            return false;
        };
        if !original_metadata.is_file()
            || !link_metadata.is_file()
            || original_metadata.uid() != rustix::process::geteuid().as_raw()
            || original_metadata.nlink() != STAGED_SCRATCH_LINK_COUNT
            || !same_file(&original, &link)
        {
            return false;
        }
        if unlinkat(&staged, STAGED_SCRATCH_FILE_NAME, AtFlags::empty()).is_err() {
            return false;
        }
    }
    matches!(
        unlinkat(directory, STAGED_SCRATCH_DIRECTORY_NAME, AtFlags::REMOVEDIR),
        Ok(()) | Err(rustix::io::Errno::NOENT)
    )
}

fn same_file(left: &File, right: &File) -> bool {
    match (left.metadata(), right.metadata()) {
        (Ok(left), Ok(right)) => left.dev() == right.dev() && left.ino() == right.ino(),
        _ => false,
    }
}

fn root_is_current(root: &ScratchRoot) -> bool {
    match open_directory(&root.path, MicroVmStage::Preflight) {
        Ok(current) => same_file(&current, root.directory.as_ref()),
        Err(_) => false,
    }
}

fn directory_matches(root: &ScratchRoot, session: &MicroVmSessionId, directory: &File) -> bool {
    let current = openat(
        root.directory.as_ref(),
        session.as_str(),
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    );
    match current {
        Ok(fd) => same_file(&File::from(fd), directory),
        Err(_) => false,
    }
}

fn restore_marker(directory: &File, session: &MicroVmSessionId) -> Result<()> {
    let identity = directory.metadata().map_err(|_| failed(MicroVmStage::Stop))?;
    let mut marker = File::from(
        openat(
            directory,
            MARKER_NAME,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(FILE_MODE as _),
        )
        .map_err(|_| failed(MicroVmStage::Stop))?,
    );
    marker
        .write_all(marker_contents(session, &identity).as_bytes())
        .map_err(|_| failed(MicroVmStage::Stop))?;
    marker.sync_all().map_err(|_| failed(MicroVmStage::Stop))?;
    directory.sync_all().map_err(|_| failed(MicroVmStage::Stop))?;
    Ok(())
}

fn marker_contents(session: &MicroVmSessionId, identity: &std::fs::Metadata) -> String {
    format!("{SESSION_MARKER}\n{session}\n{}:{}\n", identity.dev(), identity.ino())
}

fn verify_base(base: &BaseImage, root: &ScratchRoot, session: &MicroVmSessionId) -> Result<File> {
    let parent = base
        .path
        .parent()
        .ok_or_else(|| refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?;
    let name = base
        .path
        .file_name()
        .ok_or_else(|| refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?;
    let directory = open_directory(parent, MicroVmStage::Artifact)?;
    let file = File::from(
        openat(
            &directory,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?,
    );
    let metadata = file.metadata().map_err(|_| failed(MicroVmStage::Artifact))?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || !guest_disk_is_read_only(metadata.mode())
        || metadata.len() == 0
        || metadata.len() > MAX_BASE_IMAGE_BYTES
    {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
    }
    let pending =
        tempfile::NamedTempFile::new_in(&root.path).map_err(|_| failed(MicroVmStage::Artifact))?;
    super::backend::copy_sparse(&file, pending.as_file(), session)?;
    pending
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(GUEST_DISK_FILE_MODE))
        .map_err(|_| failed(MicroVmStage::Artifact))?;
    let mut pinned = File::open(pending.path()).map_err(|_| failed(MicroVmStage::Artifact))?;
    drop(pending);
    super::backend::verify_digest(&mut pinned, base.expected_sha256, metadata.len())?;
    pinned.seek(SeekFrom::Start(0)).map_err(|_| failed(MicroVmStage::Artifact))?;
    Ok(pinned)
}

fn open_directory(path: &Path, stage: MicroVmStage) -> Result<File> {
    if !path.is_absolute() {
        return Err(refused(stage, MicroVmRefusal::UnsafeWorktree));
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = File::from(open("/", flags, Mode::empty()).map_err(|_| failed(stage))?);
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                directory = File::from(
                    openat(&directory, name, flags, Mode::empty())
                        .map_err(|_| refused(stage, MicroVmRefusal::UnsafeWorktree))?,
                );
            }
            _ => return Err(refused(stage, MicroVmRefusal::UnsafeWorktree)),
        }
    }
    Ok(directory)
}

fn owned_directory(directory: &File, session: &MicroVmSessionId) -> bool {
    let Ok(directory_metadata) = directory.metadata() else {
        return false;
    };
    if directory_metadata.uid() != rustix::process::geteuid().as_raw()
        || directory_metadata.mode() & UNTRUSTED_MODE_BITS != 0
    {
        return false;
    }
    let Ok(fd) = openat(
        directory,
        MARKER_NAME,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    ) else {
        return false;
    };
    let marker = File::from(fd);
    let Ok(metadata) = marker.metadata() else {
        return false;
    };
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.uid() != rustix::process::geteuid().as_raw()
    {
        return false;
    }
    let expected = marker_contents(session, &directory_metadata);
    if metadata.len() != expected.len() as u64 {
        return false;
    }
    let mut bytes = Vec::new();
    marker.take(expected.len() as u64 + 1).read_to_end(&mut bytes).is_ok()
        && bytes == expected.as_bytes()
}

fn safe_file(directory: &File, name: &str) -> Option<bool> {
    let fd = match openat(
        directory,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    ) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) => return None,
        Err(_) => return Some(false),
    };
    let Ok(metadata) = File::from(fd).metadata() else {
        return Some(false);
    };
    Some(
        metadata.is_file()
            && metadata.nlink() == 1
            && metadata.uid() == rustix::process::geteuid().as_raw(),
    )
}

fn overlay_residue(path: &Path) -> TeardownResidue {
    TeardownResidue { kind: ResidueKind::Overlay, identifier: path.display().to_string() }
}

fn refused(stage: MicroVmStage, reason: MicroVmRefusal) -> Error {
    Error::MicroVmRefused { stage, reason }
}

fn failed(stage: MicroVmStage) -> Error {
    Error::MicroVmRefused { stage, reason: MicroVmRefusal::UnsafeWorktree }
}

fn diagnostic_write_error(os_error: Option<i32>) -> Error {
    let mut cause = shared_errors::HostFailureCause::new(
        shared_errors::HostOperation::Diagnostic,
        MicroVmStage::Stop,
        shared_errors::HostPredicate::DiagnosticWritten,
    );
    cause.source = shared_errors::HostFailureSource::Io;
    cause.os_error = os_error;
    Error::MicroVmHostRejected { cause: Box::new(cause) }
}

#[cfg(feature = "test-support")]
pub fn outstanding_unreserved_bytes_for_test() -> u64 {
    OUTSTANDING_UNRESERVED_BYTES.load(Ordering::SeqCst)
}

#[cfg(feature = "test-support")]
pub fn unreserved_allocation_for_test(bytes: u64, headroom: u64) -> Result<ScratchAllocation> {
    account_unreserved(bytes, headroom, MicroVmStage::Preflight)
}

#[cfg(feature = "test-support")]
impl ScratchLayer {
    pub fn hold_allocation_for_test(&self, allocation: ScratchAllocation) -> Result<()> {
        *self.allocation.lock().map_err(|_| failed(MicroVmStage::Boot))? = allocation;
        Ok(())
    }
}
