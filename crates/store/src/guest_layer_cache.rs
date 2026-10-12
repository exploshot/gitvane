use rustix::fs::{
    AtFlags, Dir, FileType, FlockOperation, Mode, OFlags, RenameFlags, flock, mkdirat, open,
    openat, renameat_with, statat, unlinkat,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

const CACHE_DIRECTORY: &str = "guest-layers";
const GUEST_DIRECTORY: &str = "guest-image";
const BASE_MANIFEST_FILE: &str = "manifest.json";
const BASE_KERNEL_FILE: &str = "kernel";
const BASE_DISK_FILE: &str = "rootfs.squashfs";
const OBJECT_DIRECTORY: &str = "sha256";
const STAGING_DIRECTORY: &str = ".partial";
const STAGING_LOCK_DIRECTORY: &str = ".locks";
const INDEX_FILE: &str = "installed-v1.json";
const LOCK_FILE: &str = ".guest-layers.lock";
const PRIVATE_FILE_MODE: u32 = 0o600;
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const CACHE_VERSION: u32 = 1;
const MAX_INDEX_BYTES: u64 = 1024 * 1024;
const HASH_BUFFER_BYTES: usize = 64 * 1024;
const SHA256_HEX_BYTES: usize = 64;
const TEMP_NAME_BYTES: usize = 16;
const LAYER_NAMES: [&str; 4] = ["base", "codex", "claude-code", "rust-toolchain"];
const STAGED_FILES: [&str; 5] =
    ["kernel", "rootfs.squashfs", "layer.squashfs", "manifest.json", "size-report.json"];
#[cfg(target_os = "macos")]
const MACOS_VAR_ALIAS: &str = "/var";
#[cfg(target_os = "macos")]
const MACOS_VAR_ROOT: &str = "/private/var";
#[cfg(target_os = "macos")]
const MACOS_TMP_ALIAS: &str = "/tmp";
#[cfg(target_os = "macos")]
const MACOS_TMP_ROOT: &str = "/private/tmp";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstalledGuestLayer {
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Serialize, Deserialize)]
struct InstalledIndex {
    version: u32,
    layers: Vec<InstalledGuestLayer>,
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
            let next = match openat(
                &directory,
                name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            ) {
                Ok(next) => File::from(next),
                Err(rustix::io::Errno::NOENT) if create => {
                    mkdirat(&directory, name, Mode::from_bits_truncate(PRIVATE_DIRECTORY_MODE))
                        .map_err(|_| unavailable())?;
                    File::from(
                        openat(
                            &directory,
                            name,
                            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                            Mode::empty(),
                        )
                        .map_err(|_| invalid())?,
                    )
                }
                Err(rustix::io::Errno::NOENT) => return Err(unavailable()),
                Err(_) => return Err(invalid()),
            };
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
            let next = match openat(
                &directory,
                name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            ) {
                Ok(next) => File::from(next),
                Err(rustix::io::Errno::NOENT) if create => {
                    mkdirat(&directory, name, Mode::from_bits_truncate(PRIVATE_DIRECTORY_MODE))
                        .map_err(|_| unavailable())?;
                    File::from(
                        openat(
                            &directory,
                            name,
                            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                            Mode::empty(),
                        )
                        .map_err(|_| invalid())?,
                    )
                }
                Err(rustix::io::Errno::NOENT) => return Err(unavailable()),
                Err(_) => return Err(invalid()),
            };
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
        mkdirat(&self.directory, name.as_str(), Mode::from_bits_truncate(PRIVATE_DIRECTORY_MODE))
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
    ) -> Result<()> {
        let mut input = source.open(from, OFlags::RDONLY, false)?;
        verify_open_file(&mut input, digest, bytes)?;
        let mut output = self.open(to, OFlags::RDWR | OFlags::CREATE | OFlags::EXCL, false)?;
        copy_pinned_verified(&mut input, &mut output, digest, bytes)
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
    let file = File::from(
        openat(
            directory,
            name,
            flags | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_bits_truncate(PRIVATE_FILE_MODE),
        )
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
    let opened = file.metadata().map_err(|_| unavailable())?;
    Ok(FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
        && stat.st_dev as u64 == opened.dev()
        && stat.st_ino as u64 == opened.ino())
}

pub struct GuestLayerLease {
    _file: File,
}

pub struct GuestLayerStaging {
    path: PathBuf,
    directory: File,
    _lock: File,
}

impl GuestLayerStaging {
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
                let length = stat.st_size as u64;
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

    pub fn clear_staging(&self, artifact_digest: &str) -> Result<()> {
        if !valid_digest(artifact_digest) {
            return Err(invalid());
        }
        self.root.remove_tree(&Path::new(STAGING_DIRECTORY).join(artifact_digest))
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

    pub fn install_base_view(
        &self,
        data_dir: &Path,
        staged: &Path,
        manifest_digest: &str,
        manifest_bytes: u64,
        kernel_digest: &str,
        kernel_bytes: u64,
        disk_digest: &str,
        disk_bytes: u64,
    ) -> Result<()> {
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
        )?;
        self.data.copy_from_verified(
            &self.root,
            &kernel_relative,
            &Path::new(temporary_name).join(BASE_KERNEL_FILE),
            kernel_digest,
            kernel_bytes,
        )?;
        let object_relative = Path::new(OBJECT_DIRECTORY).join(disk_digest);
        self.data.copy_from_verified(
            &self.root,
            &object_relative,
            &Path::new(temporary_name).join(BASE_DISK_FILE),
            disk_digest,
            disk_bytes,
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
        if !self.root.file_exists(Path::new(INDEX_FILE))? {
            return Ok(Vec::new());
        }
        let file = self.root.open(Path::new(INDEX_FILE), OFlags::RDONLY, false)?;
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
        if index.version != CACHE_VERSION || index.layers.len() > LAYER_NAMES.len() {
            return Err(invalid());
        }
        let mut seen = HashSet::new();
        for layer in &index.layers {
            validate(layer)?;
            if !seen.insert(&layer.name) {
                return Err(invalid());
            }
        }
        Ok(index.layers)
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
        self.data.verify(&Path::new(GUEST_DIRECTORY).join(BASE_DISK_FILE), disk_digest, disk_bytes)
    }

    pub fn install_base_from_view(&self, disk_digest: &str, disk_bytes: u64) -> Result<()> {
        let source = self.data.path(&Path::new(GUEST_DIRECTORY).join(BASE_DISK_FILE))?;
        self.install(
            InstalledGuestLayer {
                name: "base".to_owned(),
                sha256: disk_digest.to_owned(),
                bytes: disk_bytes,
            },
            &source,
        )?;
        Ok(())
    }

    pub fn lease_object(&self, digest: &str) -> Result<GuestLayerLease> {
        let relative = Path::new(OBJECT_DIRECTORY).join(digest);
        let file = self.root.open(&relative, OFlags::RDONLY, false)?;
        flock(&file, FlockOperation::LockShared).map_err(|_| unavailable())?;
        if !self.root.matches_file(&relative, &file)? {
            return Err(unavailable());
        }
        Ok(GuestLayerLease { _file: file })
    }

    pub fn verified_layer(&self, name: &str, digest: &str, bytes: u64) -> Result<Option<PathBuf>> {
        if !LAYER_NAMES.contains(&name) || !valid_digest(digest) || bytes == 0 {
            return Err(invalid());
        }
        let installed = self.installed()?;
        if !installed
            .iter()
            .any(|layer| layer.name == name && layer.sha256 == digest && layer.bytes == bytes)
        {
            return Ok(None);
        }
        let path = self.object_path(digest)?;
        match self.root.verify(&Path::new(OBJECT_DIRECTORY).join(digest), digest, bytes) {
            Ok(()) => Ok(Some(path)),
            Err(error)
                if matches!(
                    error,
                    Error::MicroVmRefused {
                        reason: MicroVmRefusal::GuestLayerUnavailable
                            | MicroVmRefusal::InvalidGuestDigest,
                        ..
                    }
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub fn install(&self, layer: InstalledGuestLayer, source: &Path) -> Result<PathBuf> {
        let _lock = self.exclusive_lock()?;
        validate(&layer)?;
        let mut input = if let Ok(relative) = source.strip_prefix(&self.root.path) {
            self.root.open(relative, OFlags::RDONLY, false)?
        } else if let Ok(relative) = source.strip_prefix(&self.data.path) {
            self.data.open(relative, OFlags::RDONLY, false)?
        } else {
            open_source_file(source)?
        };
        verify_open_file(&mut input, &layer.sha256, layer.bytes)?;
        self.root.directory(Path::new(OBJECT_DIRECTORY), true)?;
        let destination = self.object_path(&layer.sha256)?;
        let relative = Path::new(OBJECT_DIRECTORY).join(&layer.sha256);
        let existing = self.root.file_exists(&relative)?;
        let needs_install = if existing {
            match self.root.verify(&relative, &layer.sha256, layer.bytes) {
                Ok(()) => false,
                Err(Error::MicroVmRefused {
                    reason: MicroVmRefusal::InvalidGuestDigest, ..
                }) => {
                    let file = self.root.open(&relative, OFlags::RDONLY, false)?;
                    flock(&file, FlockOperation::NonBlockingLockExclusive)
                        .map_err(|_| unavailable())?;
                    if !self.root.matches_file(&relative, &file)? {
                        return Err(invalid());
                    }
                    self.root.remove_file(&relative)?;
                    true
                }
                Err(error) => return Err(error),
            }
        } else {
            true
        };
        if needs_install {
            let (mut temporary, temporary_relative) =
                self.root.temporary_file(Path::new(OBJECT_DIRECTORY))?;
            copy_pinned_verified(&mut input, &mut temporary, &layer.sha256, layer.bytes)?;
            self.root.rename(&temporary_relative, &relative, RenameFlags::NOREPLACE)?;
        }
        let mut installed = self.installed()?;
        installed.retain(|existing| existing.name != layer.name);
        installed.push(layer);
        self.write_index(&installed)?;
        Ok(destination)
    }

    pub fn prune(&self) -> Result<usize> {
        let _lock = self.exclusive_lock()?;
        let installed = self.installed()?;
        let referenced: HashSet<_> = installed.iter().map(|layer| layer.sha256.as_str()).collect();
        match self.root.directory(Path::new(OBJECT_DIRECTORY), false) {
            Ok(_) => {}
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::GuestLayerUnavailable, ..
            }) => return Ok(0),
            Err(error) => return Err(error),
        }
        let entries = self.root.entries(Path::new(OBJECT_DIRECTORY))?;
        let mut removed = 0;
        for entry in entries {
            let entry = entry.map_err(|_| unavailable())?;
            let name = entry.file_name();
            let name = name.to_str().ok_or_else(invalid)?;
            if !valid_digest(name) || referenced.contains(name) {
                continue;
            }
            if !self.root.file_exists(&Path::new(OBJECT_DIRECTORY).join(name))? {
                return Err(unavailable());
            }
            let relative = Path::new(OBJECT_DIRECTORY).join(name);
            let file = self.root.open(&relative, OFlags::RDONLY, false)?;
            match flock(&file, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => {}
                Err(error) if error == rustix::io::Errno::AGAIN => continue,
                Err(_) => return Err(unavailable()),
            }
            if !self.root.matches_file(&relative, &file)? {
                return Err(invalid());
            }
            self.root.remove_file(&relative)?;
            removed += 1;
        }
        Ok(removed)
    }

    fn exclusive_lock(&self) -> Result<File> {
        let file = self.root.open(Path::new(LOCK_FILE), OFlags::RDWR | OFlags::CREATE, false)?;
        flock(&file, FlockOperation::LockExclusive).map_err(|_| unavailable())?;
        Ok(file)
    }

    fn write_index(&self, layers: &[InstalledGuestLayer]) -> Result<()> {
        let bytes =
            serde_json::to_vec(&InstalledIndex { version: CACHE_VERSION, layers: layers.to_vec() })
                .map_err(|_| invalid())?;
        if bytes.len() as u64 > MAX_INDEX_BYTES {
            return Err(invalid());
        }
        let (mut temporary, temporary_relative) = self.root.temporary_file(Path::new(""))?;
        temporary.write_all(&bytes).map_err(|_| unavailable())?;
        temporary.sync_all().map_err(|_| unavailable())?;
        self.root.rename(&temporary_relative, Path::new(INDEX_FILE), RenameFlags::empty())?;
        Ok(())
    }
}

fn validate(layer: &InstalledGuestLayer) -> Result<()> {
    if !LAYER_NAMES.contains(&layer.name.as_str())
        || !valid_digest(&layer.sha256)
        || layer.bytes == 0
    {
        return Err(invalid());
    }
    Ok(())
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
        Err(error) if error == rustix::io::Errno::NOENT => return Err(unavailable()),
        Err(_) => return Err(invalid()),
    }
}

fn verify_open_file(file: &mut File, expected: &str, bytes: u64) -> Result<()> {
    let metadata = file.metadata().map_err(|_| invalid())?;
    if bytes == 0 || !metadata.is_file() || metadata.len() != bytes {
        return Err(invalid());
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; HASH_BUFFER_BYTES];
    let mut bounded = file.take(bytes.checked_add(1).ok_or_else(invalid)?);
    let mut read = 0_u64;
    loop {
        let count = bounded.read(&mut buffer).map_err(|_| invalid())?;
        if count == 0 {
            break;
        }
        read = read.checked_add(count as u64).ok_or_else(invalid)?;
        if read > bytes {
            return Err(invalid());
        }
        hasher.update(&buffer[..count]);
    }
    if read != bytes || format!("{:x}", hasher.finalize()) != expected {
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
        output.write_all(&buffer[..count]).map_err(|_| unavailable())?;
    }
    if copied != bytes {
        return Err(invalid());
    }
    output.sync_all().map_err(|_| unavailable())?;
    output.seek(SeekFrom::Start(0)).map_err(|_| unavailable())?;
    verify_open_file(output, digest, bytes)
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
