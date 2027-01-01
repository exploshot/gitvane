use rustix::fs::{
    AtFlags, Dir, FileType, FlockOperation, Mode, OFlags, RenameFlags, fchmod, flock, fstat,
    mkdirat, open, openat, renameat_with, statat, unlinkat,
};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, GuestFetchFailure, MicroVmRefusal, MicroVmStage, Result};
use shared_types::microvm::read_bounded_sha256;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

mod preview_images;
pub use preview_images::{PreviewImageRecord, PreviewServiceDisk};

const CACHE_DIRECTORY: &str = "guest-layers";
const GUEST_DIRECTORY: &str = "guest-image";
const BASE_MANIFEST_FILE: &str = "manifest.json";
const BASE_KERNEL_FILE: &str = "kernel";
const BASE_DISK_FILE: &str = "rootfs.squashfs";
const OBJECT_DIRECTORY: &str = "sha256";
const STAGING_DIRECTORY: &str = ".partial";
const STAGING_LOCK_DIRECTORY: &str = ".locks";
const FETCH_LOCK_DIRECTORY: &str = ".fetching";
const IMPORT_DIRECTORY: &str = ".import";
const IMPORT_LOCK_DIRECTORY: &str = ".import-locks";
const IMPORT_BLOB_DIRECTORY: &str = "blobs/sha256";
const IMPORT_BLOBS_EXCEEDED: &str = "guest layer import has too many blobs";
const IMPORT_CHUNK_OUT_OF_ORDER: &str =
    "guest layer import chunk offset does not match the staged bytes";
const INDEX_FILE: &str = "installed-v2.json";
const LEGACY_INDEX_FILE: &str = "installed-v1.json";
const LOCK_FILE: &str = ".guest-layers.lock";
const OPERATION_LOCK_FILE: &str = ".guest-layer-operation.lock";
const BASE_VIEW_LOCK_FILE: &str = ".guest-base-view.lock";
const PRIVATE_FILE_MODE: Mode = Mode::RUSR.union(Mode::WUSR);
pub const GUEST_DISK_FILE_MODE: u32 = 0o400;
const GUEST_DISK_MODE: Mode = Mode::from_raw_mode(GUEST_DISK_FILE_MODE as _);
const WORLD_READABLE_GUEST_DISK_MODE: u32 = 0o444;
const PRIVATE_DIRECTORY_MODE: Mode = Mode::RWXU;
const CACHE_VERSION: u32 = 2;
const LEGACY_CACHE_VERSION: u32 = 1;
const NIXPKGS_REVISION_BYTES: usize = 40;
const MAX_INDEX_BYTES: u64 = 1024 * 1024;
const HASH_BUFFER_BYTES: usize = 64 * 1024;
const SHA256_HEX_BYTES: usize = 64;
const TEMP_NAME_BYTES: usize = 16;
const LAYER_NAMES: [&str; 6] =
    ["base", "codex", "claude-code", "rust-toolchain", "nix-builder", "antigravity"];
const USER_LAYER_PREFIX: &str = "user:";
const MAX_USER_LAYERS: usize = 128;
const ACTIVE_USER_LAYER_FILE: &str = "active-user-v1";
const ACTIVE_USER_LAYER_PIN_FILE: &str = "active-user-v2";
const STAGED_FILES: [&str; 6] =
    ["kernel", "rootfs.squashfs", "layer.squashfs", "manifest.json", "size-report.json", "blob"];
#[cfg(target_os = "macos")]
const MACOS_VAR_ALIAS: &str = "/var";
#[cfg(target_os = "macos")]
const MACOS_VAR_ROOT: &str = "/private/var";
#[cfg(target_os = "macos")]
const MACOS_TMP_ALIAS: &str = "/tmp";
#[cfg(target_os = "macos")]
const MACOS_TMP_ROOT: &str = "/private/tmp";

pub fn guest_disk_is_read_only(mode: u32) -> bool {
    let permissions = mode & 0o777;
    permissions == GUEST_DISK_FILE_MODE || permissions == WORLD_READABLE_GUEST_DISK_MODE
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstalledGuestLayer {
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nixpkgs_revision: Option<String>,
}

pub struct BaseViewInstall<'a> {
    pub data_dir: &'a Path,
    pub staged: &'a Path,
    pub manifest_digest: &'a str,
    pub manifest_bytes: u64,
    pub kernel_digest: &'a str,
    pub kernel_bytes: u64,
    pub disk_digest: &'a str,
    pub disk_bytes: u64,
}

#[derive(Serialize, Deserialize)]
struct InstalledIndex {
    version: u32,
    layers: Vec<InstalledGuestLayer>,
    #[serde(default)]
    active_user: Option<InstalledGuestLayer>,
}

#[derive(Serialize, Deserialize)]
struct ActiveUserLayer {
    version: u32,
    name: String,
    sha256: String,
    bytes: u64,
}

pub struct GuestLayerCache {
    root: CacheRoot,
    data: CacheRoot,
}

struct CacheRoot {
    path: PathBuf,
    directory: File,
}

impl CacheRoot {
    fn new(path: &Path) -> Result<Self> {
        Self::open_root(path, true)
    }

    fn open_root(path: &Path, create: bool) -> Result<Self> {
        if !path.is_absolute() {
            return Err(invalid());
        }
        let path = normalize_cache_path(path)?;
        let mut directory = File::from(
            open(
                "/",
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| unavailable())?,
        );
        let mut current = PathBuf::from("/");
        for component in path.components() {
            let name = match component {
                Component::RootDir => continue,
                Component::Normal(name) => name,
                _ => return Err(invalid()),
            };
            let next = open_directory_component(&directory, name, create)?;
            current.push(name);
            directory = next;
        }
        Ok(Self { path: current, directory })
    }

    fn directory(&self, relative: &Path, create: bool) -> Result<(File, PathBuf)> {
        let mut directory = self.directory.try_clone().map_err(|_| unavailable())?;
        let mut current = self.path.clone();
        for component in relative.components() {
            let Component::Normal(name) = component else { return Err(invalid()) };
            let next = open_directory_component(&directory, name, create)?;
            current.push(name);
            directory = next;
        }
        Ok((directory, current))
    }

    fn parent<'a>(&self, relative: &'a Path, create: bool) -> Result<(File, PathBuf, &'a OsStr)> {
        let name = relative.file_name().ok_or_else(invalid)?;
        let parent = relative.parent().ok_or_else(invalid)?;
        let (directory, path) = self.directory(parent, create)?;
        Ok((directory, path, name))
    }

    fn open(&self, relative: &Path, flags: OFlags, create_parent: bool) -> Result<File> {
        let (directory, _, name) = self.parent(relative, create_parent)?;
        open_regular(&directory, name, flags)
    }

    fn path_exists(&self, relative: &Path) -> Result<bool> {
        let name = relative.file_name().ok_or_else(invalid)?;
        let parent = relative.parent().ok_or_else(invalid)?;
        let directory = match self.directory(parent, false) {
            Ok((directory, _)) => directory,
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::GuestLayerUnavailable, ..
            }) => {
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        match statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Ok(true),
            Err(rustix::io::Errno::NOENT) => Ok(false),
            Err(_) => Err(unavailable()),
        }
    }

    fn file_exists(&self, relative: &Path) -> Result<bool> {
        let (directory, _, name) = self.parent(relative, false)?;
        match statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile => Ok(true),
            Ok(_) => Err(invalid()),
            Err(rustix::io::Errno::NOENT) => Ok(false),
            Err(_) => Err(unavailable()),
        }
    }

    fn remove_file(&self, relative: &Path) -> Result<()> {
        let (directory, _, name) = self.parent(relative, false)?;
        let file = open_regular(&directory, name, OFlags::RDONLY)?;
        if !same_file(&directory, name, &file)? {
            return Err(invalid());
        }
        unlinkat(&directory, name, AtFlags::empty()).map_err(|_| unavailable())
    }

    fn rename(&self, from: &Path, to: &Path, flags: RenameFlags) -> Result<()> {
        let (source, _, source_name) = self.parent(from, false)?;
        let (target, _, target_name) = self.parent(to, false)?;
        let source_stat =
            statat(&source, source_name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| unavailable())?;
        if FileType::from_raw_mode(source_stat.st_mode) == FileType::Symlink {
            return Err(invalid());
        }
        match statat(&target, target_name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::Symlink => {
                return Err(invalid());
            }
            Ok(_) | Err(rustix::io::Errno::NOENT) => {}
            Err(_) => return Err(unavailable()),
        }
        renameat_with(&source, source_name, &target, target_name, flags).map_err(|_| unavailable())
    }

    fn verify(&self, relative: &Path, digest: &str, bytes: u64) -> Result<()> {
        verify_open_file(&mut self.open(relative, OFlags::RDONLY, false)?, digest, bytes)
    }

    fn verify_guest_disk(&self, relative: &Path, digest: &str, bytes: u64) -> Result<()> {
        let mut file = self.open(relative, OFlags::RDONLY, false)?;
        verify_open_file(&mut file, digest, bytes)?;
        if !guest_disk_is_read_only(file.metadata().map_err(|_| invalid())?.mode()) {
            return Err(invalid());
        }
        Ok(())
    }

    fn path(&self, relative: &Path) -> Result<PathBuf> {
        let (_, parent, name) = self.parent(relative, false)?;
        Ok(parent.join(name))
    }

    fn matches_path(&self, path: &Path) -> Result<bool> {
        let other = Self::open_root(path, false)?;
        let opened = self.directory.metadata().map_err(|_| unavailable())?;
        let named = other.directory.metadata().map_err(|_| unavailable())?;
        Ok(opened.dev() == named.dev() && opened.ino() == named.ino())
    }

    fn temporary_name(&self) -> Result<String> {
        let mut random = [0_u8; TEMP_NAME_BYTES];
        getrandom::fill(&mut random).map_err(|_| unavailable())?;
        Ok(format!(".tmp-{:0width$x}", u128::from_le_bytes(random), width = TEMP_NAME_BYTES * 2))
    }

    fn temporary_file(&self, directory: &Path) -> Result<(File, PathBuf)> {
        self.directory(directory, true)?;
        let relative = directory.join(self.temporary_name()?);
        let file = self.open(&relative, OFlags::RDWR | OFlags::CREATE | OFlags::EXCL, false)?;
        Ok((file, relative))
    }

    fn temporary_directory(&self) -> Result<PathBuf> {
        let name = self.temporary_name()?;
        mkdirat(&self.directory, name.as_str(), PRIVATE_DIRECTORY_MODE)
            .map_err(|_| unavailable())?;
        Ok(PathBuf::from(name))
    }

    fn copy_from_verified(
        &self,
        source: &CacheRoot,
        from: &Path,
        to: &Path,
        digest: &str,
        bytes: u64,
        mode: Mode,
    ) -> Result<()> {
        let mut input = source.open(from, OFlags::RDONLY, false)?;
        verify_open_file(&mut input, digest, bytes)?;
        let mut output = self.open(to, OFlags::RDWR | OFlags::CREATE | OFlags::EXCL, false)?;
        copy_pinned_verified(&mut input, &mut output, digest, bytes)?;
        fchmod(&output, mode).map_err(|_| unavailable())?;
        output.sync_all().map_err(|_| unwritable())
    }

    fn entries(&self, relative: &Path) -> Result<Dir> {
        let (directory, _) = self.directory(relative, false)?;
        Dir::read_from(&directory).map_err(|_| unavailable())
    }

    fn matches_file(&self, relative: &Path, file: &File) -> Result<bool> {
        let (directory, _, name) = self.parent(relative, false)?;
        same_file(&directory, name, file)
    }

    fn remove_tree(&self, relative: &Path) -> Result<()> {
        let (directory, _) = self.directory(relative, false)?;
        for entry in Dir::read_from(&directory).map_err(|_| unavailable())? {
            let entry = entry.map_err(|_| unavailable())?;
            let name = entry.file_name().to_str().map_err(|_| invalid())?;
            if name == "." || name == ".." {
                continue;
            }
            let child = relative.join(name);
            let stat =
                statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| unavailable())?;
            match FileType::from_raw_mode(stat.st_mode) {
                FileType::Directory => self.remove_tree(&child)?,
                FileType::RegularFile => self.remove_file(&child)?,
                _ => return Err(invalid()),
            }
        }
        let (parent, _, name) = self.parent(relative, false)?;
        unlinkat(&parent, name, AtFlags::REMOVEDIR).map_err(|_| unavailable())
    }
}

fn import_blobs(name: &str) -> PathBuf {
    Path::new(IMPORT_DIRECTORY).join(name).join(IMPORT_BLOB_DIRECTORY)
}

fn normalize_cache_path(path: &Path) -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        for (alias, root) in [(MACOS_VAR_ALIAS, MACOS_VAR_ROOT), (MACOS_TMP_ALIAS, MACOS_TMP_ROOT)]
        {
            if path.starts_with(alias) {
                let relative = path.strip_prefix(alias).map_err(|_| invalid())?;
                return Ok(Path::new(root).join(relative));
            }
        }
    }
    Ok(path.to_path_buf())
}

fn open_regular(directory: &File, name: &OsStr, flags: OFlags) -> Result<File> {
    let file =
        File::from(
            openat(directory, name, flags | OFlags::NOFOLLOW | OFlags::CLOEXEC, PRIVATE_FILE_MODE)
                .map_err(|error| {
                    if error == rustix::io::Errno::NOENT { unavailable() } else { invalid() }
                })?,
        );
    if !file.metadata().map_err(|_| unavailable())?.is_file() {
        return Err(invalid());
    }
    Ok(file)
}

fn same_file(directory: &File, name: &OsStr, file: &File) -> Result<bool> {
    let stat = statat(directory, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| unavailable())?;
    let opened = fstat(file).map_err(|_| unavailable())?;
    Ok(FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
        && stat.st_dev == opened.st_dev
        && stat.st_ino == opened.st_ino)
}

pub struct GuestLayerLease {
    _file: File,
}

pub struct GuestLayerStaging {
    path: PathBuf,
    directory: File,
    _lock: File,
}

pub struct GuestLayerOperation {
    _lock: File,
}

pub struct GuestLayerFetchMarker {
    _lock: File,
}

pub struct GuestLayerImport {
    name: String,
    root: PathBuf,
    max_blobs: usize,
    _lock: File,
}

impl GuestLayerImport {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl GuestLayerStaging {
    pub fn worker_copy(&self) -> Result<Self> {
        Ok(Self {
            path: self.path.clone(),
            directory: self.directory.try_clone().map_err(|_| unavailable())?,
            _lock: self._lock.try_clone().map_err(|_| unavailable())?,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn completed(&self, name: &str, digest: &str, size: u64) -> Result<bool> {
        self.validate_file(name, digest, size)?;
        let mut file = match open_regular(&self.directory, OsStr::new(name), OFlags::RDONLY) {
            Ok(file) => file,
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::GuestLayerUnavailable, ..
            }) => return Ok(false),
            Err(error) => return Err(error),
        };
        match verify_open_file(&mut file, digest, size) {
            Ok(()) => Ok(true),
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::InvalidGuestDigest | MicroVmRefusal::GuestLayerUnavailable,
                ..
            }) => {
                unlinkat(&self.directory, name, AtFlags::empty()).map_err(|_| unavailable())?;
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    pub fn open_partial(&self, name: &str, size: u64) -> Result<(File, u64)> {
        self.validate_name(name)?;
        if size == 0 {
            return Err(invalid());
        }
        let partial = Path::new(name).with_extension("part");
        let partial = partial.file_name().ok_or_else(invalid)?;
        let offset = match statat(&self.directory, partial, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile => {
                let length = u64::try_from(stat.st_size).map_err(|_| invalid())?;
                if length > size {
                    unlinkat(&self.directory, partial, AtFlags::empty())
                        .map_err(|_| unavailable())?;
                    0
                } else {
                    length
                }
            }
            Ok(_) => return Err(invalid()),
            Err(rustix::io::Errno::NOENT) => 0,
            Err(_) => return Err(unavailable()),
        };
        let file = open_regular(
            &self.directory,
            partial,
            OFlags::WRONLY | OFlags::APPEND | OFlags::CREATE,
        )?;
        if file.metadata().map_err(|_| unavailable())?.len() != offset {
            return Err(invalid());
        }
        Ok((file, offset))
    }

    pub fn write_document(&self, name: &str, digest: &str, bytes: &[u8]) -> Result<()> {
        let size = bytes.len() as u64;
        let (mut file, _) = self.open_partial(name, size)?;
        self.restart_partial(name, &mut file)?;
        file.write_all(bytes).map_err(|_| unwritable())?;
        file.sync_all().map_err(|_| unwritable())?;
        if !self.complete_partial(name, digest, size)? {
            return Err(invalid());
        }
        Ok(())
    }

    pub fn restart_partial(&self, name: &str, file: &mut File) -> Result<()> {
        self.validate_name(name)?;
        let partial = Path::new(name).with_extension("part");
        let partial = partial.file_name().ok_or_else(invalid)?;
        if !same_file(&self.directory, partial, file)? {
            return Err(invalid());
        }
        file.set_len(0).map_err(|_| unavailable())?;
        file.seek(SeekFrom::Start(0)).map_err(|_| unavailable())?;
        Ok(())
    }

    pub fn discard_partial(&self, name: &str, file: &File) -> Result<()> {
        self.validate_name(name)?;
        let partial = Path::new(name).with_extension("part");
        let partial = partial.file_name().ok_or_else(invalid)?;
        if !same_file(&self.directory, partial, file)? {
            return Err(invalid());
        }
        unlinkat(&self.directory, partial, AtFlags::empty()).map_err(|_| unavailable())
    }

    pub fn complete_partial(&self, name: &str, digest: &str, size: u64) -> Result<bool> {
        self.validate_file(name, digest, size)?;
        let partial = Path::new(name).with_extension("part");
        let partial = partial.file_name().ok_or_else(invalid)?;
        let mut file = open_regular(&self.directory, partial, OFlags::RDONLY)?;
        match verify_open_file(&mut file, digest, size) {
            Ok(()) => {
                self.rename_partial(name, partial)?;
                Ok(true)
            }
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::InvalidGuestDigest | MicroVmRefusal::GuestLayerUnavailable,
                ..
            }) => {
                unlinkat(&self.directory, partial, AtFlags::empty()).map_err(|_| unavailable())?;
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    fn rename_partial(&self, name: &str, partial: &OsStr) -> Result<()> {
        match statat(&self.directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => return Err(invalid()),
            Err(rustix::io::Errno::NOENT) => {}
            Err(_) => return Err(unavailable()),
        }
        renameat_with(&self.directory, partial, &self.directory, name, RenameFlags::NOREPLACE)
            .map_err(|_| unavailable())
    }

    fn validate_name(&self, name: &str) -> Result<()> {
        if !STAGED_FILES.contains(&name) {
            return Err(invalid());
        }
        Ok(())
    }

    fn validate_file(&self, name: &str, digest: &str, size: u64) -> Result<()> {
        self.validate_name(name)?;
        if !valid_digest(digest) || size == 0 {
            return Err(invalid());
        }
        Ok(())
    }
}

impl GuestLayerCache {
    pub fn new(data_dir: &Path) -> Result<Self> {
        let data = CacheRoot::new(data_dir)?;
        let root = CacheRoot::new(&data.path.join(CACHE_DIRECTORY))?;
        Ok(Self { root, data })
    }

    pub fn staging(&self, artifact_digest: &str) -> Result<GuestLayerStaging> {
        if !valid_digest(artifact_digest) {
            return Err(invalid());
        }
        let lock = self.root.open(
            &Path::new(STAGING_LOCK_DIRECTORY).join(artifact_digest),
            OFlags::RDWR | OFlags::CREATE,
            true,
        )?;
        flock(&lock, FlockOperation::LockExclusive).map_err(|_| unavailable())?;
        let (directory, path) =
            self.root.directory(&Path::new(STAGING_DIRECTORY).join(artifact_digest), true)?;
        Ok(GuestLayerStaging { path, directory, _lock: lock })
    }

    pub fn begin_import(&self, name: &str, max_blobs: usize) -> Result<GuestLayerImport> {
        let lock = self.try_import_lock(name)?.ok_or(Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerInUse,
        })?;
        self.remove_import(name)?;
        let (_, root) = self.root.directory(&Path::new(IMPORT_DIRECTORY).join(name), true)?;
        self.root.directory(&import_blobs(name), true)?;
        Ok(GuestLayerImport { name: name.to_owned(), root, max_blobs, _lock: lock })
    }

    pub fn append_import(
        &self,
        import: &GuestLayerImport,
        digest: &str,
        offset: u64,
        bytes: &[u8],
    ) -> Result<()> {
        if !valid_digest(digest) {
            return Err(invalid());
        }
        let blobs = import_blobs(&import.name);
        let relative = blobs.join(digest);
        let mut file = if offset == 0 {
            if self.root.file_exists(&relative)? {
                return Err(Error::Validation { reason: IMPORT_CHUNK_OUT_OF_ORDER.to_owned() });
            }
            let file =
                self.root.open(&relative, OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL, false)?;
            let mut stored = 0;
            for entry in self.root.entries(&blobs)? {
                let entry = entry.map_err(|_| unavailable())?;
                if !matches!(entry.file_name().to_bytes(), b"." | b"..") {
                    stored += 1;
                }
            }
            if stored > import.max_blobs {
                self.root.remove_file(&relative)?;
                return Err(Error::Validation { reason: IMPORT_BLOBS_EXCEEDED.to_owned() });
            }
            file
        } else {
            self.root.open(&relative, OFlags::WRONLY | OFlags::APPEND, false)?
        };
        flock(&file, FlockOperation::LockExclusive).map_err(|_| unavailable())?;
        if file.metadata().map_err(|_| unavailable())?.len() != offset {
            return Err(Error::Validation { reason: IMPORT_CHUNK_OUT_OF_ORDER.to_owned() });
        }
        file.write_all(bytes).map_err(|_| unwritable())
    }

    pub fn discard_import(&self, import: &GuestLayerImport) -> Result<()> {
        self.remove_import(&import.name)
    }

    fn try_import_lock(&self, name: &str) -> Result<Option<File>> {
        if !LAYER_NAMES.contains(&name) {
            return Err(invalid());
        }
        let lock = self.root.open(
            &Path::new(IMPORT_LOCK_DIRECTORY).join(name),
            OFlags::RDWR | OFlags::CREATE,
            true,
        )?;
        match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Some(lock)),
            Err(rustix::io::Errno::AGAIN) => Ok(None),
            Err(_) => Err(unavailable()),
        }
    }

    fn remove_import(&self, name: &str) -> Result<()> {
        let relative = Path::new(IMPORT_DIRECTORY).join(name);
        if self.root.path_exists(&relative)? {
            self.root.remove_tree(&relative)?;
        }
        Ok(())
    }

    fn reclaim_abandoned_imports(&self) -> Result<()> {
        for name in LAYER_NAMES {
            if let Some(_owner) = self.try_import_lock(name)? {
                self.remove_import(name)?;
            }
        }
        Ok(())
    }

    pub fn fetch_operation(&self) -> Result<GuestLayerOperation> {
        self.operation_lock(FlockOperation::LockShared)
    }

    pub fn idle_operation(&self) -> Result<Option<GuestLayerOperation>> {
        let lock =
            self.root.open(Path::new(OPERATION_LOCK_FILE), OFlags::RDWR | OFlags::CREATE, false)?;
        match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(Some(GuestLayerOperation { _lock: lock })),
            Err(rustix::io::Errno::AGAIN) => Ok(None),
            Err(_) => Err(unavailable()),
        }
    }

    pub fn mark_fetching(&self, artifact_digest: &str) -> Result<GuestLayerFetchMarker> {
        let lock = self.fetch_lock(artifact_digest)?;
        flock(&lock, FlockOperation::LockShared).map_err(|_| unavailable())?;
        Ok(GuestLayerFetchMarker { _lock: lock })
    }

    fn fetch_lock(&self, artifact_digest: &str) -> Result<File> {
        if !valid_digest(artifact_digest) {
            return Err(invalid());
        }
        self.root.open(
            &Path::new(FETCH_LOCK_DIRECTORY).join(artifact_digest),
            OFlags::RDWR | OFlags::CREATE,
            true,
        )
    }

    fn operation_lock(&self, mode: FlockOperation) -> Result<GuestLayerOperation> {
        let lock =
            self.root.open(Path::new(OPERATION_LOCK_FILE), OFlags::RDWR | OFlags::CREATE, false)?;
        flock(&lock, mode).map_err(|_| unavailable())?;
        Ok(GuestLayerOperation { _lock: lock })
    }

    pub fn is_fetching(&self, artifact_digest: &str) -> Result<bool> {
        let marker = self.fetch_lock(artifact_digest)?;
        match flock(&marker, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {}
            Err(rustix::io::Errno::AGAIN) => return Ok(true),
            Err(_) => return Err(unavailable()),
        }
        let lock = self.root.open(
            &Path::new(STAGING_LOCK_DIRECTORY).join(artifact_digest),
            OFlags::RDWR | OFlags::CREATE,
            true,
        )?;
        match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(false),
            Err(rustix::io::Errno::AGAIN) => Ok(true),
            Err(_) => Err(unavailable()),
        }
    }

    pub fn clear_staging(&self, artifact_digest: &str) -> Result<()> {
        if !valid_digest(artifact_digest) {
            return Err(invalid());
        }
        let staged = Path::new(STAGING_DIRECTORY).join(artifact_digest);
        if self.root.path_exists(&staged)? {
            self.root.remove_tree(&staged)?;
        }
        Ok(())
    }

    pub fn sweep_partial_downloads(&self, wanted: &[String]) -> Result<()> {
        if !self.root.path_exists(Path::new(STAGING_DIRECTORY))? {
            return Ok(());
        }
        for entry in self.root.entries(Path::new(STAGING_DIRECTORY))? {
            let entry = entry.map_err(|_| unavailable())?;
            let digest = entry.file_name().to_str().map_err(|_| invalid())?;
            if !valid_digest(digest) || wanted.iter().any(|kept| kept == digest) {
                continue;
            }
            self.clear_idle_staging(digest)?;
        }
        Ok(())
    }

    pub fn partial_download_bytes(&self, artifact_digest: &str) -> Result<u64> {
        if !valid_digest(artifact_digest) {
            return Err(invalid());
        }
        let staged = Path::new(STAGING_DIRECTORY).join(artifact_digest);
        let directory = match self.root.directory(&staged, false) {
            Ok((directory, _)) => directory,
            Err(error) if self.root.path_exists(&staged)? => return Err(error),
            Err(_) => return Ok(0),
        };
        let mut total = 0_u64;
        for entry in Dir::read_from(&directory).map_err(|_| unavailable())? {
            let entry = entry.map_err(|_| unavailable())?;
            let name = entry.file_name();
            if name == c"." || name == c".." {
                continue;
            }
            match statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile => {
                    let length = u64::try_from(stat.st_size).map_err(|_| invalid())?;
                    total = total.checked_add(length).ok_or_else(invalid)?;
                }
                Ok(_) => return Err(invalid()),
                Err(rustix::io::Errno::NOENT) => {}
                Err(_) => return Err(unavailable()),
            }
        }
        Ok(total)
    }

    fn clear_idle_staging(&self, digest: &str) -> Result<()> {
        let lock = self.root.open(
            &Path::new(STAGING_LOCK_DIRECTORY).join(digest),
            OFlags::RDWR | OFlags::CREATE,
            true,
        )?;
        match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => self.clear_staging(digest),
            Err(rustix::io::Errno::AGAIN) => Ok(()),
            Err(_) => Err(unavailable()),
        }
    }

    fn staged_file(&self, staged: &Path, name: &str) -> Result<PathBuf> {
        let relative = staged.strip_prefix(&self.root.path).map_err(|_| invalid())?;
        let mut parts = relative.components();
        if parts.next() != Some(Component::Normal(std::ffi::OsStr::new(STAGING_DIRECTORY))) {
            return Err(invalid());
        }
        let digest = match parts.next() {
            Some(Component::Normal(digest)) => digest.to_str().ok_or_else(invalid)?,
            _ => return Err(invalid()),
        };
        if parts.next().is_some()
            || !valid_digest(digest)
            || !matches!(name, BASE_MANIFEST_FILE | BASE_KERNEL_FILE)
        {
            return Err(invalid());
        }
        self.root.directory(relative, false)?;
        Ok(relative.join(name))
    }

    pub fn read_staged_file(&self, staged: &Path, name: &str, limit: usize) -> Result<Vec<u8>> {
        let relative = self.staged_file(staged, name)?;
        let file = self.root.open(&relative, OFlags::RDONLY, false)?;
        let mut bytes = Vec::new();
        let bound = (limit as u64).checked_add(1).ok_or_else(invalid)?;
        file.take(bound).read_to_end(&mut bytes).map_err(|_| unavailable())?;
        if bytes.is_empty() || bytes.len() > limit {
            return Err(invalid());
        }
        Ok(bytes)
    }

    pub fn install_base_view(&self, install: BaseViewInstall<'_>) -> Result<()> {
        let base_view = self.base_view_write_lock()?;
        let result = self.install_base_view_locked(install);
        flock(&base_view, FlockOperation::Unlock).map_err(|_| unavailable())?;
        result
    }

    fn install_base_view_locked(&self, install: BaseViewInstall<'_>) -> Result<()> {
        let BaseViewInstall {
            data_dir,
            staged,
            manifest_digest,
            manifest_bytes,
            kernel_digest,
            kernel_bytes,
            disk_digest,
            disk_bytes,
        } = install;
        if !self.data.matches_path(data_dir)? || !staged.starts_with(&self.root.path) {
            return Err(invalid());
        }
        let staged_relative = staged.strip_prefix(&self.root.path).map_err(|_| invalid())?;
        self.root.directory(staged_relative, false)?;
        let manifest_relative = staged_relative.join(BASE_MANIFEST_FILE);
        let kernel_relative = staged_relative.join(BASE_KERNEL_FILE);
        let disk_relative = staged_relative.join(BASE_DISK_FILE);
        self.root.verify(&manifest_relative, manifest_digest, manifest_bytes)?;
        self.root.verify(&kernel_relative, kernel_digest, kernel_bytes)?;
        self.root.verify(&disk_relative, disk_digest, disk_bytes)?;
        let disk = self.root.path(&disk_relative)?;
        self.install(
            InstalledGuestLayer {
                name: "base".to_owned(),
                sha256: disk_digest.to_owned(),
                bytes: disk_bytes,
                nixpkgs_revision: None,
            },
            &disk,
        )?;
        let existing = match self.data.directory(Path::new(GUEST_DIRECTORY), false) {
            Ok(_) => true,
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::GuestLayerUnavailable, ..
            }) => false,
            Err(error) => return Err(error),
        };
        let temporary = self.data.temporary_directory()?;
        let temporary_name = temporary.as_os_str();
        self.data.copy_from_verified(
            &self.root,
            &manifest_relative,
            &Path::new(temporary_name).join(BASE_MANIFEST_FILE),
            manifest_digest,
            manifest_bytes,
            PRIVATE_FILE_MODE,
        )?;
        self.data.copy_from_verified(
            &self.root,
            &kernel_relative,
            &Path::new(temporary_name).join(BASE_KERNEL_FILE),
            kernel_digest,
            kernel_bytes,
            PRIVATE_FILE_MODE,
        )?;
        let object_relative = Path::new(OBJECT_DIRECTORY).join(disk_digest);
        self.data.copy_from_verified(
            &self.root,
            &object_relative,
            &Path::new(temporary_name).join(BASE_DISK_FILE),
            disk_digest,
            disk_bytes,
            GUEST_DISK_MODE,
        )?;
        if existing {
            self.data.rename(
                Path::new(temporary_name),
                Path::new(GUEST_DIRECTORY),
                RenameFlags::EXCHANGE,
            )?;
            self.data.remove_tree(&temporary)?;
        } else {
            self.data.rename(
                Path::new(temporary_name),
                Path::new(GUEST_DIRECTORY),
                RenameFlags::NOREPLACE,
            )?;
        }
        Ok(())
    }

    pub fn installed(&self) -> Result<Vec<InstalledGuestLayer>> {
        Ok(self.read_index()?.layers)
    }

    pub fn snapshot_lease(&self) -> Result<GuestLayerLease> {
        Ok(GuestLayerLease { _file: self.shared_lock()? })
    }

    fn read_index(&self) -> Result<InstalledIndex> {
        let current = self.root.file_exists(Path::new(INDEX_FILE))?;
        let path = if current { INDEX_FILE } else { LEGACY_INDEX_FILE };
        if !self.root.file_exists(Path::new(path))? {
            return Ok(InstalledIndex {
                version: CACHE_VERSION,
                layers: Vec::new(),
                active_user: None,
            });
        }
        let file = self.root.open(Path::new(path), OFlags::RDONLY, false)?;
        let size = file.metadata().map_err(|_| invalid())?.len();
        if size == 0 || size > MAX_INDEX_BYTES {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        file.take(MAX_INDEX_BYTES + 1).read_to_end(&mut bytes).map_err(|_| invalid())?;
        if bytes.len() as u64 != size {
            return Err(invalid());
        }
        let index: InstalledIndex = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if index.version != if current { CACHE_VERSION } else { LEGACY_CACHE_VERSION }
            || index.layers.len() > LAYER_NAMES.len() + MAX_USER_LAYERS
        {
            return Err(invalid());
        }
        let mut seen = HashSet::new();
        for layer in &index.layers {
            validate(layer)?;
            if !seen.insert(&layer.name) {
                return Err(invalid());
            }
        }
        if current {
            if let Some(active) = &index.active_user {
                validate(active)?;
                if !active.name.starts_with(USER_LAYER_PREFIX) {
                    return Err(invalid());
                }
            }
            return Ok(index);
        }
        let active_user = if let Some(active) = self.pinned_active_user()? {
            Some(InstalledGuestLayer {
                name: format!("{USER_LAYER_PREFIX}{}", active.name),
                sha256: active.sha256,
                bytes: active.bytes,
                nixpkgs_revision: None,
            })
        } else if let Some(name) = self.legacy_active_user_name()? {
            let key = format!("{USER_LAYER_PREFIX}{name}");
            Some(
                index
                    .layers
                    .iter()
                    .find(|layer| layer.name == key)
                    .ok_or_else(unavailable)?
                    .clone(),
            )
        } else {
            None
        };
        Ok(InstalledIndex { version: CACHE_VERSION, layers: index.layers, active_user })
    }

    pub fn object_path(&self, digest: &str) -> Result<PathBuf> {
        if !valid_digest(digest) {
            return Err(invalid());
        }
        self.root.directory(Path::new(OBJECT_DIRECTORY), true)?;
        self.root.path(&Path::new(OBJECT_DIRECTORY).join(digest))
    }

    pub fn object_exists(&self, digest: &str) -> Result<bool> {
        if !valid_digest(digest) {
            return Err(invalid());
        }
        self.root.directory(Path::new(OBJECT_DIRECTORY), true)?;
        self.root.file_exists(&Path::new(OBJECT_DIRECTORY).join(digest))
    }

    pub fn base_view_manifest(&self, limit: usize) -> Result<Option<Vec<u8>>> {
        let relative = Path::new(GUEST_DIRECTORY).join(BASE_MANIFEST_FILE);
        let file = match self.data.open(&relative, OFlags::RDONLY, false) {
            Ok(file) => file,
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::GuestLayerUnavailable, ..
            }) => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        let bound = (limit as u64).checked_add(1).ok_or_else(invalid)?;
        file.take(bound).read_to_end(&mut bytes).map_err(|_| unavailable())?;
        if bytes.is_empty() || bytes.len() > limit {
            return Err(invalid());
        }
        Ok(Some(bytes))
    }

    pub fn verify_base_view(
        &self,
        kernel_digest: &str,
        kernel_bytes: u64,
        disk_digest: &str,
        disk_bytes: u64,
    ) -> Result<()> {
        let kernel = Path::new(GUEST_DIRECTORY).join(BASE_KERNEL_FILE);
        self.data.verify(&kernel, kernel_digest, kernel_bytes)?;
        self.data.verify_guest_disk(
            &Path::new(GUEST_DIRECTORY).join(BASE_DISK_FILE),
            disk_digest,
            disk_bytes,
        )
    }

    pub fn install_base_from_view(&self, disk_digest: &str, disk_bytes: u64) -> Result<()> {
        let source = self.data.path(&Path::new(GUEST_DIRECTORY).join(BASE_DISK_FILE))?;
        self.install(
            InstalledGuestLayer {
                name: "base".to_owned(),
                sha256: disk_digest.to_owned(),
                bytes: disk_bytes,
                nixpkgs_revision: None,
            },
            &source,
        )?;
        Ok(())
    }

    pub fn lease_object(&self, digest: &str) -> Result<GuestLayerLease> {
        let relative = Path::new(OBJECT_DIRECTORY).join(digest);
        let file = self.root.open(&relative, OFlags::RDONLY, false)?;
        match flock(&file, FlockOperation::NonBlockingLockShared) {
            Ok(()) => {}
            Err(rustix::io::Errno::AGAIN) => return Err(layer_in_use()),
            Err(_) => return Err(unavailable()),
        }
        if !self.root.matches_file(&relative, &file)? {
            return Err(unavailable());
        }
        Ok(GuestLayerLease { _file: file })
    }

    pub fn lease_base_view(&self) -> Result<GuestLayerLease> {
        let file =
            self.root.open(Path::new(BASE_VIEW_LOCK_FILE), OFlags::RDWR | OFlags::CREATE, false)?;
        flock(&file, FlockOperation::LockShared).map_err(|_| unavailable())?;
        Ok(GuestLayerLease { _file: file })
    }

    fn base_view_write_lock(&self) -> Result<File> {
        let file =
            self.root.open(Path::new(BASE_VIEW_LOCK_FILE), OFlags::RDWR | OFlags::CREATE, false)?;
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => Ok(file),
            Err(rustix::io::Errno::AGAIN) => Err(base_view_in_use()),
            Err(_) => Err(unavailable()),
        }
    }

    fn records_layer(&self, name: &str, digest: &str, bytes: u64) -> Result<bool> {
        Ok(self
            .installed()?
            .iter()
            .any(|layer| layer.name == name && layer.sha256 == digest && layer.bytes == bytes))
    }

    pub fn layer_on_disk(&self, name: &str, digest: &str, bytes: u64) -> Result<bool> {
        if !self.records_layer(name, digest, bytes)? {
            return Ok(false);
        }
        match std::fs::symlink_metadata(self.object_path(digest)?) {
            Ok(file) => Ok(file.is_file() && file.len() == bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(unavailable()),
        }
    }

    pub fn verified_layer(&self, name: &str, digest: &str, bytes: u64) -> Result<Option<PathBuf>> {
        if !valid_layer_name(name) || !valid_digest(digest) || bytes == 0 {
            return Err(invalid());
        }
        if !self.records_layer(name, digest, bytes)? {
            return Ok(None);
        }
        let path = self.object_path(digest)?;
        match self.root.verify_guest_disk(&Path::new(OBJECT_DIRECTORY).join(digest), digest, bytes)
        {
            Ok(()) => Ok(Some(path)),
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::GuestLayerUnavailable | MicroVmRefusal::InvalidGuestDigest,
                ..
            }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn verified_object(&self, digest: &str, bytes: u64) -> Result<Option<PathBuf>> {
        if !valid_digest(digest) || bytes == 0 {
            return Err(invalid());
        }
        let relative = Path::new(OBJECT_DIRECTORY).join(digest);
        match self.root.verify_guest_disk(&relative, digest, bytes) {
            Ok(()) => self.object_path(digest).map(Some),
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::GuestLayerUnavailable | MicroVmRefusal::InvalidGuestDigest,
                ..
            }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn install(&self, layer: InstalledGuestLayer, source: &Path) -> Result<PathBuf> {
        let _lock = self.exclusive_lock()?;
        self.install_locked(layer, source, false)
    }

    pub fn install_and_activate_user(
        &self,
        name: &str,
        layer: InstalledGuestLayer,
        source: &Path,
    ) -> Result<PathBuf> {
        if !shared_types::user_guest_layer::valid_name(name)
            || layer.name != format!("{USER_LAYER_PREFIX}{name}")
        {
            return Err(invalid());
        }
        let _operation = self.operation_lock(FlockOperation::LockShared)?;
        let _lock = self.exclusive_lock()?;
        self.install_locked(layer, source, true)
    }

    fn install_locked(
        &self,
        layer: InstalledGuestLayer,
        source: &Path,
        activate: bool,
    ) -> Result<PathBuf> {
        validate(&layer)?;
        let mut input = if let Ok(relative) = source.strip_prefix(&self.root.path) {
            self.root.open(relative, OFlags::RDONLY, false)?
        } else if let Ok(relative) = source.strip_prefix(&self.data.path) {
            self.data.open(relative, OFlags::RDONLY, false)?
        } else {
            open_source_file(source)?
        };
        let destination = self.object_path(&layer.sha256)?;
        self.place_object(&layer.sha256, layer.bytes, &mut input)?;
        let mut installed = self.installed()?;
        installed.retain(|existing| existing.name != layer.name);
        installed.push(layer.clone());
        if installed.len() > LAYER_NAMES.len() + MAX_USER_LAYERS {
            return Err(invalid());
        }
        if activate {
            self.write_index_state(&installed, Some(layer))?;
        } else {
            self.write_index(&installed)?;
        }
        Ok(destination)
    }

    fn place_object(&self, digest: &str, bytes: u64, input: &mut File) -> Result<()> {
        verify_open_file(input, digest, bytes)?;
        self.root.directory(Path::new(OBJECT_DIRECTORY), true)?;
        let relative = Path::new(OBJECT_DIRECTORY).join(digest);
        let existing = self.root.file_exists(&relative)?;
        let existing_file = if existing {
            match self.root.verify_guest_disk(&relative, digest, bytes) {
                Ok(()) => None,
                Err(Error::MicroVmRefused {
                    reason: MicroVmRefusal::InvalidGuestDigest, ..
                }) => {
                    let file = self.root.open(&relative, OFlags::RDONLY, false)?;
                    flock(&file, FlockOperation::NonBlockingLockExclusive)
                        .map_err(|_| unavailable())?;
                    if !self.root.matches_file(&relative, &file)? {
                        return Err(invalid());
                    }
                    Some(file)
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        if !existing || existing_file.is_some() {
            let (mut temporary, temporary_relative) =
                self.root.temporary_file(Path::new(OBJECT_DIRECTORY))?;
            copy_pinned_verified(input, &mut temporary, digest, bytes)?;
            fchmod(&temporary, GUEST_DISK_MODE).map_err(|_| unavailable())?;
            temporary.sync_all().map_err(|_| unwritable())?;
            let flags = if existing { RenameFlags::empty() } else { RenameFlags::NOREPLACE };
            self.root.rename(&temporary_relative, &relative, flags)?;
        }
        drop(existing_file);
        Ok(())
    }

    pub fn installed_user(&self) -> Result<Vec<InstalledGuestLayer>> {
        Ok(self
            .installed()?
            .into_iter()
            .filter(|layer| layer.name.starts_with(USER_LAYER_PREFIX))
            .collect())
    }

    pub fn active_user_layer(&self) -> Result<Option<InstalledGuestLayer>> {
        let _lock = self.shared_lock()?;
        Ok(self.read_index()?.active_user)
    }

    fn legacy_active_user_name(&self) -> Result<Option<String>> {
        let file = match self.root.open(Path::new(ACTIVE_USER_LAYER_FILE), OFlags::RDONLY, false) {
            Ok(file) => file,
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::GuestLayerUnavailable, ..
            }) => return Ok(None),
            Err(error) => return Err(error),
        };
        let size = file.metadata().map_err(|_| unavailable())?.len();
        if size == 0 || size > shared_types::user_guest_layer::MAX_NAME_BYTES as u64 {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        file.take((shared_types::user_guest_layer::MAX_NAME_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| unavailable())?;
        if bytes.len() as u64 != size {
            return Err(invalid());
        }
        let name = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
        if !shared_types::user_guest_layer::valid_name(name) {
            return Err(invalid());
        }
        Ok(Some(name.to_owned()))
    }

    fn pinned_active_user(&self) -> Result<Option<ActiveUserLayer>> {
        if !self.root.file_exists(Path::new(ACTIVE_USER_LAYER_PIN_FILE))? {
            return Ok(None);
        }
        let file = self.root.open(Path::new(ACTIVE_USER_LAYER_PIN_FILE), OFlags::RDONLY, false)?;
        let size = file.metadata().map_err(|_| unavailable())?.len();
        if size == 0 || size > MAX_INDEX_BYTES {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        file.take(MAX_INDEX_BYTES + 1).read_to_end(&mut bytes).map_err(|_| unavailable())?;
        if bytes.len() as u64 != size {
            return Err(invalid());
        }
        let active: ActiveUserLayer = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if active.version != LEGACY_CACHE_VERSION
            || !shared_types::user_guest_layer::valid_name(&active.name)
            || !valid_digest(&active.sha256)
            || active.bytes == 0
        {
            return Err(invalid());
        }
        Ok(Some(active))
    }

    pub fn activate_user(&self, name: &str) -> Result<()> {
        if !shared_types::user_guest_layer::valid_name(name) {
            return Err(invalid());
        }
        let _operation = self.operation_lock(FlockOperation::LockShared)?;
        let _lock = self.exclusive_lock()?;
        let key = format!("{USER_LAYER_PREFIX}{name}");
        let layer = self
            .installed()?
            .into_iter()
            .find(|layer| layer.name == key)
            .ok_or_else(unavailable)?;
        if self.verified_object(&layer.sha256, layer.bytes)?.is_none() {
            return Err(unavailable());
        }
        self.write_index_state(&self.installed()?, Some(layer))
    }

    pub fn remove_user(&self, name: &str) -> Result<()> {
        if !shared_types::user_guest_layer::valid_name(name) {
            return Err(invalid());
        }
        let _operation = self.operation_lock(FlockOperation::LockExclusive)?;
        let _lock = self.exclusive_lock()?;
        let key = format!("{USER_LAYER_PREFIX}{name}");
        let mut installed = self.installed()?;
        let layer = installed.iter().find(|layer| layer.name == key).ok_or_else(unavailable)?;
        let mut object_locks = Vec::new();
        if let Some(lock) = self.object_removal_lock(&layer.sha256)? {
            object_locks.push((layer.sha256.clone(), lock));
        }
        let active = self.read_index()?.active_user;
        match active.as_ref() {
            Some(active) if active.name == key && active.sha256 != layer.sha256 => {
                if let Some(lock) = self.object_removal_lock(&active.sha256)? {
                    object_locks.push((active.sha256.clone(), lock));
                }
            }
            _ => {}
        }
        let count = installed.len();
        installed.retain(|layer| layer.name != key);
        if installed.len() == count {
            return Err(unavailable());
        }
        let active = active.filter(|layer| layer.name != key);
        self.write_index_state(&installed, active)?;
        self.prune_unlocked(&mut |_, _| Ok(()), &object_locks)?;
        Ok(())
    }

    pub fn prune(&self) -> Result<usize> {
        self.prune_with_progress(|_, _| Ok(()))
    }

    pub fn prune_with_progress(
        &self,
        mut progress: impl FnMut(u32, u32) -> Result<()>,
    ) -> Result<usize> {
        let _operation = self.operation_lock(FlockOperation::LockExclusive)?;
        let _lock = self.exclusive_lock()?;
        self.reclaim_abandoned_imports()?;
        self.remove_partial_downloads()?;
        self.prune_unlocked(&mut progress, &[])
    }

    fn remove_partial_downloads(&self) -> Result<()> {
        if self.root.path_exists(Path::new(STAGING_DIRECTORY))? {
            self.root.remove_tree(Path::new(STAGING_DIRECTORY))?;
        }
        Ok(())
    }

    fn prune_unlocked(
        &self,
        progress: &mut impl FnMut(u32, u32) -> Result<()>,
        held_objects: &[(String, File)],
    ) -> Result<usize> {
        let installed = self.installed()?;
        let active = self.read_index()?.active_user;
        let mut referenced: HashSet<_> =
            installed.iter().map(|layer| layer.sha256.as_str()).collect();
        if let Some(active) = active.as_ref() {
            referenced.insert(active.sha256.as_str());
        }
        let images = self.preview_digests()?;
        referenced.extend(images.iter().map(String::as_str));
        match self.root.directory(Path::new(OBJECT_DIRECTORY), false) {
            Ok(_) => {}
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::GuestLayerUnavailable, ..
            }) => {
                progress(0, 0)?;
                return Ok(0);
            }
            Err(error) => return Err(error),
        }
        let entries = self.root.entries(Path::new(OBJECT_DIRECTORY))?;
        let mut candidates = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|_| unavailable())?;
            let name = entry.file_name().to_str().map_err(|_| invalid())?.to_owned();
            if valid_digest(&name) && !referenced.contains(name.as_str()) {
                candidates.push(name);
            }
        }
        let total = u32::try_from(candidates.len()).map_err(|_| invalid())?;
        progress(0, total)?;
        let mut removed = 0;
        for (index, name) in candidates.iter().enumerate() {
            if !self.root.file_exists(&Path::new(OBJECT_DIRECTORY).join(name))? {
                return Err(unavailable());
            }
            let relative = Path::new(OBJECT_DIRECTORY).join(name);
            let file = self.root.open(&relative, OFlags::RDONLY, false)?;
            if let Some((_, held)) = held_objects.iter().find(|(digest, _)| digest == name) {
                if !self.root.matches_file(&relative, held)? {
                    return Err(invalid());
                }
            } else {
                match flock(&file, FlockOperation::NonBlockingLockExclusive) {
                    Ok(()) => {}
                    Err(error) if error == rustix::io::Errno::AGAIN => {
                        progress(u32::try_from(index + 1).map_err(|_| invalid())?, total)?;
                        continue;
                    }
                    Err(_) => return Err(unavailable()),
                }
            }
            if !self.root.matches_file(&relative, &file)? {
                return Err(invalid());
            }
            self.root.remove_file(&relative)?;
            removed += 1;
            progress(u32::try_from(index + 1).map_err(|_| invalid())?, total)?;
        }
        Ok(removed)
    }

    pub fn remove(&self, name: &str) -> Result<usize> {
        if !LAYER_NAMES.contains(&name) {
            return Err(invalid());
        }
        let _operation = self.operation_lock(FlockOperation::LockExclusive)?;
        let _lock = self.exclusive_lock()?;
        let mut object_locks = Vec::new();
        self.remove_unlocked(name, &mut object_locks)
    }

    pub fn remove_and_prune(&self, name: &str) -> Result<usize> {
        if !LAYER_NAMES.contains(&name) {
            return Err(invalid());
        }
        let _operation = self.operation_lock(FlockOperation::LockExclusive)?;
        let _lock = self.exclusive_lock()?;
        let mut object_locks = Vec::new();
        let removed = self.remove_unlocked(name, &mut object_locks)?;
        self.prune_unlocked(&mut |_, _| Ok(()), &object_locks)?;
        Ok(removed)
    }

    fn remove_unlocked(&self, name: &str, object_locks: &mut Vec<(String, File)>) -> Result<usize> {
        let base_view = if name == "base" { Some(self.base_view_write_lock()?) } else { None };
        let mut installed = self.installed()?;
        let previous = installed.len();
        for layer in installed.iter().filter(|layer| layer.name == name) {
            if let Some(lock) = self.object_removal_lock(&layer.sha256)? {
                object_locks.push((layer.sha256.clone(), lock));
            }
        }
        installed.retain(|layer| layer.name != name);
        if name == "base" {
            self.remove_base_view()?;
        }
        if installed.len() != previous {
            self.write_index(&installed)?;
        }
        if let Some(base_view) = base_view {
            flock(&base_view, FlockOperation::Unlock).map_err(|_| unavailable())?;
        }
        Ok(previous - installed.len())
    }

    pub fn remove_all(&self) -> Result<usize> {
        let _operation = self.operation_lock(FlockOperation::LockExclusive)?;
        let _lock = self.exclusive_lock()?;
        let base_view_lock = match self.base_view_write_lock() {
            Ok(lock) => Some(lock),
            Err(Error::MicroVmRefused { reason: MicroVmRefusal::GuestBaseViewInUse, .. }) => None,
            Err(error) => return Err(error),
        };
        let installed = self.installed()?;
        let mut retained = Vec::new();
        let mut object_locks = Vec::new();
        let mut removable_digests = HashSet::new();
        let mut leased_digests = HashSet::new();
        for layer in &installed {
            if layer.name.starts_with(USER_LAYER_PREFIX) {
                retained.push(layer.clone());
                continue;
            }
            if layer.name == "base" && base_view_lock.is_none() {
                retained.push(layer.clone());
                continue;
            }
            if leased_digests.contains(&layer.sha256) {
                retained.push(layer.clone());
                continue;
            }
            if removable_digests.contains(&layer.sha256) {
                continue;
            }
            match self.object_removal_lock(&layer.sha256) {
                Ok(lock) => {
                    if let Some(lock) = lock {
                        object_locks.push((layer.sha256.clone(), lock));
                    }
                    removable_digests.insert(layer.sha256.clone());
                }
                Err(Error::MicroVmRefused { reason: MicroVmRefusal::GuestLayerInUse, .. }) => {
                    leased_digests.insert(layer.sha256.clone());
                    retained.push(layer.clone());
                }
                Err(error) => return Err(error),
            }
        }
        if base_view_lock.is_some() && !retained.iter().any(|layer| layer.name == "base") {
            self.remove_base_view()?;
        }
        if retained.len() != installed.len() {
            self.write_index(&retained)?;
        }
        self.forget_preview_images()?;
        self.prune_unlocked(&mut |_, _| Ok(()), &object_locks)?;
        match self.root.directory(Path::new(STAGING_DIRECTORY), false) {
            Ok(_) => self.root.remove_tree(Path::new(STAGING_DIRECTORY))?,
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::GuestLayerUnavailable, ..
            }) => {}
            Err(error) => return Err(error),
        }
        if !leased_digests.is_empty() {
            return Err(layer_in_use());
        }
        if base_view_lock.is_none() {
            return Err(base_view_in_use());
        }
        Ok(installed.len() - retained.len())
    }

    fn object_removal_lock(&self, digest: &str) -> Result<Option<File>> {
        let relative = Path::new(OBJECT_DIRECTORY).join(digest);
        let file = match self.root.open(&relative, OFlags::RDONLY, false) {
            Ok(file) => file,
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::GuestLayerUnavailable, ..
            }) => return Ok(None),
            Err(error) => return Err(error),
        };
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {}
            Err(rustix::io::Errno::AGAIN) => return Err(layer_in_use()),
            Err(_) => return Err(unavailable()),
        }
        if !self.root.matches_file(&relative, &file)? {
            return Err(invalid());
        }
        Ok(Some(file))
    }

    fn remove_base_view(&self) -> Result<()> {
        match self.data.directory(Path::new(GUEST_DIRECTORY), false) {
            Ok(_) => self.data.remove_tree(Path::new(GUEST_DIRECTORY)),
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::GuestLayerUnavailable, ..
            }) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn exclusive_lock(&self) -> Result<File> {
        let file = self.root.open(Path::new(LOCK_FILE), OFlags::RDWR | OFlags::CREATE, false)?;
        flock(&file, FlockOperation::LockExclusive).map_err(|_| unavailable())?;
        Ok(file)
    }

    fn shared_lock(&self) -> Result<File> {
        let file = self.root.open(Path::new(LOCK_FILE), OFlags::RDWR | OFlags::CREATE, false)?;
        flock(&file, FlockOperation::LockShared).map_err(|_| unavailable())?;
        Ok(file)
    }

    fn write_index(&self, layers: &[InstalledGuestLayer]) -> Result<()> {
        self.write_index_state(layers, self.read_index()?.active_user)
    }

    fn write_index_state(
        &self,
        layers: &[InstalledGuestLayer],
        active_user: Option<InstalledGuestLayer>,
    ) -> Result<()> {
        let bytes = serde_json::to_vec(&InstalledIndex {
            version: CACHE_VERSION,
            layers: layers.to_vec(),
            active_user,
        })
        .map_err(|_| invalid())?;
        if bytes.len() as u64 > MAX_INDEX_BYTES {
            return Err(invalid());
        }
        let (mut temporary, temporary_relative) = self.root.temporary_file(Path::new(""))?;
        temporary.write_all(&bytes).map_err(|_| unwritable())?;
        temporary.sync_all().map_err(|_| unwritable())?;
        self.root.rename(&temporary_relative, Path::new(INDEX_FILE), RenameFlags::empty())?;
        Ok(())
    }
}

fn validate(layer: &InstalledGuestLayer) -> Result<()> {
    if !valid_layer_name(&layer.name) || !valid_digest(&layer.sha256) || layer.bytes == 0 {
        return Err(invalid());
    }
    if layer.nixpkgs_revision.as_deref().is_some_and(|revision| {
        revision.len() != NIXPKGS_REVISION_BYTES
            || !revision.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    }) {
        return Err(invalid());
    }
    Ok(())
}

fn valid_layer_name(name: &str) -> bool {
    LAYER_NAMES.contains(&name)
        || name
            .strip_prefix(USER_LAYER_PREFIX)
            .is_some_and(shared_types::user_guest_layer::valid_name)
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == SHA256_HEX_BYTES
        && digest.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn open_source_file(path: &Path) -> Result<File> {
    match open(path, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map(File::from)
    {
        Ok(file) => Ok(file),
        Err(error) if error == rustix::io::Errno::NOENT => Err(unavailable()),
        Err(_) => Err(invalid()),
    }
}

fn verify_open_file(file: &mut File, expected: &str, bytes: u64) -> Result<()> {
    let metadata = file.metadata().map_err(|_| invalid())?;
    if bytes == 0 || !metadata.is_file() || metadata.len() != bytes {
        return Err(invalid());
    }
    let actual = read_bounded_sha256(file, bytes, bytes).map_err(|_| invalid())?;
    if actual.hex_digest() != expected {
        return Err(invalid());
    }
    Ok(())
}

fn copy_pinned_verified(
    input: &mut File,
    output: &mut File,
    digest: &str,
    bytes: u64,
) -> Result<()> {
    input.seek(SeekFrom::Start(0)).map_err(|_| unavailable())?;
    let mut bounded = input.take(bytes.checked_add(1).ok_or_else(invalid)?);
    let mut buffer = [0_u8; HASH_BUFFER_BYTES];
    let mut copied = 0_u64;
    loop {
        let count = bounded.read(&mut buffer).map_err(|_| unavailable())?;
        if count == 0 {
            break;
        }
        copied = copied.checked_add(count as u64).ok_or_else(invalid)?;
        if copied > bytes {
            return Err(invalid());
        }
        output.write_all(&buffer[..count]).map_err(|_| unwritable())?;
    }
    if copied != bytes {
        return Err(invalid());
    }
    output.sync_all().map_err(|_| unwritable())?;
    output.seek(SeekFrom::Start(0)).map_err(|_| unavailable())?;
    verify_open_file(output, digest, bytes)
}

fn open_directory_component(directory: &File, name: &OsStr, create: bool) -> Result<File> {
    let open_existing = || {
        openat(
            directory,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
    };
    match open_existing() {
        Ok(next) => Ok(File::from(next)),
        Err(rustix::io::Errno::NOENT) if create => {
            mkdirat(directory, name, PRIVATE_DIRECTORY_MODE).map_err(|_| unavailable())?;
            open_existing().map(File::from).map_err(|_| invalid())
        }
        Err(rustix::io::Errno::NOENT) => Err(unavailable()),
        Err(_) => Err(invalid()),
    }
}

fn invalid() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::InvalidGuestDigest,
    }
}

fn unavailable() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestLayerUnavailable,
    }
}

fn unwritable() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestLayerFetchFailed(GuestFetchFailure::StagingWrite),
    }
}

fn base_view_in_use() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestBaseViewInUse,
    }
}

fn layer_in_use() -> Error {
    Error::MicroVmRefused { stage: MicroVmStage::Artifact, reason: MicroVmRefusal::GuestLayerInUse }
}
