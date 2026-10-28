use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

use git2::{ErrorCode, ObjectType, Oid, Repository, StatusOptions};
use shared_errors::Error;
use shared_types::ImageBlobRead;

use crate::repository::{git_err, open_repository};
use crate::validation::validated_oid;

pub const MAX_IMAGE_BLOB_BYTES: usize = 4 * 1024 * 1024;
const MAX_IMAGE_SNAPSHOT_ENTRIES: usize = 256;
const MAX_IMAGE_SNAPSHOT_BYTES: usize = MAX_IMAGE_SNAPSHOT_ENTRIES * MAX_IMAGE_BLOB_BYTES;
const MAX_IMAGE_SNAPSHOT_LOCATORS: usize = 256;
const SNAPSHOT_OPERATION: &str = "image_blob_snapshot";
const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";

struct SnapshotEntry {
    file: File,
    size: usize,
}

struct SnapshotStore {
    entries: HashMap<(PathBuf, Oid), SnapshotEntry>,
    insertion_order: VecDeque<(PathBuf, Oid)>,
    locator_paths: HashMap<(PathBuf, Oid), String>,
    locator_order: VecDeque<(PathBuf, Oid)>,
    total_bytes: usize,
}

enum SnapshotRead {
    Bytes(Vec<u8>),
    Path(String),
    Missing,
}

pub(crate) struct SnapshotBatch {
    store: MutexGuard<'static, SnapshotStore>,
    protected: HashSet<(PathBuf, Oid)>,
}

static SNAPSHOTS: OnceLock<Mutex<SnapshotStore>> = OnceLock::new();

fn snapshot_error(detail: impl ToString) -> Error {
    Error::Repo { operation: SNAPSHOT_OPERATION, path: None, detail: detail.to_string() }
}

fn snapshots() -> &'static Mutex<SnapshotStore> {
    SNAPSHOTS.get_or_init(|| {
        Mutex::new(SnapshotStore {
            entries: HashMap::new(),
            insertion_order: VecDeque::new(),
            locator_paths: HashMap::new(),
            locator_order: VecDeque::new(),
            total_bytes: 0,
        })
    })
}

fn repository_key(repo: &Repository) -> Result<PathBuf, Error> {
    repo.path().canonicalize().map_err(snapshot_error)
}

pub(crate) fn begin_snapshot_batch() -> Result<SnapshotBatch, Error> {
    Ok(SnapshotBatch {
        store: snapshots().lock().map_err(snapshot_error)?,
        protected: HashSet::new(),
    })
}

impl SnapshotBatch {
    pub(crate) fn snapshot_working_image(
        &mut self,
        repo: &Repository,
        path: &str,
        bytes: &[u8],
    ) -> Result<String, Error> {
        if bytes.len() > MAX_IMAGE_BLOB_BYTES {
            return Err(snapshot_error("image exceeds preview limit"));
        }
        let oid = Oid::hash_object(ObjectType::Blob, bytes)
            .map_err(|error| git_err(SNAPSHOT_OPERATION, error))?;
        let key = (repository_key(repo)?, oid);
        if self.store.entries.contains_key(&key) {
            self.protected.insert(key);
            return Ok(oid.to_string());
        }
        while self.store.total_bytes > MAX_IMAGE_SNAPSHOT_BYTES - bytes.len()
            || self.store.entries.len() >= MAX_IMAGE_SNAPSHOT_ENTRIES
        {
            let Some(position) = self
                .store
                .insertion_order
                .iter()
                .position(|candidate| !self.protected.contains(candidate))
            else {
                self.record_locator(key.clone(), path)?;
                return Ok(oid.to_string());
            };
            let oldest = self
                .store
                .insertion_order
                .remove(position)
                .ok_or_else(|| snapshot_error("snapshot order missing"))?;
            let removed = self
                .store
                .entries
                .remove(&oldest)
                .ok_or_else(|| snapshot_error("snapshot entry missing"))?;
            self.store.total_bytes = self
                .store
                .total_bytes
                .checked_sub(removed.size)
                .ok_or_else(|| snapshot_error("snapshot size inconsistent"))?;
        }
        let mut file = tempfile::tempfile().map_err(snapshot_error)?;
        file.write_all(bytes).map_err(snapshot_error)?;
        self.store.total_bytes += bytes.len();
        self.store.insertion_order.push_back(key.clone());
        self.store.entries.insert(key.clone(), SnapshotEntry { file, size: bytes.len() });
        self.protected.insert(key);
        Ok(oid.to_string())
    }

    fn record_locator(&mut self, key: (PathBuf, Oid), path: &str) -> Result<(), Error> {
        if let Some(existing) = self.store.locator_paths.get_mut(&key) {
            *existing = path.to_string();
        } else {
            while self.store.locator_paths.len() >= MAX_IMAGE_SNAPSHOT_LOCATORS {
                let Some(position) = self
                    .store
                    .locator_order
                    .iter()
                    .position(|candidate| !self.protected.contains(candidate))
                else {
                    return Ok(());
                };
                let oldest = self
                    .store
                    .locator_order
                    .remove(position)
                    .ok_or_else(|| snapshot_error("snapshot locator order missing"))?;
                self.store
                    .locator_paths
                    .remove(&oldest)
                    .ok_or_else(|| snapshot_error("snapshot locator missing"))?;
            }
            self.store.locator_order.push_back(key.clone());
            self.store.locator_paths.insert(key.clone(), path.to_string());
        }
        self.protected.insert(key);
        Ok(())
    }
}

fn read_snapshot(repo: &Repository, oid: Oid) -> Result<SnapshotRead, Error> {
    let key = (repository_key(repo)?, oid);
    let mut store = snapshots().lock().map_err(snapshot_error)?;
    if let Some(entry) = store.entries.get_mut(&key) {
        entry.file.seek(SeekFrom::Start(0)).map_err(snapshot_error)?;
        let mut bytes = vec![0; entry.size];
        entry.file.read_exact(&mut bytes).map_err(snapshot_error)?;
        return Ok(SnapshotRead::Bytes(bytes));
    }
    match store.locator_paths.get(&key) {
        Some(path) => Ok(SnapshotRead::Path(path.clone())),
        None => Ok(SnapshotRead::Missing),
    }
}

fn find_working_image_by_oid(repo: &Repository, oid: Oid) -> Result<Option<ImageBlobRead>, Error> {
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(true)
        .recurse_ignored_dirs(true);
    let statuses =
        repo.statuses(Some(&mut options)).map_err(|error| git_err(SNAPSHOT_OPERATION, error))?;
    for entry in statuses.iter() {
        let path = match entry.index_to_workdir() {
            Some(delta) => delta.new_file().path_bytes(),
            None => Some(entry.path_bytes()),
        };
        let Some(path) = path.filter(|path| is_image_path(path)) else {
            continue;
        };
        let identity = crate::path_identity::encode(path);
        match crate::working_file::inspect_working_image(repo, &identity)? {
            crate::working_file::WorkingImageInspection::Ready(inspection) => {
                let current = Oid::hash_object(ObjectType::Blob, &inspection.bytes)
                    .map_err(|error| git_err(SNAPSHOT_OPERATION, error))?;
                if current == oid {
                    return Ok(Some(image_blob_read(&inspection.bytes)));
                }
            }
            crate::working_file::WorkingImageInspection::TooLarge { .. }
            | crate::working_file::WorkingImageInspection::Unavailable(_) => {}
        }
    }
    Ok(None)
}

pub(crate) fn is_image_path(path: &[u8]) -> bool {
    let extension = path
        .iter()
        .rposition(|byte| *byte == b'.')
        .filter(|dot| path.iter().rposition(|byte| *byte == b'/').is_none_or(|slash| *dot > slash));
    extension.is_some_and(|dot| {
        [b"png".as_slice(), b"jpg", b"jpeg", b"gif", b"webp", b"bmp", b"ico", b"svg"]
            .iter()
            .any(|allowed| path[dot + 1..].eq_ignore_ascii_case(allowed))
    })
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
    let oid = validated_oid(oid)?;
    let repo = open_repository(repo_path)?;
    match read_snapshot(&repo, oid)? {
        SnapshotRead::Bytes(bytes) => return Ok(image_blob_read(&bytes)),
        SnapshotRead::Path(path) => {
            match crate::working_file::inspect_working_image(&repo, &path)? {
                crate::working_file::WorkingImageInspection::Ready(inspection) => {
                    let current = Oid::hash_object(ObjectType::Blob, &inspection.bytes)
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
            return find_working_image_by_oid(&repo, oid)?
                .ok_or_else(|| git_err("image_blob_header", error));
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
    Ok(image_blob_read(blob.content()))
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
