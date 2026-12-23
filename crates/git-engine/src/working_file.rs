use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::{
    WorkingFileRead, WorkingFileSave, WorkingFileSaveRequest, WorkingFileUnavailable,
    WorkingFileVersion,
};

use self::platform::{inspect_source, inspect_source_bounded, read_source, write_source};
use crate::{
    repository::open_repository,
    validation::{is_canonical_oid_hex, validated_path},
};

pub const MAX_EDIT_BYTES: usize = crate::image_blob::MAX_IMAGE_BLOB_BYTES;

pub struct WorkingFileInspection {
    pub bytes: Vec<u8>,
    pub mode: u32,
    pub modified: SystemTime,
}

pub(crate) enum WorkingImageInspection {
    Ready(WorkingFileInspection),
    TooLarge { size: u64 },
    Unavailable(WorkingFileUnavailable),
}

pub(crate) enum WorkingImageHash {
    Ready { oid: String, size: u64 },
    TooLarge { size: u64 },
}

pub fn inspect_working_file(repo_path: &str, path: &str) -> Result<WorkingFileInspection, Error> {
    let repo = open_repository(repo_path)?;
    let relative = editable_path(path)?;
    inspect_source(&workdir(&repo)?, &relative, path)
}

pub(crate) fn working_root(repo: &Repository) -> Result<PathBuf, Error> {
    workdir(repo)
}

pub(crate) fn working_root_or_none(repo: &Repository) -> Result<Option<PathBuf>, Error> {
    match repo.workdir() {
        None => Ok(None),
        Some(root) => root.canonicalize().map(Some).map_err(|error| Error::Validation {
            reason: format!("repository root cannot be canonicalized: {error}"),
        }),
    }
}

pub(crate) fn inspect_working_blob_at(
    root: &Path,
    path: &str,
    limit: usize,
) -> Result<WorkingImageInspection, Error> {
    let relative = editable_path(path)?;
    inspect_source_bounded(root, &relative, path, limit)
}

pub(crate) fn inspect_working_image_at(
    root: &Path,
    path: &str,
) -> Result<WorkingImageInspection, Error> {
    inspect_working_blob_at(root, path, MAX_EDIT_BYTES)
}

pub(crate) fn inspect_working_image(
    repo: &Repository,
    path: &str,
) -> Result<WorkingImageInspection, Error> {
    inspect_working_image_at(&workdir(repo)?, path)
}

pub(crate) enum WorkingFileAgainstPointer {
    Matches,
    Different,
}

pub(crate) fn working_file_matches_lfs_pointer(
    repo: &Repository,
    path: &str,
    size: u64,
    sha256_hex: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<WorkingFileAgainstPointer, Error> {
    let relative = editable_path(path)?;
    let root = workdir(repo)?;
    platform::hash_against(&root, &relative, path, size, sha256_hex, checkpoint)
}

pub(crate) fn snapshot_working_blob(
    repo: &Repository,
    path: &str,
    batch: &mut crate::image_blob::SnapshotBatch<'_>,
    limit: usize,
) -> Result<WorkingImageHash, Error> {
    match inspect_working_blob_at(&workdir(repo)?, path, limit)? {
        WorkingImageInspection::Ready(inspection) => {
            let size = inspection.bytes.len() as u64;
            let oid = batch.snapshot_working_blob(repo, path, &inspection.bytes, limit)?;
            Ok(WorkingImageHash::Ready { oid, size })
        }
        WorkingImageInspection::TooLarge { size } => Ok(WorkingImageHash::TooLarge { size }),
        WorkingImageInspection::Unavailable(reason) => {
            Err(unsupported(path, unavailable_reason(reason)))
        }
    }
}
const PERMISSION_BITS: u32 = 0o7777;
const GIT_DIRECTORY: &str = ".git";
const TEMPORARY_PREFIX: &str = ".ngg-working-file-";
const TEMPORARY_ATTEMPTS: u32 = 16;
const READ_OPERATION: &str = "read";
const WRITE_OPERATION: &str = "write";
const HASH_OPERATION: &str = "working_file_hash";
const NO_WORKDIR_REASON: &str = "repository has no working directory";
const GIT_METADATA_REASON: &str = "the path names Git metadata";
const NESTED_REPOSITORY_REASON: &str = "the path crosses a nested repository boundary";
const NO_FILE_NAME_REASON: &str = "the path does not name a file";
const MISSING_REASON: &str = "the file is no longer present in the working tree";
const NOT_REGULAR_REASON: &str = "the path is not a regular file without symlink ancestors";
const BINARY_REASON: &str = "the file on disk is binary";
const NOT_UTF8_REASON: &str = "the file on disk is not valid UTF-8";
const TOO_LARGE_REASON: &str = "the file exceeds the 4 MiB editing limit";
const UNSUPPORTED_PLATFORM_REASON: &str =
    "safe working-file editing is unavailable on this platform";
const CONTENT_TOO_LARGE_REASON: &str = "the edited text exceeds the 4 MiB editing limit";
const CONTENT_NOT_TEXT_REASON: &str = "the edited text must not contain NUL bytes";
const VERSION_OID_REASON: &str = "the supplied version is not a lowercase hexadecimal blob id";
const VERSION_SCOPE_SHAPE_REASON: &str = "the supplied version scope is not a hexadecimal digest";
const VERSION_IDENTITY_SHAPE_REASON: &str =
    "the supplied version identity is not a hexadecimal digest";
const VERSION_SCOPE_REASON: &str =
    "the supplied version was issued for a different worktree or path";
const VERSION_MODE_REASON: &str = "the supplied version mode is not a file permission set";
const TEMPORARY_NAME_REASON: &str = "no unused temporary name was available beside the file";
const TEMPORARY_REPLACED_REASON: &str = "the staged temporary file was replaced before publication";
const PUBLISHED_REPLACED_DETAIL: &str =
    "the write completed but another writer replaced the file immediately afterwards";
const PUBLISHED_CHANGED_DETAIL: &str =
    "the write completed but another writer rewrote the file immediately afterwards";

pub fn read_working_file(repo_path: &str, path: &str) -> Result<WorkingFileRead, Error> {
    let repo = open_repository(repo_path)?;
    let relative = editable_path(path)?;
    let root = workdir(&repo)?;
    let scope = scope_digest(&root, &relative)?;
    read_source(&root, &relative, path, &scope)
}

pub fn save_working_file(
    repo_path: &str,
    request: &WorkingFileSaveRequest,
) -> Result<WorkingFileSave, Error> {
    let repo = open_repository(repo_path)?;
    let relative = editable_path(&request.path)?;
    validate_version(&request.version, &request.path)?;
    validate_content(&request.content, &request.path)?;
    let root = workdir(&repo)?;
    let scope = scope_digest(&root, &relative)?;
    if scope != request.version.scope {
        return Err(unsupported(&request.path, VERSION_SCOPE_REASON));
    }
    write_source(&root, &relative, request, &scope)
}

fn workdir(repo: &Repository) -> Result<PathBuf, Error> {
    let root = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: NO_WORKDIR_REASON.to_string() })?;
    root.canonicalize().map_err(|error| Error::Validation {
        reason: format!("repository root cannot be canonicalized: {error}"),
    })
}

fn editable_path(path: &str) -> Result<PathBuf, Error> {
    let relative = validated_path(path)?;
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(Error::Validation {
                reason: format!("path '{path}' contains a disallowed path component"),
            });
        };
        if name.as_encoded_bytes().eq_ignore_ascii_case(GIT_DIRECTORY.as_bytes()) {
            return Err(unsupported(path, GIT_METADATA_REASON));
        }
    }
    if relative.file_name().is_none() {
        return Err(unsupported(path, NO_FILE_NAME_REASON));
    }
    Ok(relative)
}

fn digest(bytes: &[u8]) -> Result<String, Error> {
    let oid = Oid::hash_object(ObjectType::Blob, bytes).map_err(|error| Error::Git {
        operation: HASH_OPERATION,
        detail: error.message().to_string(),
    })?;
    Ok(oid.to_string())
}

fn scope_digest(root: &Path, relative: &Path) -> Result<String, Error> {
    let mut bytes = root.as_os_str().as_encoded_bytes().to_vec();
    bytes.push(0);
    bytes.extend_from_slice(relative.as_os_str().as_encoded_bytes());
    digest(&bytes)
}

fn validate_version(version: &WorkingFileVersion, path: &str) -> Result<(), Error> {
    if !is_canonical_oid_hex(&version.blob_oid) {
        return Err(unsupported(path, VERSION_OID_REASON));
    }
    if !is_canonical_oid_hex(&version.scope) {
        return Err(unsupported(path, VERSION_SCOPE_SHAPE_REASON));
    }
    if !is_canonical_oid_hex(&version.identity) {
        return Err(unsupported(path, VERSION_IDENTITY_SHAPE_REASON));
    }
    if version.mode & !PERMISSION_BITS != 0 {
        return Err(unsupported(path, VERSION_MODE_REASON));
    }
    Ok(())
}

fn validate_content(content: &str, path: &str) -> Result<(), Error> {
    if content.len() > MAX_EDIT_BYTES {
        return Err(unsupported(path, CONTENT_TOO_LARGE_REASON));
    }
    if content.as_bytes().contains(&0) {
        return Err(unsupported(path, CONTENT_NOT_TEXT_REASON));
    }
    Ok(())
}

fn unsupported(path: &str, reason: &'static str) -> Error {
    Error::WorkingFileUnsupported { path: path.to_string(), reason }
}

fn published(path: &str, detail: &str) -> Error {
    Error::WorkingFilePublished { path: path.to_string(), detail: detail.to_string() }
}

fn working_file_error(operation: &'static str, path: &str, detail: String) -> Error {
    Error::WorkingFile { operation, path: path.to_string(), detail }
}

pub(crate) fn unavailable_reason(reason: WorkingFileUnavailable) -> &'static str {
    match reason {
        WorkingFileUnavailable::Missing => MISSING_REASON,
        WorkingFileUnavailable::NotRegularFile => NOT_REGULAR_REASON,
        WorkingFileUnavailable::Binary => BINARY_REASON,
        WorkingFileUnavailable::NotUtf8 => NOT_UTF8_REASON,
        WorkingFileUnavailable::TooLarge => TOO_LARGE_REASON,
        WorkingFileUnavailable::UnsupportedPlatform => UNSUPPORTED_PLATFORM_REASON,
    }
}

enum Text {
    Editable { content: String, version: WorkingFileVersion },
    Unavailable(WorkingFileUnavailable),
}

fn decode(bytes: Vec<u8>, mode: u32, scope: &str, identity: String) -> Result<Text, Error> {
    if bytes.len() > MAX_EDIT_BYTES {
        return Ok(Text::Unavailable(WorkingFileUnavailable::TooLarge));
    }
    if bytes.contains(&0) {
        return Ok(Text::Unavailable(WorkingFileUnavailable::Binary));
    }
    let blob_oid = digest(&bytes)?;
    match String::from_utf8(bytes) {
        Ok(content) => Ok(Text::Editable {
            content,
            version: WorkingFileVersion { scope: scope.to_string(), identity, blob_oid, mode },
        }),
        Err(_) => Ok(Text::Unavailable(WorkingFileUnavailable::NotUtf8)),
    }
}

fn read_result(path: &str, text: Text) -> WorkingFileRead {
    match text {
        Text::Editable { content, version } => {
            WorkingFileRead::Editable { path: path.to_string(), content, version }
        }
        Text::Unavailable(reason) => {
            WorkingFileRead::Unavailable { path: path.to_string(), reason }
        }
    }
}

#[cfg(unix)]
mod platform {
    use std::ffi::{OsStr, OsString};
    use std::io::{Read, Write};
    use std::os::fd::OwnedFd;
    use std::os::unix::fs::{FileExt, MetadataExt, PermissionsExt};
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use rustix::fs::{AtFlags, Mode, OFlags, fstat, open, openat, renameat, statat, unlinkat};
    use sha2::{Digest, Sha256};
    use shared_errors::Error;
    use shared_types::{
        WorkingFileRead, WorkingFileSave, WorkingFileSaveRequest, WorkingFileUnavailable,
        WorkingFileVersion,
    };

    use super::{
        GIT_DIRECTORY, NESTED_REPOSITORY_REASON, NO_FILE_NAME_REASON, PERMISSION_BITS,
        PUBLISHED_CHANGED_DETAIL, PUBLISHED_REPLACED_DETAIL, READ_OPERATION, TEMPORARY_ATTEMPTS,
        TEMPORARY_NAME_REASON, TEMPORARY_PREFIX, TEMPORARY_REPLACED_REASON, Text, WRITE_OPERATION,
        WorkingFileAgainstPointer, WorkingFileInspection, WorkingImageInspection, decode, digest,
        published, read_result, unavailable_reason, unsupported, working_file_error,
    };

    const HASH_CHUNK_BYTES: usize = 64 * 1024;

    static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);

    struct Found {
        root: OwnedFd,
        parent: OwnedFd,
        file: std::fs::File,
        mode: u32,
        identity: String,
    }

    enum Located {
        Found(Found),
        Unavailable(WorkingFileUnavailable),
    }

    fn io(operation: &'static str, path: &str, error: std::io::Error) -> Error {
        working_file_error(operation, path, error.to_string())
    }

    fn is_absent(error: rustix::io::Errno) -> bool {
        error == rustix::io::Errno::NOENT || error == rustix::io::Errno::NOTDIR
    }

    fn is_type_refusal(error: rustix::io::Errno) -> bool {
        error == rustix::io::Errno::LOOP || error == rustix::io::Errno::NOTDIR
    }

    fn node_identity(metadata: &std::fs::Metadata) -> Result<String, Error> {
        let text = format!(
            "{}:{}:{}:{}:{}",
            metadata.dev(),
            metadata.ino(),
            metadata.size(),
            metadata.mtime(),
            metadata.mtime_nsec()
        );
        digest(text.as_bytes())
    }

    fn directory_identity(descriptor: &OwnedFd, path: &str) -> Result<String, Error> {
        let stat = fstat(descriptor).map_err(|error| io(READ_OPERATION, path, error.into()))?;
        digest(format!("{}:{}", stat.st_dev, stat.st_ino).as_bytes())
    }

    fn nested_repository(parent: &OwnedFd, path: &str) -> Result<bool, Error> {
        match statat(parent, GIT_DIRECTORY, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Ok(true),
            Err(error) if error == rustix::io::Errno::NOENT => Ok(false),
            Err(error) => Err(io(READ_OPERATION, path, error.into())),
        }
    }

    fn descend(parent: &OwnedFd, name: &OsStr, path: &str) -> Result<Option<OwnedFd>, Error> {
        match openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(descriptor) => Ok(Some(descriptor)),
            Err(error) if is_absent(error) || is_type_refusal(error) => Ok(None),
            Err(error) => Err(io(READ_OPERATION, path, error.into())),
        }
    }

    fn absence_reason(
        parent: &OwnedFd,
        name: &OsStr,
        path: &str,
    ) -> Result<WorkingFileUnavailable, Error> {
        match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Ok(WorkingFileUnavailable::NotRegularFile),
            Err(error) if is_absent(error) => Ok(WorkingFileUnavailable::Missing),
            Err(error) => Err(io(READ_OPERATION, path, error.into())),
        }
    }

    fn open_leaf(
        root: OwnedFd,
        parent: OwnedFd,
        name: &OsStr,
        path: &str,
    ) -> Result<Located, Error> {
        let descriptor = match openat(
            &parent,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        ) {
            Ok(descriptor) => descriptor,
            Err(error) if error == rustix::io::Errno::NOENT => {
                return Ok(Located::Unavailable(WorkingFileUnavailable::Missing));
            }
            Err(error) if is_type_refusal(error) => {
                return Ok(Located::Unavailable(WorkingFileUnavailable::NotRegularFile));
            }
            Err(error) => return Err(io(READ_OPERATION, path, error.into())),
        };
        let file = std::fs::File::from(descriptor);
        let metadata = file.metadata().map_err(|error| io(READ_OPERATION, path, error))?;
        if !metadata.is_file() {
            return Ok(Located::Unavailable(WorkingFileUnavailable::NotRegularFile));
        }
        let mode = metadata.permissions().mode() & PERMISSION_BITS;
        let identity = node_identity(&metadata)?;
        Ok(Located::Found(Found { root, parent, file, mode, identity }))
    }

    fn open_root(root: &Path, path: &str) -> Result<OwnedFd, Error> {
        open(
            root,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| io(READ_OPERATION, path, error.into()))
    }

    fn locate(root: &Path, relative: &Path, path: &str) -> Result<Located, Error> {
        let anchor = open_root(root, path)?;
        let mut parent = anchor.try_clone().map_err(|error| io(READ_OPERATION, path, error))?;
        let mut components = relative.components().peekable();
        while let Some(component) = components.next() {
            let name = component.as_os_str();
            if components.peek().is_none() {
                return open_leaf(anchor, parent, name, path);
            }
            match descend(&parent, name, path)? {
                Some(descriptor) => parent = descriptor,
                None => return Ok(Located::Unavailable(absence_reason(&parent, name, path)?)),
            }
            if nested_repository(&parent, path)? {
                return Err(unsupported(path, NESTED_REPOSITORY_REASON));
            }
        }
        Err(unsupported(path, NO_FILE_NAME_REASON))
    }

    fn slurp(file: &std::fs::File, path: &str, limit: usize) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::new();
        file.take((limit as u64).saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| io(READ_OPERATION, path, error))?;
        Ok(bytes)
    }

    fn expect_version(
        found: &Found,
        path: &str,
        scope: &str,
        expected: &WorkingFileVersion,
    ) -> Result<(), Error> {
        let bytes = slurp(&found.file, path, super::MAX_EDIT_BYTES)?;
        match decode(bytes, found.mode, scope, found.identity.clone())? {
            Text::Unavailable(reason) => Err(unsupported(path, unavailable_reason(reason))),
            Text::Editable { version, .. } if &version != expected => {
                Err(Error::WorkingFileStale { path: path.to_string() })
            }
            Text::Editable { .. } => Ok(()),
        }
    }

    fn barrier(
        root: &Path,
        relative: &Path,
        path: &str,
        scope: &str,
        expected: &WorkingFileVersion,
        found: &Found,
    ) -> Result<(), Error> {
        let again = match locate(root, relative, path)? {
            Located::Unavailable(_) => {
                return Err(Error::WorkingFileStale { path: path.to_string() });
            }
            Located::Found(again) => again,
        };
        if directory_identity(&again.root, path)? != directory_identity(&found.root, path)?
            || directory_identity(&again.parent, path)? != directory_identity(&found.parent, path)?
        {
            return Err(Error::WorkingFileStale { path: path.to_string() });
        }
        expect_version(&again, path, scope, expected)
    }

    pub(super) fn read_source(
        root: &Path,
        relative: &Path,
        path: &str,
        scope: &str,
    ) -> Result<WorkingFileRead, Error> {
        match locate(root, relative, path)? {
            Located::Unavailable(reason) => {
                Ok(WorkingFileRead::Unavailable { path: path.to_string(), reason })
            }
            Located::Found(found) => {
                let bytes = slurp(&found.file, path, super::MAX_EDIT_BYTES)?;
                Ok(read_result(path, decode(bytes, found.mode, scope, found.identity)?))
            }
        }
    }

    pub(super) fn inspect_source(
        root: &Path,
        relative: &Path,
        path: &str,
    ) -> Result<WorkingFileInspection, Error> {
        match inspect_source_bounded(root, relative, path, super::MAX_EDIT_BYTES)? {
            WorkingImageInspection::Ready(inspection) => Ok(inspection),
            WorkingImageInspection::TooLarge { .. } => {
                Err(unsupported(path, super::TOO_LARGE_REASON))
            }
            WorkingImageInspection::Unavailable(reason) => {
                Err(unsupported(path, unavailable_reason(reason)))
            }
        }
    }

    pub(super) fn inspect_source_bounded(
        root: &Path,
        relative: &Path,
        path: &str,
        limit: usize,
    ) -> Result<WorkingImageInspection, Error> {
        let found = match locate(root, relative, path)? {
            Located::Found(found) => found,
            Located::Unavailable(reason) => return Ok(WorkingImageInspection::Unavailable(reason)),
        };
        let metadata = found.file.metadata().map_err(|error| io(READ_OPERATION, path, error))?;
        if metadata.len() > limit as u64 {
            return Ok(WorkingImageInspection::TooLarge { size: metadata.len() });
        }
        let modified = metadata.modified().map_err(|error| io(READ_OPERATION, path, error))?;
        let bytes = slurp(&found.file, path, limit)?;
        let latest = found.file.metadata().map_err(|error| io(READ_OPERATION, path, error))?;
        if bytes.len() > limit || latest.len() > limit as u64 {
            return Ok(WorkingImageInspection::TooLarge {
                size: latest.len().max(bytes.len() as u64),
            });
        }
        if bytes.len() != metadata.len() as usize {
            return Err(Error::WorkingFileStale { path: path.to_string() });
        }
        let again = match locate(root, relative, path)? {
            Located::Found(again) => again,
            Located::Unavailable(_) => {
                return Err(Error::WorkingFileStale { path: path.to_string() });
            }
        };
        let current = again.file.metadata().map_err(|error| io(READ_OPERATION, path, error))?;
        if current.len() > limit as u64 {
            return Ok(WorkingImageInspection::TooLarge { size: current.len() });
        }
        if directory_identity(&found.root, path)? != directory_identity(&again.root, path)?
            || directory_identity(&found.parent, path)? != directory_identity(&again.parent, path)?
            || found.identity != again.identity
            || found.mode != again.mode
        {
            return Err(Error::WorkingFileStale { path: path.to_string() });
        }
        Ok(WorkingImageInspection::Ready(WorkingFileInspection {
            bytes,
            mode: found.mode,
            modified,
        }))
    }

    pub(super) fn hash_against(
        root: &Path,
        relative: &Path,
        path: &str,
        size: u64,
        sha256_hex: &str,
        checkpoint: &dyn Fn() -> Result<(), Error>,
    ) -> Result<WorkingFileAgainstPointer, Error> {
        let found = match locate(root, relative, path)? {
            Located::Found(found) => found,
            Located::Unavailable(_) => return Ok(WorkingFileAgainstPointer::Different),
        };
        let metadata = found.file.metadata().map_err(|error| io(READ_OPERATION, path, error))?;
        if metadata.len() != size {
            return Ok(WorkingFileAgainstPointer::Different);
        }
        let mut file = found.file;
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; HASH_CHUNK_BYTES];
        loop {
            checkpoint()?;
            let read = file.read(&mut buffer).map_err(|error| io(READ_OPERATION, path, error))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        if format!("{:x}", hasher.finalize()) == sha256_hex {
            Ok(WorkingFileAgainstPointer::Matches)
        } else {
            Ok(WorkingFileAgainstPointer::Different)
        }
    }

    pub(super) fn write_source(
        root: &Path,
        relative: &Path,
        request: &WorkingFileSaveRequest,
        scope: &str,
    ) -> Result<WorkingFileSave, Error> {
        let path = request.path.as_str();
        let name = relative
            .file_name()
            .ok_or_else(|| unsupported(path, NO_FILE_NAME_REASON))?
            .to_os_string();
        let found = match locate(root, relative, path)? {
            Located::Unavailable(reason) => {
                return Err(unsupported(path, unavailable_reason(reason)));
            }
            Located::Found(found) => found,
        };
        expect_version(&found, path, scope, &request.version)?;
        let (temporary, descriptor) = create_temporary(&found.parent, path, found.mode)?;
        if let Err(error) = fill(&descriptor, request.content.as_bytes(), found.mode, path) {
            return Err(discard(&found.parent, &temporary, path, error));
        }
        if let Err(error) = barrier(root, relative, path, scope, &request.version, &found) {
            return Err(discard(&found.parent, &temporary, path, error));
        }
        // NGG-201: renameat is not a compare-and-swap. The barrier narrows, but
        // cannot close, the window between the final check and publication.
        verify_temporary(&found.parent, temporary.as_os_str(), &descriptor, path)?;
        if let Err(error) =
            renameat(&found.parent, temporary.as_os_str(), &found.parent, name.as_os_str())
        {
            let failure = io(WRITE_OPERATION, path, error.into());
            return Err(discard(&found.parent, &temporary, path, failure));
        }
        std::fs::File::from(
            found.parent.try_clone().map_err(|error| io(WRITE_OPERATION, path, error))?,
        )
        .sync_all()
        .map_err(|error| published(path, &error.to_string()))?;
        let identity =
            confirm(&found.parent, name.as_os_str(), &descriptor, &request.content, path)?;
        Ok(WorkingFileSave {
            path: path.to_string(),
            version: WorkingFileVersion {
                scope: scope.to_string(),
                identity,
                blob_oid: digest(request.content.as_bytes())?,
                mode: found.mode,
            },
        })
    }

    fn verify_temporary(
        parent: &OwnedFd,
        temporary: &OsStr,
        descriptor: &std::fs::File,
        path: &str,
    ) -> Result<(), Error> {
        let held = fstat(descriptor).map_err(|error| io(WRITE_OPERATION, path, error.into()))?;
        let named = statat(parent, temporary, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| io(WRITE_OPERATION, path, error.into()))?;
        if held.st_dev != named.st_dev || held.st_ino != named.st_ino {
            return Err(unsupported(path, TEMPORARY_REPLACED_REASON));
        }
        Ok(())
    }

    fn confirm(
        parent: &OwnedFd,
        name: &OsStr,
        descriptor: &std::fs::File,
        content: &str,
        path: &str,
    ) -> Result<String, Error> {
        let held = fstat(descriptor).map_err(|error| published(path, &error.to_string()))?;
        let named = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| published(path, &error.to_string()))?;
        if held.st_dev != named.st_dev || held.st_ino != named.st_ino {
            return Err(published(path, PUBLISHED_REPLACED_DETAIL));
        }
        let metadata =
            descriptor.metadata().map_err(|error| published(path, &error.to_string()))?;
        if metadata.len() != content.len() as u64 {
            return Err(published(path, PUBLISHED_CHANGED_DETAIL));
        }
        let mut bytes = vec![0u8; content.len()];
        descriptor
            .read_exact_at(&mut bytes, 0)
            .map_err(|error| published(path, &error.to_string()))?;
        if bytes != content.as_bytes() {
            return Err(published(path, PUBLISHED_CHANGED_DETAIL));
        }
        node_identity(&metadata)
    }

    fn create_temporary(
        parent: &OwnedFd,
        path: &str,
        mode: u32,
    ) -> Result<(OsString, std::fs::File), Error> {
        for _ in 0..TEMPORARY_ATTEMPTS {
            let candidate = temporary_name(path, mode)?;
            match openat(
                parent,
                candidate.as_os_str(),
                OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            ) {
                Ok(descriptor) => return Ok((candidate, std::fs::File::from(descriptor))),
                Err(error) if error == rustix::io::Errno::EXIST => continue,
                Err(error) => return Err(io(WRITE_OPERATION, path, error.into())),
            }
        }
        Err(unsupported(path, TEMPORARY_NAME_REASON))
    }

    fn temporary_name(path: &str, mode: u32) -> Result<OsString, Error> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| working_file_error(WRITE_OPERATION, path, error.to_string()))?;
        let sequence = NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed);
        let process = std::process::id();
        Ok(OsString::from(format!(
            "{TEMPORARY_PREFIX}{process}-{}-{sequence}-{mode:o}",
            stamp.as_nanos()
        )))
    }

    fn fill(file: &std::fs::File, bytes: &[u8], mode: u32, path: &str) -> Result<(), Error> {
        let mut sink = file;
        sink.write_all(bytes).map_err(|error| io(WRITE_OPERATION, path, error))?;
        file.set_permissions(std::fs::Permissions::from_mode(mode))
            .map_err(|error| io(WRITE_OPERATION, path, error))?;
        file.sync_all().map_err(|error| io(WRITE_OPERATION, path, error))
    }

    fn discard(parent: &OwnedFd, temporary: &OsString, path: &str, error: Error) -> Error {
        match unlinkat(parent, temporary.as_os_str(), AtFlags::empty()) {
            Ok(()) => error,
            Err(removal) => working_file_error(
                WRITE_OPERATION,
                path,
                format!("{error}; the temporary file could not be removed: {removal}"),
            ),
        }
    }
}

#[cfg(not(unix))]
mod platform {
    use std::path::Path;

    use shared_errors::Error;
    use shared_types::{
        WorkingFileRead, WorkingFileSave, WorkingFileSaveRequest, WorkingFileUnavailable,
    };

    use super::{
        UNSUPPORTED_PLATFORM_REASON, WorkingFileAgainstPointer, WorkingFileInspection,
        WorkingImageInspection, unsupported,
    };

    pub(super) fn inspect_source(
        _root: &Path,
        _relative: &Path,
        path: &str,
    ) -> Result<WorkingFileInspection, Error> {
        Err(unsupported(path, UNSUPPORTED_PLATFORM_REASON))
    }

    pub(super) fn inspect_source_bounded(
        _root: &Path,
        _relative: &Path,
        path: &str,
        _limit: usize,
    ) -> Result<WorkingImageInspection, Error> {
        Err(unsupported(path, UNSUPPORTED_PLATFORM_REASON))
    }

    pub(super) fn read_source(
        _root: &Path,
        _relative: &Path,
        path: &str,
        _scope: &str,
    ) -> Result<WorkingFileRead, Error> {
        Ok(WorkingFileRead::Unavailable {
            path: path.to_string(),
            reason: WorkingFileUnavailable::UnsupportedPlatform,
        })
    }

    pub(super) fn write_source(
        _root: &Path,
        _relative: &Path,
        request: &WorkingFileSaveRequest,
        _scope: &str,
    ) -> Result<WorkingFileSave, Error> {
        Err(unsupported(&request.path, UNSUPPORTED_PLATFORM_REASON))
    }

    pub(super) fn hash_against(
        _root: &Path,
        _relative: &Path,
        path: &str,
        _size: u64,
        _sha256_hex: &str,
        _checkpoint: &dyn Fn() -> Result<(), Error>,
    ) -> Result<WorkingFileAgainstPointer, Error> {
        Err(unsupported(path, UNSUPPORTED_PLATFORM_REASON))
    }
}
