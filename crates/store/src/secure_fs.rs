use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use shared_errors::{Error, Result};

use crate::error::store_err;

pub const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
pub const PRIVATE_FILE_MODE: u32 = 0o600;

const CREATE_DIRECTORY_OPERATION: &str = "create_private_directory";
const CREATE_FILE_OPERATION: &str = "create_private_file";
const RESTRICT_OPERATION: &str = "restrict_permissions";
const SECURE_FS_SUBJECT: &str = "app_data_files";
const MISSING_FILE_DETAIL: &str = "cannot restrict permissions on a file that does not exist";
const NOT_A_DIRECTORY_DETAIL: &str = "path exists and is not a directory";
const FOREIGN_DIRECTORY_DETAIL: &str = "app data directory is not owned by the current user";
const PRIVATE_DIRECTORY_DETAIL: &str = "app data directory permissions are not private";
const IRREGULAR_FILE_DETAIL: &str = "created path is not a regular file";
const CHANGED_FILE_DETAIL: &str = "created file identity changed";
const MISSING_FILE_NAME_DETAIL: &str = "created file path has no file name";
const PUBLICATION_DIRECTORY_NAME: &str = ".gitvane-backup-staging";
const PUBLICATION_FILE_PREFIX: &str = "incomplete-";
const PUBLICATION_RANDOM_BYTES: usize = 16;
#[cfg(not(unix))]
const PUBLICATION_UNSUPPORTED_DETAIL: &str = "atomic private publication requires unix";

pub(crate) struct PrivateFileParent {
    path: PathBuf,
    directory: File,
    name: std::ffi::OsString,
}

pub(crate) struct PrivateNewFile {
    parent: PrivateFileParent,
    staging_directory: File,
    staging_name: std::ffi::OsString,
    file: File,
    published: bool,
}

pub(crate) struct PrivateStagingFile {
    parent: PrivateFileParent,
    file: File,
}

impl PrivateFileParent {
    pub(crate) fn create(self) -> Result<PrivateNewFile> {
        let staging_directory = open_publication_directory(&self.directory)?;
        let staging_name = publication_file_name()?;
        let file = open_private_new_at(&staging_directory, &staging_name, &self.path)?;
        Ok(PrivateNewFile { parent: self, staging_directory, staging_name, file, published: false })
    }
}

impl PrivateNewFile {
    pub(crate) fn copy_from<R: Read + Seek>(mut self, source: &mut R) -> Result<()> {
        let result = self.copy_and_publish(source);
        if result.is_err() && !self.published {
            self.discard()?;
        }
        result
    }

    fn copy_and_publish<R: Read + Seek>(&mut self, source: &mut R) -> Result<()> {
        validate_parent_identity(&self.parent)?;
        validate_entry_identity(&self.staging_directory, &self.staging_name, &self.file)?;
        source
            .seek(SeekFrom::Start(0))
            .map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?;
        std::io::copy(source, &mut self.file)
            .map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?;
        validate_parent_identity(&self.parent)?;
        validate_entry_identity(&self.staging_directory, &self.staging_name, &self.file)?;
        publish_private_file(self)?;
        self.published = true;
        validate_parent_identity(&self.parent)?;
        validate_entry_identity(&self.parent.directory, &self.parent.name, &self.file)
    }

    fn discard(&self) -> Result<()> {
        discard_private_file(&self.staging_directory, &self.staging_name)
    }
}

impl PrivateStagingFile {
    pub(crate) fn file_mut(&mut self) -> &mut File {
        &mut self.file
    }

    pub(crate) fn validate(&self) -> Result<()> {
        validate_parent_identity(&self.parent)?;
        validate_entry_identity(&self.parent.directory, &self.parent.name, &self.file)
    }

    pub(crate) fn publish_as(&self, destination: &Path) -> Result<()> {
        self.validate()?;
        let target = prepare_private_file_parent(destination)?;
        validate_parent_identity(&target)?;
        publish_private_staging_file(self, &target)?;
        validate_entry_identity(&target.directory, &target.name, &self.file)
    }
}

pub(crate) fn create_private_directory(path: &Path) -> Result<()> {
    for ancestor in absent_ancestors(path) {
        create_owned_directory(&ancestor)?;
    }
    ensure_directory(path)?;
    open_private_directory(path).map(drop)
}

pub(crate) fn create_private_file(path: &Path) -> Result<()> {
    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty());
    if let Some(parent) = parent {
        create_private_directory(parent)?;
    }
    open_private(path)
}

pub(crate) fn create_private_sqlite_file(path: &Path) -> Result<()> {
    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty());
    if let Some(parent) = parent {
        create_private_directory(parent)?;
    }
    if restrict_sqlite_file(path)? { Ok(()) } else { create_missing_sqlite_file(path) }
}

pub(crate) fn restrict_existing_sqlite_file(path: &Path) -> Result<()> {
    if restrict_sqlite_file(path)? {
        return Ok(());
    }
    Err(Error::Store {
        operation: RESTRICT_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: MISSING_FILE_DETAIL.to_string(),
    })
}

pub(crate) fn restrict_optional_sqlite_file(path: &Path) -> Result<()> {
    restrict_sqlite_file(path).map(drop)
}

pub(crate) fn prepare_private_file_parent(path: &Path) -> Result<PrivateFileParent> {
    let parent = match path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        Some(parent) => parent,
        None => Path::new("."),
    };
    for ancestor in absent_ancestors(parent) {
        create_owned_directory(&ancestor)?;
    }
    ensure_directory(parent)?;
    let directory = open_owned_directory(parent)?;
    let name = path
        .file_name()
        .ok_or_else(|| Error::Store {
            operation: CREATE_FILE_OPERATION,
            table: SECURE_FS_SUBJECT.to_string(),
            detail: MISSING_FILE_NAME_DETAIL.to_string(),
        })?
        .to_os_string();
    Ok(PrivateFileParent { path: parent.to_path_buf(), directory, name })
}

pub(crate) fn create_private_new_file(path: &Path) -> Result<PrivateNewFile> {
    prepare_private_file_parent(path)?.create()
}

pub(crate) fn create_private_staging_file(path: &Path) -> Result<PrivateStagingFile> {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        create_private_directory(parent)?;
    }
    let parent = prepare_private_file_parent(path)?;
    let file = open_private_new_at(&parent.directory, &parent.name, &parent.path)?;
    Ok(PrivateStagingFile { parent, file })
}

fn publication_file_name() -> Result<std::ffi::OsString> {
    let mut bytes = [0_u8; PUBLICATION_RANDOM_BYTES];
    getrandom::fill(&mut bytes).map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?;
    let suffix: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut name = std::ffi::OsString::from(PUBLICATION_FILE_PREFIX);
    name.push(suffix);
    Ok(name)
}

pub(crate) fn restrict_existing_file(path: &Path) -> Result<()> {
    if restrict_file(path)? {
        return Ok(());
    }
    Err(Error::Store {
        operation: RESTRICT_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: MISSING_FILE_DETAIL.to_string(),
    })
}

fn absent_ancestors(path: &Path) -> Vec<PathBuf> {
    let mut absent: Vec<PathBuf> = path
        .ancestors()
        .take_while(|candidate| !candidate.as_os_str().is_empty() && !candidate.exists())
        .map(Path::to_path_buf)
        .collect();
    absent.reverse();
    absent
}

fn create_owned_directory(path: &Path) -> Result<()> {
    match std::fs::create_dir(path) {
        Ok(()) => open_private_directory(path).map(drop),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(store_err(CREATE_DIRECTORY_OPERATION, SECURE_FS_SUBJECT)(error)),
    }
}

fn ensure_directory(path: &Path) -> Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    Err(Error::Store {
        operation: CREATE_DIRECTORY_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: NOT_A_DIRECTORY_DETAIL.to_string(),
    })
}

#[cfg(unix)]
const PRIVATE_FILE_PERMISSIONS: rustix::fs::Mode =
    rustix::fs::Mode::RUSR.union(rustix::fs::Mode::WUSR);

#[cfg(unix)]
const PRIVATE_DIRECTORY_PERMISSIONS: rustix::fs::Mode =
    PRIVATE_FILE_PERMISSIONS.union(rustix::fs::Mode::XUSR);

#[cfg(unix)]
fn open_private(path: &Path) -> Result<()> {
    use rustix::fs::OFlags;

    let file = rustix::fs::open(
        path,
        OFlags::CREATE | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        PRIVATE_FILE_PERMISSIONS,
    )
    .map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?;
    rustix::fs::fchmod(&file, PRIVATE_FILE_PERMISSIONS)
        .map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))
}

#[cfg(unix)]
pub(crate) fn create_missing_sqlite_file(path: &Path) -> Result<()> {
    use rustix::fs::{OFlags, open};

    let file = match open(
        path,
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        PRIVATE_FILE_PERMISSIONS,
    ) {
        Ok(file) => file,
        Err(error) if error == rustix::io::Errno::EXIST => {
            return restrict_existing_sqlite_file(path);
        }
        Err(error) => return Err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT)(error)),
    };
    rustix::fs::fchmod(&file, PRIVATE_FILE_PERMISSIONS)
        .map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))
}

#[cfg(unix)]
fn open_private_new_at(directory: &File, name: &std::ffi::OsStr, _path: &Path) -> Result<File> {
    use rustix::fs::{OFlags, openat};

    let file = File::from(
        openat(
            directory,
            name,
            OFlags::CREATE | OFlags::EXCL | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            PRIVATE_FILE_PERMISSIONS,
        )
        .map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?,
    );
    rustix::fs::fchmod(&file, PRIVATE_FILE_PERMISSIONS)
        .map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?;
    if file.metadata().map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?.is_file() {
        return Ok(file);
    }
    Err(Error::Store {
        operation: CREATE_FILE_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: IRREGULAR_FILE_DETAIL.to_string(),
    })
}

#[cfg(unix)]
fn open_publication_directory(parent: &File) -> Result<File> {
    use std::os::unix::fs::MetadataExt;

    use rustix::fs::{Mode, OFlags, mkdirat, openat};

    let created = match mkdirat(parent, PUBLICATION_DIRECTORY_NAME, Mode::RWXU) {
        Ok(()) => true,
        Err(error) if error == rustix::io::Errno::EXIST => false,
        Err(error) => return Err(store_err(CREATE_DIRECTORY_OPERATION, SECURE_FS_SUBJECT)(error)),
    };
    let directory = File::from(
        openat(
            parent,
            PUBLICATION_DIRECTORY_NAME,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(store_err(CREATE_DIRECTORY_OPERATION, SECURE_FS_SUBJECT))?,
    );
    let metadata =
        directory.metadata().map_err(store_err(CREATE_DIRECTORY_OPERATION, SECURE_FS_SUBJECT))?;
    if metadata.uid() != rustix::process::geteuid().as_raw() {
        return Err(Error::Store {
            operation: CREATE_DIRECTORY_OPERATION,
            table: SECURE_FS_SUBJECT.to_string(),
            detail: FOREIGN_DIRECTORY_DETAIL.to_string(),
        });
    }
    if created {
        rustix::fs::fchmod(&directory, PRIVATE_DIRECTORY_PERMISSIONS)
            .map_err(store_err(CREATE_DIRECTORY_OPERATION, SECURE_FS_SUBJECT))?;
    }
    let metadata =
        directory.metadata().map_err(store_err(CREATE_DIRECTORY_OPERATION, SECURE_FS_SUBJECT))?;
    if metadata.mode() & 0o7777 == PRIVATE_DIRECTORY_MODE {
        return Ok(directory);
    }
    Err(Error::Store {
        operation: CREATE_DIRECTORY_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: PRIVATE_DIRECTORY_DETAIL.to_string(),
    })
}

#[cfg(unix)]
fn publish_private_file(file: &PrivateNewFile) -> Result<()> {
    use rustix::fs::{RenameFlags, renameat_with};

    renameat_with(
        &file.staging_directory,
        &file.staging_name,
        &file.parent.directory,
        &file.parent.name,
        RenameFlags::NOREPLACE,
    )
    .map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))
}

#[cfg(unix)]
fn publish_private_staging_file(
    file: &PrivateStagingFile,
    target: &PrivateFileParent,
) -> Result<()> {
    use std::os::unix::fs::MetadataExt;

    use rustix::fs::{RenameFlags, renameat_with};

    let source = file
        .parent
        .directory
        .metadata()
        .map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?;
    let destination =
        target.directory.metadata().map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?;
    if source.dev() != destination.dev() || source.ino() != destination.ino() {
        return Err(Error::Store {
            operation: CREATE_FILE_OPERATION,
            table: SECURE_FS_SUBJECT.to_string(),
            detail: CHANGED_FILE_DETAIL.to_string(),
        });
    }
    renameat_with(
        &file.parent.directory,
        &file.parent.name,
        &target.directory,
        &target.name,
        RenameFlags::NOREPLACE,
    )
    .map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))
}

#[cfg(unix)]
fn discard_private_file(directory: &File, name: &std::ffi::OsStr) -> Result<()> {
    rustix::fs::unlinkat(directory, name, rustix::fs::AtFlags::empty())
        .map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))
}

#[cfg(unix)]
fn restrict_file(path: &Path) -> Result<bool> {
    use rustix::fs::OFlags;

    let file = match rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    ) {
        Ok(file) => file,
        Err(error) if error == rustix::io::Errno::NOENT => return Ok(false),
        Err(error) => return Err(store_err(RESTRICT_OPERATION, SECURE_FS_SUBJECT)(error)),
    };
    rustix::fs::fchmod(&file, PRIVATE_FILE_PERMISSIONS)
        .map(|()| true)
        .map_err(store_err(RESTRICT_OPERATION, SECURE_FS_SUBJECT))
}

#[cfg(all(unix, not(target_os = "linux")))]
fn restrict_sqlite_file(path: &Path) -> Result<bool> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(store_err(RESTRICT_OPERATION, SECURE_FS_SUBJECT)(error)),
    };
    if !metadata.is_file() {
        return Err(irregular_sqlite_file());
    }
    restrict_sqlite_path(path)
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn restrict_sqlite_path(path: &Path) -> Result<bool> {
    match rustix::fs::chmodat(
        rustix::fs::CWD,
        path,
        PRIVATE_FILE_PERMISSIONS,
        rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
    ) {
        Ok(()) => Ok(true),
        Err(error) if error == rustix::io::Errno::NOENT => Ok(false),
        Err(error) => Err(store_err(RESTRICT_OPERATION, SECURE_FS_SUBJECT)(error)),
    }
}

#[cfg(target_os = "linux")]
fn restrict_sqlite_file(path: &Path) -> Result<bool> {
    use rustix::fs::{Mode, OFlags, open};

    let file = match open(path, OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty()) {
        Ok(file) => File::from(file),
        Err(error) if error == rustix::io::Errno::NOENT => return Ok(false),
        Err(error) => return Err(store_err(RESTRICT_OPERATION, SECURE_FS_SUBJECT)(error)),
    };
    restrict_sqlite_handle(&file)?;
    Ok(true)
}

#[cfg(target_os = "linux")]
pub(crate) fn restrict_sqlite_handle(file: &File) -> Result<()> {
    use std::os::fd::AsRawFd;

    let metadata = file.metadata().map_err(store_err(RESTRICT_OPERATION, SECURE_FS_SUBJECT))?;
    if !metadata.is_file() {
        return Err(irregular_sqlite_file());
    }
    let descriptor_path = format!("/proc/self/fd/{}", file.as_raw_fd());
    rustix::fs::chmod(descriptor_path, PRIVATE_FILE_PERMISSIONS)
        .map_err(store_err(RESTRICT_OPERATION, SECURE_FS_SUBJECT))
}

#[cfg(unix)]
fn irregular_sqlite_file() -> Error {
    Error::Store {
        operation: RESTRICT_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: IRREGULAR_FILE_DETAIL.to_string(),
    }
}

#[cfg(not(unix))]
fn restrict_sqlite_file(path: &Path) -> Result<bool> {
    restrict_file(path)
}

#[cfg(unix)]
pub(crate) fn open_private_directory(path: &Path) -> Result<File> {
    use std::os::unix::fs::MetadataExt;

    let directory = open_owned_directory(path)?;
    rustix::fs::fchmod(&directory, PRIVATE_DIRECTORY_PERMISSIONS)
        .map_err(store_err(RESTRICT_OPERATION, SECURE_FS_SUBJECT))?;
    let restricted =
        directory.metadata().map_err(store_err(RESTRICT_OPERATION, SECURE_FS_SUBJECT))?;
    if restricted.uid() != rustix::process::geteuid().as_raw() {
        return Err(Error::Store {
            operation: RESTRICT_OPERATION,
            table: SECURE_FS_SUBJECT.to_string(),
            detail: FOREIGN_DIRECTORY_DETAIL.to_string(),
        });
    }
    if restricted.mode() & 0o7777 == PRIVATE_DIRECTORY_MODE {
        return Ok(directory);
    }
    Err(Error::Store {
        operation: RESTRICT_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: PRIVATE_DIRECTORY_DETAIL.to_string(),
    })
}

#[cfg(unix)]
fn open_owned_directory(path: &Path) -> Result<File> {
    use std::os::unix::fs::MetadataExt;

    use rustix::fs::OFlags;

    let directory = File::from(
        rustix::fs::open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(store_err(RESTRICT_OPERATION, SECURE_FS_SUBJECT))?,
    );
    let metadata =
        directory.metadata().map_err(store_err(RESTRICT_OPERATION, SECURE_FS_SUBJECT))?;
    if metadata.uid() == rustix::process::geteuid().as_raw() {
        return Ok(directory);
    }
    Err(Error::Store {
        operation: RESTRICT_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: FOREIGN_DIRECTORY_DETAIL.to_string(),
    })
}

#[cfg(unix)]
fn validate_parent_identity(parent: &PrivateFileParent) -> Result<()> {
    use std::os::unix::fs::MetadataExt;

    let observed_parent = open_owned_directory(&parent.path)?;
    let expected_parent =
        parent.directory.metadata().map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?;
    let observed_parent =
        observed_parent.metadata().map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?;
    if expected_parent.dev() == observed_parent.dev()
        && expected_parent.ino() == observed_parent.ino()
    {
        return Ok(());
    }
    Err(Error::Store {
        operation: CREATE_FILE_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: CHANGED_FILE_DETAIL.to_string(),
    })
}

#[cfg(unix)]
fn validate_entry_identity(
    directory: &File,
    name: &std::ffi::OsStr,
    expected: &File,
) -> Result<()> {
    use std::os::unix::fs::MetadataExt;

    use rustix::fs::{Mode, OFlags, openat};

    let observed = File::from(
        openat(directory, name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
            .map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?,
    );
    let expected =
        expected.metadata().map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?;
    let observed =
        observed.metadata().map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?;
    if expected.is_file()
        && observed.is_file()
        && expected.dev() == observed.dev()
        && expected.ino() == observed.ino()
        && expected.mode() & 0o777 == PRIVATE_FILE_MODE
    {
        return Ok(());
    }
    Err(Error::Store {
        operation: CREATE_FILE_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: CHANGED_FILE_DETAIL.to_string(),
    })
}

#[cfg(not(unix))]
fn open_private(path: &Path) -> Result<()> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map(drop)
        .map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))
}

#[cfg(not(unix))]
fn create_missing_sqlite_file(path: &Path) -> Result<()> {
    open_private(path)
}

#[cfg(not(unix))]
fn open_private_new_at(_directory: &File, _name: &std::ffi::OsStr, path: &Path) -> Result<File> {
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))
}

#[cfg(not(unix))]
fn open_publication_directory(_parent: &File) -> Result<File> {
    Err(Error::Store {
        operation: CREATE_DIRECTORY_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: PUBLICATION_UNSUPPORTED_DETAIL.to_string(),
    })
}

#[cfg(not(unix))]
fn publish_private_file(_file: &PrivateNewFile) -> Result<()> {
    Err(Error::Store {
        operation: CREATE_FILE_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: PUBLICATION_UNSUPPORTED_DETAIL.to_string(),
    })
}

#[cfg(not(unix))]
fn publish_private_staging_file(
    _file: &PrivateStagingFile,
    _target: &PrivateFileParent,
) -> Result<()> {
    Err(Error::Store {
        operation: CREATE_FILE_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: PUBLICATION_UNSUPPORTED_DETAIL.to_string(),
    })
}

#[cfg(not(unix))]
fn discard_private_file(_directory: &File, _name: &std::ffi::OsStr) -> Result<()> {
    Err(Error::Store {
        operation: CREATE_FILE_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: PUBLICATION_UNSUPPORTED_DETAIL.to_string(),
    })
}

#[cfg(not(unix))]
fn restrict_file(path: &Path) -> Result<bool> {
    Ok(path.is_file())
}

#[cfg(not(unix))]
pub(crate) fn open_private_directory(path: &Path) -> Result<File> {
    File::open(path).map_err(store_err(RESTRICT_OPERATION, SECURE_FS_SUBJECT))
}

#[cfg(not(unix))]
fn open_owned_directory(path: &Path) -> Result<File> {
    File::open(path).map_err(store_err(RESTRICT_OPERATION, SECURE_FS_SUBJECT))
}

#[cfg(not(unix))]
fn validate_parent_identity(parent: &PrivateFileParent) -> Result<()> {
    if parent.path.is_dir() {
        return Ok(());
    }
    Err(Error::Store {
        operation: CREATE_FILE_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: CHANGED_FILE_DETAIL.to_string(),
    })
}

#[cfg(not(unix))]
fn validate_entry_identity(
    directory: &File,
    _name: &std::ffi::OsStr,
    expected: &File,
) -> Result<()> {
    let directory =
        directory.metadata().map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?;
    let expected =
        expected.metadata().map_err(store_err(CREATE_FILE_OPERATION, SECURE_FS_SUBJECT))?;
    if directory.is_dir() && expected.is_file() {
        return Ok(());
    }
    Err(Error::Store {
        operation: CREATE_FILE_OPERATION,
        table: SECURE_FS_SUBJECT.to_string(),
        detail: CHANGED_FILE_DETAIL.to_string(),
    })
}
