use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{AtFlags, Dir, Mode, OFlags, fchmod, fstatvfs, mkdirat, open, openat, unlinkat};
use sha2::{Digest, Sha256};
use shared_errors::{
    Error, MicroVmRefusal, MicroVmSessionId, MicroVmStage, Result, TeardownResidue,
    microvm::ResidueKind,
};

const MAX_BASE_IMAGE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_SCRATCH_BYTES: u64 = 64 * 1024 * 1024 * 1024;
const HASH_BUFFER_BYTES: usize = 64 * 1024;
const DIRECTORY_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o600;
const WRITABLE_MODE_BITS: u32 = 0o222;
const UNTRUSTED_MODE_BITS: u32 = 0o077;
const SESSION_MARKER: &str = "gitvane-microvm-scratch-v1";
const MARKER_NAME: &str = ".owner";
const SCRATCH_NAME: &str = "scratch.raw";

#[derive(Clone)]
pub struct ScratchRoot(PathBuf);

impl ScratchRoot {
    pub fn new(path: PathBuf) -> Result<Self> {
        let directory = open_directory(&path, MicroVmStage::Preflight)?;
        let metadata = directory.metadata().map_err(|_| failed(MicroVmStage::Preflight))?;
        if metadata.uid() != rustix::process::geteuid().as_raw()
            || metadata.mode() & UNTRUSTED_MODE_BITS != 0
        {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree));
        }
        Ok(Self(path))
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

#[derive(Clone, Copy)]
pub struct ScratchQuota(u64);

impl ScratchQuota {
    pub fn new(bytes: u64) -> Result<Self> {
        if bytes == 0 || bytes > MAX_SCRATCH_BYTES {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::DiskLimit));
        }
        Ok(Self(bytes))
    }

    pub fn bytes(self) -> u64 {
        self.0
    }
}

pub struct BlockDevice {
    path: PathBuf,
    read_only: bool,
}

impl BlockDevice {
    pub fn read_only(&self) -> bool {
        self.read_only
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Clone)]
pub struct ScratchLayer {
    session: MicroVmSessionId,
    root: ScratchRoot,
    base: BaseImage,
}

impl ScratchLayer {
    pub fn create(
        session: &MicroVmSessionId,
        root: &ScratchRoot,
        base: &BaseImage,
        quota: ScratchQuota,
    ) -> Result<Self> {
        verify_base(base)?;
        let root_directory = open_directory(&root.0, MicroVmStage::Preflight)?;
        let space = fstatvfs(&root_directory).map_err(|_| failed(MicroVmStage::Preflight))?;
        let available = space
            .f_bavail
            .checked_mul(space.f_frsize)
            .ok_or_else(|| refused(MicroVmStage::Preflight, MicroVmRefusal::DiskLimit))?;
        if quota.0 > available {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::DiskLimit));
        }
        mkdirat(&root_directory, session.as_str(), Mode::from_raw_mode(DIRECTORY_MODE as _))
            .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))?;
        let layer = Self { session: session.clone(), root: root.clone(), base: base.clone() };
        let initialized = layer.initialize(&root_directory, quota).and_then(|()| {
            let device = layer.scratch_device();
            let metadata = std::fs::symlink_metadata(device.path())
                .map_err(|_| failed(MicroVmStage::Preflight))?;
            if !metadata.is_file() || metadata.len() != quota.0 {
                return Err(failed(MicroVmStage::Preflight));
            }
            Ok(())
        });
        if let Err(error) = initialized {
            let residue = layer.discard()?;
            if !residue.is_empty() {
                return Err(Error::MicroVmTeardown { session_id: session.clone(), residue });
            }
            return Err(error);
        }
        Ok(layer)
    }

    pub fn base_device(&self) -> BlockDevice {
        BlockDevice { path: self.base.path.clone(), read_only: true }
    }

    pub fn scratch_device(&self) -> BlockDevice {
        BlockDevice { path: self.directory().join(SCRATCH_NAME), read_only: false }
    }

    pub fn discard(self) -> Result<Vec<TeardownResidue>> {
        let path = self.directory();
        let root = match open_directory(&self.root.0, MicroVmStage::Stop) {
            Ok(root) => root,
            Err(_) => return Ok(vec![overlay_residue(&path)]),
        };
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Ok(vec![overlay_residue(&path)]),
            Ok(_) => {}
        }
        let mut residue = Vec::new();
        let directory = match openat(
            &root,
            self.session.as_str(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => File::from(fd),
            Err(_) => {
                residue.push(overlay_residue(&path));
                return Ok(residue);
            }
        };
        if !owned_directory(&directory, &self.session) {
            residue.push(overlay_residue(&path));
            return Ok(residue);
        }
        let entries = match Dir::read_from(&directory) {
            Ok(entries) => entries,
            Err(_) => {
                residue.push(overlay_residue(&path));
                return Ok(residue);
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    residue.push(overlay_residue(&path));
                    return Ok(residue);
                }
            };
            let name = entry.file_name().to_bytes();
            if name != b"."
                && name != b".."
                && name != SCRATCH_NAME.as_bytes()
                && name != MARKER_NAME.as_bytes()
            {
                residue.push(overlay_residue(&path));
                return Ok(residue);
            }
        }
        for name in [SCRATCH_NAME, MARKER_NAME] {
            match safe_file(&directory, name) {
                None => {}
                Some(false) => residue.push(overlay_residue(&path.join(name))),
                Some(true) => match unlinkat(&directory, name, AtFlags::empty()) {
                    Ok(()) | Err(rustix::io::Errno::NOENT) => {}
                    Err(_) => residue.push(overlay_residue(&path.join(name))),
                },
            }
        }
        match unlinkat(&root, self.session.as_str(), AtFlags::REMOVEDIR) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => {}
            Err(_) => residue.push(overlay_residue(&path)),
        }
        Ok(residue)
    }

    pub fn reclaim_orphans(
        root: &ScratchRoot,
        live: &[MicroVmSessionId],
    ) -> Result<Vec<TeardownResidue>> {
        let mut residue = Vec::new();
        let entries = std::fs::read_dir(&root.0).map_err(|_| failed(MicroVmStage::Reconcile))?;
        for entry in entries {
            let entry = entry.map_err(|_| failed(MicroVmStage::Reconcile))?;
            let path = entry.path();
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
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
            let layer =
                Self { session, root: root.clone(), base: BaseImage::new(PathBuf::new(), [0; 32]) };
            residue.extend(layer.discard()?);
        }
        Ok(residue)
    }

    fn initialize(&self, root: &File, quota: ScratchQuota) -> Result<()> {
        let directory = File::from(
            openat(
                root,
                self.session.as_str(),
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| failed(MicroVmStage::Preflight))?,
        );
        fchmod(&directory, Mode::from_raw_mode(DIRECTORY_MODE as _))
            .map_err(|_| failed(MicroVmStage::Preflight))?;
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
            .write_all(format!("{SESSION_MARKER}\n{}\n", self.session).as_bytes())
            .map_err(|_| failed(MicroVmStage::Preflight))?;
        marker.sync_all().map_err(|_| failed(MicroVmStage::Preflight))?;
        let scratch = File::from(
            openat(
                &directory,
                SCRATCH_NAME,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(FILE_MODE as _),
            )
            .map_err(|_| failed(MicroVmStage::Preflight))?,
        );
        fchmod(&scratch, Mode::from_raw_mode(FILE_MODE as _))
            .map_err(|_| failed(MicroVmStage::Preflight))?;
        scratch
            .set_len(quota.0)
            .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::DiskLimit))?;
        scratch.sync_all().map_err(|_| failed(MicroVmStage::Preflight))?;
        directory.sync_all().map_err(|_| failed(MicroVmStage::Preflight))?;
        Ok(())
    }

    fn directory(&self) -> PathBuf {
        self.root.0.join(self.session.as_str())
    }
}

fn verify_base(base: &BaseImage) -> Result<()> {
    let parent = base
        .path
        .parent()
        .ok_or_else(|| refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?;
    let name = base
        .path
        .file_name()
        .ok_or_else(|| refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?;
    let directory = open_directory(parent, MicroVmStage::Artifact)?;
    let mut file = File::from(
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
        || metadata.mode() & WRITABLE_MODE_BITS != 0
        || metadata.len() == 0
        || metadata.len() > MAX_BASE_IMAGE_BYTES
    {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
    }
    let mut hash = Sha256::new();
    let mut buffer = [0u8; HASH_BUFFER_BYTES];
    let mut bytes_read = 0u64;
    loop {
        let size = file.read(&mut buffer).map_err(|_| failed(MicroVmStage::Artifact))?;
        if size == 0 {
            break;
        }
        bytes_read = bytes_read
            .checked_add(size as u64)
            .ok_or_else(|| refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest))?;
        if bytes_read > metadata.len() {
            return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
        }
        hash.update(&buffer[..size]);
    }
    if bytes_read != metadata.len() {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
    }
    let digest: [u8; 32] = hash.finalize().into();
    if digest != base.expected_sha256 {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
    }
    Ok(())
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
    let Ok(metadata) = directory.metadata() else {
        return false;
    };
    if metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & UNTRUSTED_MODE_BITS != 0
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
    let mut marker = File::from(fd);
    let Ok(metadata) = marker.metadata() else {
        return false;
    };
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.uid() != rustix::process::geteuid().as_raw()
    {
        return false;
    }
    let expected = format!("{SESSION_MARKER}\n{session}\n");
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
