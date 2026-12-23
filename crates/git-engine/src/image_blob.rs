use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use git2::{ErrorCode, ObjectType, Oid, Repository};
use serde::Deserialize;
use shared_errors::Error;
use shared_types::ImageBlobRead;
use tempfile::{Builder, TempDir, TempPath};

use crate::repository::{git_err, open_repository};
use crate::validation::validated_oid;

pub const MAX_IMAGE_BLOB_BYTES: usize = 4 * 1024 * 1024;
pub const EXCALIDRAW_MIME: &str = "application/vnd.excalidraw+json";
const EXCALIDRAW_KIND: &str = "excalidraw";
const EXCALIDRAW_SUFFIXES: [&[u8]; 2] = [b".excalidraw", b".excalidraw.json"];
const MAX_IMAGE_SNAPSHOT_ENTRIES: usize = 1024;
const SNAPSHOT_BYTE_BUDGET_IMAGES: usize = 256;
const MAX_IMAGE_SNAPSHOT_BYTES: usize = SNAPSHOT_BYTE_BUDGET_IMAGES * MAX_IMAGE_BLOB_BYTES;
const MAX_IMAGE_SNAPSHOT_LOCATORS: usize = 1024;
const SNAPSHOT_FILE_PREFIX: &str = "gitvane-image-snapshot-";
const SNAPSHOT_ROOT_NAME: &str = "gitvane-image-snapshots";
const SNAPSHOT_DIR_PREFIX: &str = "process-";
const SNAPSHOT_SWEEP_LOCK_FILE: &str = "sweep.lock";
const SNAPSHOT_OWNER_LOCK_FILE: &str = "owner.lock";
const SNAPSHOT_DIRECTORY_MODE: u32 = 0o700;
const SNAPSHOT_OTHER_ACCESS_BITS: u32 = 0o077;
const SNAPSHOT_FILE_MODE: u32 = 0o600;
const SNAPSHOT_OPERATION: &str = "image_blob_snapshot";
const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";

type SnapshotKey = (PathBuf, Oid);

struct SnapshotEntry {
    path: TempPath,
    size: usize,
}

struct SnapshotDirectory {
    directory: TempDir,
    _lock: File,
}

pub(crate) struct SnapshotStore {
    entries: HashMap<SnapshotKey, SnapshotEntry>,
    insertion_order: VecDeque<SnapshotKey>,
    locator_paths: HashMap<SnapshotKey, String>,
    locator_order: VecDeque<SnapshotKey>,
    pinned: HashMap<SnapshotKey, usize>,
    total_bytes: usize,
    directory: Option<SnapshotDirectory>,
}

pub(crate) enum SnapshotRead {
    Bytes(Vec<u8>),
    Path(String),
    Missing,
}

enum SnapshotSource {
    File { file: File, size: usize },
    Locator(String),
    Missing,
}

impl SnapshotSource {
    fn read(self) -> Result<SnapshotRead, Error> {
        match self {
            Self::File { mut file, size } => {
                let mut bytes = vec![0; size];
                file.read_exact(&mut bytes).map_err(snapshot_error)?;
                Ok(SnapshotRead::Bytes(bytes))
            }
            Self::Locator(path) => Ok(SnapshotRead::Path(path)),
            Self::Missing => Ok(SnapshotRead::Missing),
        }
    }
}

pub(crate) struct SnapshotBatch<'store> {
    store: &'store Mutex<SnapshotStore>,
    held: HashSet<SnapshotKey>,
}

static SNAPSHOTS: OnceLock<Mutex<SnapshotStore>> = OnceLock::new();

fn snapshot_error(detail: impl ToString) -> Error {
    Error::Repo { operation: SNAPSHOT_OPERATION, path: None, detail: detail.to_string() }
}

pub(crate) fn snapshots() -> &'static Mutex<SnapshotStore> {
    SNAPSHOTS.get_or_init(|| Mutex::new(SnapshotStore::new()))
}

fn repository_key(repo: &Repository) -> Result<PathBuf, Error> {
    repo.path().canonicalize().map_err(snapshot_error)
}

fn write_snapshot_file(directory: &Path, bytes: &[u8]) -> Result<SnapshotEntry, Error> {
    let mut file = Builder::new()
        .prefix(SNAPSHOT_FILE_PREFIX)
        .tempfile_in(directory)
        .map_err(snapshot_error)?;
    file.write_all(bytes).map_err(snapshot_error)?;
    Ok(SnapshotEntry { path: file.into_temp_path(), size: bytes.len() })
}

impl SnapshotDirectory {
    fn new() -> Result<Self, Error> {
        Self::new_in(&std::env::temp_dir().join(SNAPSHOT_ROOT_NAME))
    }

    fn new_in(root: &Path) -> Result<Self, Error> {
        match fs::DirBuilder::new().mode(SNAPSHOT_DIRECTORY_MODE).create(root) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(snapshot_error(error)),
        }
        let metadata = fs::symlink_metadata(root).map_err(snapshot_error)?;
        if !metadata.is_dir()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.permissions().mode() & SNAPSHOT_OTHER_ACCESS_BITS != 0
        {
            return Err(snapshot_error("snapshot directory is not private"));
        }
        let sweep_lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(SNAPSHOT_FILE_MODE)
            .custom_flags(libc::O_NOFOLLOW)
            .open(root.join(SNAPSHOT_SWEEP_LOCK_FILE))
            .map_err(snapshot_error)?;
        rustix::fs::flock(&sweep_lock, rustix::fs::FlockOperation::LockExclusive)
            .map_err(snapshot_error)?;
        Self::sweep(root)?;
        let directory =
            Builder::new().prefix(SNAPSHOT_DIR_PREFIX).tempdir_in(root).map_err(snapshot_error)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(SNAPSHOT_FILE_MODE)
            .open(directory.path().join(SNAPSHOT_OWNER_LOCK_FILE))
            .map_err(snapshot_error)?;
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive)
            .map_err(snapshot_error)?;
        Ok(Self { directory, _lock: lock })
    }

    fn sweep(root: &Path) -> Result<(), Error> {
        for entry in fs::read_dir(root).map_err(snapshot_error)? {
            let entry = entry.map_err(snapshot_error)?;
            let name = entry.file_name();
            let Some(suffix) =
                name.to_str().and_then(|name| name.strip_prefix(SNAPSHOT_DIR_PREFIX))
            else {
                continue;
            };
            if suffix.is_empty() || !suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
                continue;
            }
            let metadata = fs::symlink_metadata(entry.path()).map_err(snapshot_error)?;
            if !metadata.is_dir() || metadata.uid() != unsafe { libc::geteuid() } {
                continue;
            }
            let lock = match OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(entry.path().join(SNAPSHOT_OWNER_LOCK_FILE))
            {
                Ok(lock) => Some(lock),
                Err(error) if error.kind() == ErrorKind::NotFound => None,
                Err(error) => return Err(snapshot_error(error)),
            };
            if let Some(lock) = &lock {
                if !lock.metadata().map_err(snapshot_error)?.is_file() {
                    continue;
                }
                match rustix::fs::flock(lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
                {
                    Ok(()) => {}
                    Err(error) if error.kind() == ErrorKind::WouldBlock => continue,
                    Err(error) => return Err(snapshot_error(error)),
                }
            }
            fs::remove_dir_all(entry.path()).map_err(snapshot_error)?;
        }
        Ok(())
    }
}

pub(crate) fn begin_snapshot_batch() -> SnapshotBatch<'static> {
    SnapshotBatch::new(snapshots())
}

impl SnapshotStore {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            insertion_order: VecDeque::new(),
            locator_paths: HashMap::new(),
            locator_order: VecDeque::new(),
            pinned: HashMap::new(),
            total_bytes: 0,
            directory: None,
        }
    }

    fn directory(&mut self) -> Result<PathBuf, Error> {
        if self.directory.is_none() {
            self.directory = Some(SnapshotDirectory::new()?);
        }
        self.directory
            .as_ref()
            .map(|directory| directory.directory.path().to_path_buf())
            .ok_or_else(|| snapshot_error("snapshot directory missing"))
    }

    fn pin(&mut self, held: &mut HashSet<SnapshotKey>, key: SnapshotKey) {
        if held.insert(key.clone()) {
            *self.pinned.entry(key).or_insert(0) += 1;
        }
    }

    fn unpin(&mut self, key: SnapshotKey) -> Result<(), Error> {
        let count =
            self.pinned.get_mut(&key).ok_or_else(|| snapshot_error("snapshot pin missing"))?;
        *count = count.checked_sub(1).ok_or_else(|| snapshot_error("snapshot pin inconsistent"))?;
        if *count == 0 {
            self.pinned.remove(&key);
        }
        Ok(())
    }

    fn evict_oldest_unpinned(&mut self) -> Result<Option<SnapshotEntry>, Error> {
        let Some(position) =
            self.insertion_order.iter().position(|candidate| !self.pinned.contains_key(candidate))
        else {
            return Ok(None);
        };
        let oldest = self
            .insertion_order
            .remove(position)
            .ok_or_else(|| snapshot_error("snapshot order missing"))?;
        let removed =
            self.entries.remove(&oldest).ok_or_else(|| snapshot_error("snapshot entry missing"))?;
        self.total_bytes = self
            .total_bytes
            .checked_sub(removed.size)
            .ok_or_else(|| snapshot_error("snapshot size inconsistent"))?;
        Ok(Some(removed))
    }

    fn admit_entry(
        &mut self,
        key: &SnapshotKey,
        entry: SnapshotEntry,
        evicted: &mut Vec<SnapshotEntry>,
    ) -> Result<Option<SnapshotEntry>, Error> {
        while self.total_bytes > MAX_IMAGE_SNAPSHOT_BYTES - entry.size
            || self.entries.len() >= MAX_IMAGE_SNAPSHOT_ENTRIES
        {
            match self.evict_oldest_unpinned()? {
                Some(removed) => evicted.push(removed),
                None => return Ok(Some(entry)),
            }
        }
        self.total_bytes += entry.size;
        self.insertion_order.push_back(key.clone());
        self.entries.insert(key.clone(), entry);
        Ok(None)
    }

    fn forget_oldest_unpinned_locator(&mut self) -> Result<bool, Error> {
        let Some(position) =
            self.locator_order.iter().position(|candidate| !self.pinned.contains_key(candidate))
        else {
            return Ok(false);
        };
        let oldest = self
            .locator_order
            .remove(position)
            .ok_or_else(|| snapshot_error("snapshot locator order missing"))?;
        self.locator_paths
            .remove(&oldest)
            .ok_or_else(|| snapshot_error("snapshot locator missing"))?;
        Ok(true)
    }

    fn record_locator(&mut self, key: &SnapshotKey, path: &str) -> Result<bool, Error> {
        if let Some(existing) = self.locator_paths.get_mut(key) {
            *existing = path.to_string();
            return Ok(true);
        }
        while self.locator_paths.len() >= MAX_IMAGE_SNAPSHOT_LOCATORS {
            if !self.forget_oldest_unpinned_locator()? {
                return Ok(false);
            }
        }
        self.locator_order.push_back(key.clone());
        self.locator_paths.insert(key.clone(), path.to_string());
        Ok(true)
    }

    fn source(&self, key: &SnapshotKey) -> Result<SnapshotSource, Error> {
        if let Some(entry) = self.entries.get(key) {
            return match File::open(&entry.path) {
                Ok(file) => Ok(SnapshotSource::File { file, size: entry.size }),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(SnapshotSource::Missing),
                Err(error) => Err(snapshot_error(error)),
            };
        }
        match self.locator_paths.get(key) {
            Some(path) => Ok(SnapshotSource::Locator(path.clone())),
            None => Ok(SnapshotSource::Missing),
        }
    }
}

impl<'store> SnapshotBatch<'store> {
    fn new(store: &'store Mutex<SnapshotStore>) -> Self {
        Self { store, held: HashSet::new() }
    }

    pub(crate) fn snapshot_working_blob(
        &mut self,
        repo: &Repository,
        path: &str,
        bytes: &[u8],
        limit: usize,
    ) -> Result<String, Error> {
        if bytes.len() > limit {
            return Err(snapshot_error("blob exceeds preview limit"));
        }
        let oid = Oid::hash_object_ext(ObjectType::Blob, bytes, repo.object_format())
            .map_err(|error| git_err(SNAPSHOT_OPERATION, error))?;
        let key = (repository_key(repo)?, oid);
        let store = self.store;
        let directory = {
            let mut guard = store.lock().map_err(snapshot_error)?;
            if guard.entries.contains_key(&key) {
                guard.pin(&mut self.held, key);
                return Ok(oid.to_string());
            }
            guard.directory()?
        };
        let entry = write_snapshot_file(&directory, bytes)?;
        let mut evicted = Vec::new();
        let mut guard = store.lock().map_err(snapshot_error)?;
        if guard.entries.contains_key(&key) {
            guard.pin(&mut self.held, key);
            evicted.push(entry);
            return Ok(oid.to_string());
        }
        match guard.admit_entry(&key, entry, &mut evicted)? {
            None => guard.pin(&mut self.held, key),
            Some(rejected) => {
                evicted.push(rejected);
                if guard.record_locator(&key, path)? {
                    guard.pin(&mut self.held, key);
                }
            }
        }
        Ok(oid.to_string())
    }

    pub(crate) fn release(self) -> Result<(), Error> {
        let mut guard = self.store.lock().map_err(snapshot_error)?;
        for key in self.held {
            guard.unpin(key)?;
        }
        Ok(())
    }
}

pub(crate) fn read_snapshot(
    store: &Mutex<SnapshotStore>,
    repo: &Repository,
    oid: Oid,
) -> Result<SnapshotRead, Error> {
    let key = (repository_key(repo)?, oid);
    let source = store.lock().map_err(snapshot_error)?.source(&key)?;
    source.read()
}

#[derive(Deserialize)]
struct DrawingHeader {
    #[serde(rename = "type")]
    kind: String,
}

fn is_drawing(bytes: &[u8]) -> bool {
    serde_json::from_slice::<DrawingHeader>(bytes)
        .is_ok_and(|header| header.kind == EXCALIDRAW_KIND)
}

pub fn is_drawing_path(path: &[u8]) -> bool {
    EXCALIDRAW_SUFFIXES.iter().any(|suffix| {
        path.len()
            .checked_sub(suffix.len())
            .is_some_and(|start| path[start..].eq_ignore_ascii_case(suffix))
    })
}

pub(crate) fn path_has_extension(path: &[u8], extensions: &[&[u8]]) -> bool {
    let extension = path
        .iter()
        .rposition(|byte| *byte == b'.')
        .filter(|dot| path.iter().rposition(|byte| *byte == b'/').is_none_or(|slash| *dot > slash));
    extension.is_some_and(|dot| {
        extensions.iter().any(|allowed| path[dot + 1..].eq_ignore_ascii_case(allowed))
    })
}

pub fn is_image_path(path: &[u8]) -> bool {
    is_drawing_path(path)
        || path_has_extension(
            path,
            &[b"png", b"jpg", b"jpeg", b"gif", b"webp", b"bmp", b"ico", b"svg"],
        )
}

fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else if bytes.starts_with(b"\0\0\x01\0") {
        Some("image/x-icon")
    } else if std::str::from_utf8(bytes).ok().is_some_and(is_svg) {
        Some("image/svg+xml")
    } else if is_drawing(bytes) {
        Some(EXCALIDRAW_MIME)
    } else {
        None
    }
}

fn is_svg(text: &str) -> bool {
    let mut remaining = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        if let Some(rest) = remaining.strip_prefix("<?xml") {
            let Some(end) = rest.find("?>") else {
                return false;
            };
            remaining = rest[end + 2..].trim_start();
        } else if let Some(rest) = remaining.strip_prefix("<!--") {
            let Some(end) = rest.find("-->") else {
                return false;
            };
            remaining = rest[end + 3..].trim_start();
        } else if let Some(rest) = remaining.strip_prefix("<!DOCTYPE") {
            let Some(after) = after_doctype(rest) else {
                return false;
            };
            remaining = after.trim_start();
        } else {
            break;
        }
    }
    let Some(root) = remaining.strip_prefix('<') else {
        return false;
    };
    let Some(name_end) = root
        .find(|character: char| character.is_whitespace() || character == '>' || character == '/')
    else {
        return false;
    };
    let name = &root[..name_end];
    if name == "svg" {
        return true;
    }
    let Some((prefix, "svg")) = name.split_once(':') else {
        return false;
    };
    if prefix.is_empty() || prefix.contains(':') {
        return false;
    }
    svg_namespace_declared(&root[name_end..], prefix)
}

fn svg_namespace_declared(mut attributes: &str, prefix: &str) -> bool {
    loop {
        attributes = attributes.trim_start();
        if attributes.starts_with('>') || attributes.starts_with("/>") {
            return false;
        }
        let Some(name_end) = attributes.find(|character: char| {
            character.is_whitespace() || character == '=' || character == '>' || character == '/'
        }) else {
            return false;
        };
        let name = &attributes[..name_end];
        let Some(value) = attributes[name_end..].trim_start().strip_prefix('=') else {
            return false;
        };
        let value = value.trim_start();
        let Some(quote) = value.chars().next().filter(|quote| *quote == '"' || *quote == '\'')
        else {
            return false;
        };
        let after_quote = &value[quote.len_utf8()..];
        let Some(value_end) = after_quote.find(quote) else {
            return false;
        };
        if name.strip_prefix("xmlns:") == Some(prefix) && &after_quote[..value_end] == SVG_NAMESPACE
        {
            return true;
        }
        attributes = &after_quote[value_end + quote.len_utf8()..];
    }
}

fn after_doctype(text: &str) -> Option<&str> {
    let mut depth = 0usize;
    let mut quote = None;
    for (index, byte) in text.bytes().enumerate() {
        if let Some(current) = quote {
            if byte == current {
                quote = None;
            }
            continue;
        }
        match byte {
            b'\'' | b'"' => quote = Some(byte),
            b'[' => depth += 1,
            b']' => depth = depth.checked_sub(1)?,
            b'>' if depth == 0 => return text.get(index + 1..),
            _ => {}
        }
    }
    None
}

pub fn read_image_blob(repo_path: &str, oid: &str) -> Result<ImageBlobRead, Error> {
    read_image_blob_in(snapshots(), repo_path, oid)
}

fn read_image_blob_in(
    store: &Mutex<SnapshotStore>,
    repo_path: &str,
    oid: &str,
) -> Result<ImageBlobRead, Error> {
    let oid = validated_oid(oid)?;
    let repo = open_repository(repo_path)?;
    match read_snapshot(store, &repo, oid)? {
        SnapshotRead::Bytes(bytes) => return Ok(image_blob_read(&bytes)),
        SnapshotRead::Path(path) => {
            match crate::working_file::inspect_working_image(&repo, &path)? {
                crate::working_file::WorkingImageInspection::Ready(inspection) => {
                    let current = Oid::hash_object_ext(
                        ObjectType::Blob,
                        &inspection.bytes,
                        repo.object_format(),
                    )
                    .map_err(|error| git_err(SNAPSHOT_OPERATION, error))?;
                    if current == oid {
                        return Ok(image_blob_read(&inspection.bytes));
                    }
                }
                crate::working_file::WorkingImageInspection::TooLarge { .. }
                | crate::working_file::WorkingImageInspection::Unavailable(_) => {}
            }
        }
        SnapshotRead::Missing => {}
    }
    let odb = repo.odb().map_err(|error| git_err("image_blob_odb", error))?;
    let (size, kind) = match odb.read_header(oid) {
        Ok(header) => header,
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(ImageBlobRead::Unavailable);
        }
        Err(error) => return Err(git_err("image_blob_header", error)),
    };
    if kind != ObjectType::Blob {
        return Err(Error::Validation {
            reason: "image preview object must be a blob".to_string(),
        });
    }
    if size > MAX_IMAGE_BLOB_BYTES {
        return Ok(ImageBlobRead::TooLarge { size: size as u64 });
    }
    let blob = repo.find_blob(oid).map_err(|error| git_err("image_blob_read", error))?;
    match crate::lfs_pointer::resolve_pointer_content(&repo, blob.content(), MAX_IMAGE_BLOB_BYTES)?
    {
        crate::lfs_pointer::PointerContent::NotAPointer => Ok(image_blob_read(blob.content())),
        crate::lfs_pointer::PointerContent::Found { bytes, .. } => Ok(image_blob_read(&bytes)),
        crate::lfs_pointer::PointerContent::NotOnComputer { size } => {
            Ok(ImageBlobRead::LfsNotDownloaded { size })
        }
        crate::lfs_pointer::PointerContent::Damaged { size } => {
            Ok(ImageBlobRead::LfsDamaged { size })
        }
        crate::lfs_pointer::PointerContent::TooLarge { size } => {
            Ok(ImageBlobRead::TooLarge { size })
        }
    }
}

pub(crate) fn image_blob_read(bytes: &[u8]) -> ImageBlobRead {
    let size = bytes.len();
    if size > MAX_IMAGE_BLOB_BYTES {
        return ImageBlobRead::TooLarge { size: size as u64 };
    }
    let Some(mime_type) = image_mime(bytes) else {
        return ImageBlobRead::Unsupported { size: size as u64 };
    };
    ImageBlobRead::Ready {
        mime_type: mime_type.to_string(),
        bytes: bytes.to_vec(),
        size: size as u64,
    }
}

#[cfg(test)]
#[path = "../tests/unit/image_blob.rs"]
mod image_blob_tests;
