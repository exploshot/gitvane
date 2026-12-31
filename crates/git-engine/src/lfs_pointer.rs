use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use git2::{ErrorCode, ObjectType, Odb, Oid, Repository};
use sha2::{Digest, Sha256};
use shared_errors::{Error, LfsDownloadRefusal};
use shared_types::LfsPreviewUse;

use crate::atomic_write::{NEW_FILE_MODE, sync_file};
use crate::lfs_fetch::MAX_FETCHED_BYTES;
use crate::repository::{git_err, open_repository};
use crate::validation::validated_oid;

pub(crate) const LFS_POINTER_PREFIX: &[u8] = b"version https://git-lfs.github.com/spec/v1\n";
pub(crate) const LFS_POINTER_MAX_BYTES: usize = 1024;
const LFS_OID_HEX_LEN: usize = 64;
const READ_PART_BYTES: usize = 64 * 1024;
const LFS_OID_PREFIX: &str = "sha256:";
const LFS_DEFAULT_DIR_NAME: &str = "lfs";
const LFS_OBJECTS_DIR_NAME: &str = "objects";
const TEMPORARY_DIRECTORY: &str = "tmp";
pub(crate) const LFS_STORAGE_CONFIG_KEY: &str = "lfs.storage";
const LFS_CONFIG_OPERATION: &str = "lfs_storage_config";
const LFS_OBJECT_READ_OPERATION: &str = "lfs_object_read";
const LFS_COMMITTED_POINTER_HEADER_OPERATION: &str = "lfs_committed_pointer_header";
const LFS_COMMITTED_POINTER_READ_OPERATION: &str = "lfs_committed_pointer_read";
const LFS_DOWNLOAD_OBJECT_OPERATION: &str = "lfs_download_object";
const LFS_WRITE_PREFIX: &str = "gitvane-lfs-";
const LFS_WRITE_RETENTION: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

pub(crate) fn is_lfs_pointer(bytes: &[u8]) -> bool {
    bytes.starts_with(LFS_POINTER_PREFIX)
}

pub(crate) struct LfsPointer {
    pub(crate) oid: String,
    pub(crate) size: u64,
}

pub(crate) fn parse_lfs_pointer(bytes: &[u8]) -> Option<LfsPointer> {
    if bytes.len() > LFS_POINTER_MAX_BYTES || !is_lfs_pointer(bytes) {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let mut oid = None;
    let mut size = None;
    let mut saw_oid = false;
    let mut saw_size = false;
    for line in text.lines() {
        let (key, value) = line.split_once(' ')?;
        match key {
            "oid" => {
                if saw_oid {
                    return None;
                }
                saw_oid = true;
                oid = value
                    .strip_prefix(LFS_OID_PREFIX)
                    .filter(|hex| is_lower_hex_oid(hex))
                    .map(str::to_owned);
            }
            "size" => {
                if saw_size {
                    return None;
                }
                saw_size = true;
                size = value.parse::<u64>().ok();
            }
            _ => {}
        }
    }
    Some(LfsPointer { oid: oid?, size: size? })
}

fn is_lower_hex_oid(value: &str) -> bool {
    value.len() == LFS_OID_HEX_LEN
        && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(crate) fn committed_pointer(odb: &Odb<'_>, oid: Oid) -> Result<Option<LfsPointer>, Error> {
    if oid.is_zero() {
        return Ok(None);
    }
    let header = match odb.read_header(oid) {
        Ok(header) => header,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(LFS_COMMITTED_POINTER_HEADER_OPERATION, error)),
    };
    if header.1 != ObjectType::Blob || header.0 > LFS_POINTER_MAX_BYTES {
        return Ok(None);
    }
    let object =
        odb.read(oid).map_err(|error| git_err(LFS_COMMITTED_POINTER_READ_OPERATION, error))?;
    Ok(parse_lfs_pointer(object.data()))
}

pub(crate) enum PointerContent {
    NotAPointer,
    Found { bytes: Vec<u8> },
    NotOnComputer { size: u64 },
    Damaged { size: u64 },
    TooLarge { size: u64 },
}

pub(crate) fn resolve_pointer_content(
    repo: &Repository,
    blob_bytes: &[u8],
    limit: usize,
) -> Result<PointerContent, Error> {
    let Some(pointer) = parse_lfs_pointer(blob_bytes) else {
        return Ok(PointerContent::NotAPointer);
    };
    if pointer.size > limit as u64 {
        return Ok(PointerContent::TooLarge { size: pointer.size });
    }
    let path = lfs_object_path(repo, &pointer.oid)?;
    let mut file = match locate_lfs_object(&path)? {
        LocatedObject::Missing => return Ok(PointerContent::NotOnComputer { size: pointer.size }),
        LocatedObject::NotRegular => return Ok(PointerContent::Damaged { size: pointer.size }),
        LocatedObject::Found(file) => file,
    };
    let metadata = file.metadata().map_err(|error| lfs_object_error(&path, error))?;
    if metadata.len() != pointer.size {
        return Ok(PointerContent::Damaged { size: pointer.size });
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(pointer.size)
        .read_to_end(&mut bytes)
        .map_err(|error| lfs_object_error(&path, error))?;
    if bytes.len() as u64 != pointer.size || format!("{:x}", Sha256::digest(&bytes)) != pointer.oid
    {
        return Ok(PointerContent::Damaged { size: pointer.size });
    }
    Ok(PointerContent::Found { bytes })
}

pub(crate) fn probe_lfs_object(
    repo: &Repository,
    pointer: &LfsPointer,
) -> Result<shared_types::LfsBlobStatus, Error> {
    let path = lfs_object_path(repo, &pointer.oid)?;
    let size = pointer.size;
    match locate_lfs_object(&path)? {
        LocatedObject::Missing => Ok(shared_types::LfsBlobStatus::NotDownloaded { size }),
        LocatedObject::NotRegular => Ok(shared_types::LfsBlobStatus::Damaged { size }),
        LocatedObject::Found(file) => {
            let metadata = file.metadata().map_err(|error| lfs_object_error(&path, error))?;
            if metadata.len() == size {
                Ok(shared_types::LfsBlobStatus::Found { size })
            } else {
                Ok(shared_types::LfsBlobStatus::Damaged { size })
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LfsOid(String);

impl LfsOid {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LfsObject {
    oid: LfsOid,
    size: u64,
}

impl LfsObject {
    pub fn oid(&self) -> &str {
        self.oid.as_str()
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub(crate) fn named_by(pointer: &LfsPointer) -> Self {
        Self { oid: LfsOid(pointer.oid.clone()), size: pointer.size }
    }

    fn pointer(&self, extensions: &str) -> Vec<u8> {
        let named = format!("oid {LFS_OID_PREFIX}{}\nsize {}\n", self.oid(), self.size);
        [LFS_POINTER_PREFIX, extensions.as_bytes(), named.as_bytes()].concat()
    }
}

pub(crate) fn pointer_of(repo: &Repository, content: &[u8], store: bool) -> Result<Vec<u8>, Error> {
    if content.is_empty() || parse_lfs_pointer(content).is_some() {
        return Ok(content.to_vec());
    }
    new_pointer(repo, content, "", store)
}

pub(crate) fn new_pointer(
    repo: &Repository,
    content: &[u8],
    extensions: &str,
    store: bool,
) -> Result<Vec<u8>, Error> {
    let object = LfsObject { oid: LfsOid(content_hash(content)), size: content.len() as u64 };
    if store {
        store_object(repo, &object, content)?;
    }
    Ok(object.pointer(extensions))
}

pub(crate) fn content_hash(content: &[u8]) -> String {
    format!("{:x}", Sha256::digest(content))
}

pub(crate) fn stored_object(
    repo: &Repository,
    object: &LfsObject,
) -> Result<Option<Vec<u8>>, Error> {
    stored_content(repo, &object.pointer(""))
}

pub(crate) fn stored_content(repo: &Repository, blob: &[u8]) -> Result<Option<Vec<u8>>, Error> {
    Ok(match resolve_pointer_content(repo, blob, usize::MAX)? {
        PointerContent::Found { bytes } => Some(bytes),
        PointerContent::NotAPointer => Some(blob.to_vec()),
        PointerContent::NotOnComputer { .. }
        | PointerContent::Damaged { .. }
        | PointerContent::TooLarge { .. } => None,
    })
}

fn size_limit(preview: Option<LfsPreviewUse>) -> u64 {
    match preview {
        Some(LfsPreviewUse::Image | LfsPreviewUse::Text) => {
            crate::image_blob::MAX_IMAGE_BLOB_BYTES as u64
        }
        Some(LfsPreviewUse::Uasset) => crate::uasset::MAX_UASSET_BLOB_BYTES as u64,
        Some(LfsPreviewUse::Sound) => crate::sound::MAX_SOUND_BLOB_BYTES as u64,
        None => MAX_FETCHED_BYTES,
    }
}

pub fn lfs_object_to_download(
    repo_path: &str,
    blob_oid: &str,
    preview: Option<LfsPreviewUse>,
) -> Result<LfsObject, Error> {
    let oid = validated_oid(blob_oid)?;
    let repo = open_repository(repo_path)?;
    let odb = repo.odb().map_err(|error| git_err(LFS_DOWNLOAD_OBJECT_OPERATION, error))?;
    let not_a_pointer =
        || Error::LfsDownload { host: None, reason: LfsDownloadRefusal::NotAPointer };
    let header = match odb.read_header(oid) {
        Ok(header) => header,
        Err(error) if error.code() == ErrorCode::NotFound => return Err(not_a_pointer()),
        Err(error) => return Err(git_err(LFS_DOWNLOAD_OBJECT_OPERATION, error)),
    };
    if header.1 != ObjectType::Blob || header.0 > LFS_POINTER_MAX_BYTES {
        return Err(not_a_pointer());
    }
    let blob =
        repo.find_blob(oid).map_err(|error| git_err(LFS_DOWNLOAD_OBJECT_OPERATION, error))?;
    let pointer = parse_lfs_pointer(blob.content()).ok_or_else(not_a_pointer)?;
    LfsObject::from_pointer(&pointer.oid, pointer.size, preview)
}

impl LfsObject {
    pub fn from_pointer(
        oid: &str,
        size: u64,
        preview: Option<LfsPreviewUse>,
    ) -> Result<Self, Error> {
        if !is_lower_hex_oid(oid) {
            return Err(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::NotAPointer });
        }
        if size > size_limit(preview) {
            return Err(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::TooLarge });
        }
        Ok(Self { oid: LfsOid(oid.to_owned()), size })
    }

    pub fn verify(&self, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() as u64 != self.size
            || format!("{:x}", Sha256::digest(bytes)) != self.oid.as_str()
        {
            return Err(Error::LfsDownload {
                host: None,
                reason: LfsDownloadRefusal::ContentMismatch,
            });
        }
        Ok(())
    }
}

pub fn lfs_object_is_stored(repo_path: &str, object: &LfsObject) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    let path = lfs_object_path(&repo, object.oid.as_str())?;
    object_matches(&path, object)
}

pub(crate) fn object_matches(path: &Path, object: &LfsObject) -> Result<bool, Error> {
    match locate_lfs_object(path)? {
        LocatedObject::Missing | LocatedObject::NotRegular => Ok(false),
        LocatedObject::Found(mut file) => {
            let metadata = file.metadata().map_err(|error| lfs_object_error(path, error))?;
            if metadata.len() != object.size {
                return Ok(false);
            }
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).map_err(|error| lfs_object_error(path, error))?;
            Ok(bytes.len() as u64 == object.size
                && format!("{:x}", Sha256::digest(&bytes)) == *object.oid.as_str())
        }
    }
}

pub fn lfs_file_to_send(
    repo_path: &str,
    object: &LfsObject,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Option<File>, Error> {
    verified_object_file(&open_repository(repo_path)?, object, checkpoint)
}

pub(crate) fn verified_object_file(
    repo: &Repository,
    object: &LfsObject,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Option<File>, Error> {
    let path = lfs_object_path(repo, object.oid())?;
    let LocatedObject::Found(mut file) = locate_lfs_object(&path)? else { return Ok(None) };
    let failed = |error| lfs_object_error(&path, error);
    if file.metadata().map_err(failed)?.len() != object.size {
        return Ok(None);
    }
    let found = copied_in_parts(&mut file, &mut std::io::sink(), &path, checkpoint)?;
    Ok((found == object.oid()).then_some(file))
}

pub(crate) fn store_object_file(
    repo: &Repository,
    object: &LfsObject,
    mut source: &File,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    if verified_object_file(repo, object, checkpoint)?.is_some() {
        return Ok(());
    }
    let path = lfs_object_path(repo, object.oid())?;
    let directory = ensure_safe_object_directories(&lfs_storage_root(repo)?, object.oid())?;
    retire_stale_write_attempts(&directory)?;
    let written = |error| store_write_error(&path, error);
    source.seek(SeekFrom::Start(0)).map_err(written)?;
    let mut temporary = tempfile::Builder::new()
        .prefix(LFS_WRITE_PREFIX)
        .permissions(std::fs::Permissions::from_mode(NEW_FILE_MODE))
        .tempfile_in(&directory)
        .map_err(written)?;
    let found = copied_in_parts(&mut source, temporary.as_file_mut(), &path, checkpoint)?;
    if found != object.oid() {
        return Err(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::ContentMismatch });
    }
    sync_file(temporary.as_file()).map_err(written)?;
    temporary.persist(&path).map(drop).map_err(|error| store_write_error(&path, error.error))
}

fn copied_in_parts(
    source: &mut impl Read,
    target: &mut impl Write,
    path: &Path,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<String, Error> {
    let mut digest = Sha256::new();
    let mut part = vec![0; READ_PART_BYTES];
    loop {
        checkpoint()?;
        let read = source.read(&mut part).map_err(|error| lfs_object_error(path, error))?;
        if read == 0 {
            return Ok(format!("{:x}", digest.finalize()));
        }
        digest.update(&part[..read]);
        target.write_all(&part[..read]).map_err(|error| store_write_error(path, error))?;
    }
}

pub fn store_lfs_object(repo_path: &str, object: &LfsObject, bytes: &[u8]) -> Result<(), Error> {
    object.verify(bytes)?;
    store_object(&open_repository(repo_path)?, object, bytes)
}

pub fn take_lfs_file(repo_path: &str, object: &LfsObject, file: &Path) -> Result<(), Error> {
    let refused = |error: std::io::Error| {
        tracing::warn!(%error, file = %file.display(), "the received Git LFS file was not read");
        Error::LfsDownload { host: None, reason: LfsDownloadRefusal::AnswerInvalid }
    };
    let file = Path::new(repo_path).join(file);
    let received = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&file)
        .map_err(refused)?;
    if !received.metadata().map_err(refused)?.is_file() {
        return Err(refused(std::io::ErrorKind::InvalidInput.into()));
    }
    let mut bytes = Vec::new();
    received.take(object.size() + 1).read_to_end(&mut bytes).map_err(refused)?;
    let repo = open_repository(repo_path)?;
    if let Err(mismatch) = object.verify(&bytes) {
        if let Err(error) = remove_temporary_file(&lfs_temporary_directory(&repo)?, &file) {
            tracing::warn!(%error, file = %file.display(), "a refused Git LFS file was left");
        }
        return Err(mismatch);
    }
    std::fs::remove_file(&file).map_err(refused)?;
    store_object(&repo, object, &bytes)
}

fn remove_temporary_file(temporary: &Path, file: &Path) -> std::io::Result<()> {
    let Some(folder) = file.parent() else { return Ok(()) };
    if std::fs::canonicalize(folder)?.starts_with(std::fs::canonicalize(temporary)?) {
        std::fs::remove_file(file)?;
    }
    Ok(())
}

pub(crate) fn store_object(
    repo: &Repository,
    object: &LfsObject,
    bytes: &[u8],
) -> Result<(), Error> {
    let storage_root = lfs_storage_root(repo)?;
    let path = lfs_object_path(repo, object.oid.as_str())?;
    if object_matches(&path, object)? {
        return Ok(());
    }
    let object_directory = ensure_safe_object_directories(&storage_root, object.oid.as_str())?;
    retire_stale_write_attempts(&object_directory)?;
    match crate::atomic_write::publish_prefixed(&path, bytes, false, LFS_WRITE_PREFIX) {
        Ok(()) => Ok(()),
        Err(error) if object_matches(&path, object)? => {
            tracing::debug!(error = %error, "lfs store write raced with a concurrent write");
            Ok(())
        }
        Err(error) => Err(store_write_error(&path, error)),
    }
}

#[cfg(unix)]
fn is_storage_full(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(libc::ENOSPC)
}

#[cfg(not(unix))]
fn is_storage_full(_error: &std::io::Error) -> bool {
    false
}

pub(crate) fn store_write_error(path: &Path, error: std::io::Error) -> Error {
    if is_storage_full(&error) {
        return Error::LfsDownload { host: None, reason: LfsDownloadRefusal::StoreFull };
    }
    let is_unsafe_destination = error.get_ref().is_some_and(|source| {
        source.downcast_ref::<crate::atomic_write::UnsafeDestination>().is_some()
    });
    if is_unsafe_destination {
        return Error::LfsDownload { host: None, reason: LfsDownloadRefusal::StoreUnsafe };
    }
    lfs_object_error(path, error)
}

pub(crate) fn ensure_safe_object_directories(
    storage_root: &Path,
    oid_hex: &str,
) -> Result<PathBuf, Error> {
    std::fs::create_dir_all(storage_root).map_err(|error| lfs_object_error(storage_root, error))?;
    let mut directory = storage_root.join(LFS_OBJECTS_DIR_NAME);
    create_real_directory(&directory)?;
    directory = directory.join(&oid_hex[0..2]);
    create_real_directory(&directory)?;
    directory = directory.join(&oid_hex[2..4]);
    create_real_directory(&directory)?;
    Ok(directory)
}

pub(crate) fn create_real_directory(path: &Path) -> Result<(), Error> {
    match std::fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(lfs_object_error(path, error)),
    }
    let metadata =
        std::fs::symlink_metadata(path).map_err(|error| lfs_object_error(path, error))?;
    if metadata.is_dir() {
        Ok(())
    } else {
        Err(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::StoreUnsafe })
    }
}

pub(crate) fn retire_stale_write_attempts(directory: &Path) -> Result<(), Error> {
    let failed = |error| lfs_object_error(directory, error);
    let now = std::time::SystemTime::now();
    for entry in std::fs::read_dir(directory).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        if !entry.file_name().as_encoded_bytes().starts_with(LFS_WRITE_PREFIX.as_bytes()) {
            continue;
        }
        let modified = match entry.metadata().and_then(|metadata| metadata.modified()) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            modified => modified.map_err(failed)?,
        };
        if now.duration_since(modified).is_ok_and(|age| age > LFS_WRITE_RETENTION) {
            match std::fs::remove_file(entry.path()) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(failed(error));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

enum LocatedObject {
    Missing,
    NotRegular,
    Found(File),
}

fn locate_lfs_object(path: &Path) -> Result<LocatedObject, Error> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LocatedObject::Missing);
        }
        Err(error) => return Err(lfs_object_error(path, error)),
    };
    if !metadata.is_file() {
        return Ok(LocatedObject::NotRegular);
    }
    let file = open_lfs_object(path).map_err(|error| lfs_object_error(path, error))?;
    let opened_metadata = file.metadata().map_err(|error| lfs_object_error(path, error))?;
    if !opened_metadata.is_file() {
        return Ok(LocatedObject::NotRegular);
    }
    Ok(LocatedObject::Found(file))
}

pub(crate) fn lfs_temporary_directory(repo: &Repository) -> Result<PathBuf, Error> {
    Ok(lfs_storage_root(repo)?.join(TEMPORARY_DIRECTORY))
}

pub(crate) fn lfs_storage_root(repo: &Repository) -> Result<PathBuf, Error> {
    let common = repo.commondir();
    Ok(match lfs_storage_override(repo)? {
        Some(configured) if configured.is_absolute() => configured,
        Some(configured) => common.join(configured),
        None => common.join(LFS_DEFAULT_DIR_NAME),
    })
}

pub(crate) fn lfs_object_path(repo: &Repository, oid_hex: &str) -> Result<PathBuf, Error> {
    Ok(lfs_storage_root(repo)?
        .join(LFS_OBJECTS_DIR_NAME)
        .join(&oid_hex[0..2])
        .join(&oid_hex[2..4])
        .join(oid_hex))
}

fn lfs_storage_override(repo: &Repository) -> Result<Option<PathBuf>, Error> {
    let config = repo.config().map_err(|error| git_err(LFS_CONFIG_OPERATION, error))?;
    match config.get_path(LFS_STORAGE_CONFIG_KEY) {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(LFS_CONFIG_OPERATION, error)),
    }
}

fn lfs_object_error(path: &Path, error: std::io::Error) -> Error {
    Error::Repo {
        operation: LFS_OBJECT_READ_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    }
}

#[cfg(unix)]
fn open_lfs_object(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

#[cfg(not(unix))]
fn open_lfs_object(path: &Path) -> std::io::Result<File> {
    File::open(path)
}

#[cfg(test)]
#[path = "../tests/unit/lfs_pointer.rs"]
mod lfs_pointer_tests;
