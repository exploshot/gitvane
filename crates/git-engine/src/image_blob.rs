use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::ImageBlobRead;

use crate::repository::{git_err, open_repository};
use crate::validation::validated_oid;

pub const MAX_IMAGE_BLOB_BYTES: usize = 4 * 1024 * 1024;
const SNAPSHOT_LOCK_OPERATION: &str = "image_snapshot_lock";

#[derive(Default)]
struct ImageSnapshots {
    file: Option<File>,
    entries: HashMap<(PathBuf, Oid), (u64, usize)>,
}

static IMAGE_SNAPSHOTS: OnceLock<Mutex<ImageSnapshots>> = OnceLock::new();

fn snapshots() -> &'static Mutex<ImageSnapshots> {
    IMAGE_SNAPSHOTS.get_or_init(|| Mutex::new(ImageSnapshots::default()))
}

fn snapshot_error() -> Error {
    Error::Git {
        operation: SNAPSHOT_LOCK_OPERATION,
        detail: "image snapshot cache is unavailable".to_string(),
    }
}

fn snapshot_io_error(operation: &'static str, error: std::io::Error) -> Error {
    Error::Git { operation, detail: error.to_string() }
}

pub(crate) fn snapshot_workdir_image(repo: &Repository, bytes: Vec<u8>) -> Result<String, Error> {
    if bytes.len() > MAX_IMAGE_BLOB_BYTES {
        return Err(Error::Validation {
            reason: "image snapshot exceeds preview size".to_string(),
        });
    }
    let oid = Oid::hash_object(ObjectType::Blob, &bytes)
        .map_err(|error| git_err("image_snapshot_hash", error))?;
    let key = (repo.path().to_path_buf(), oid);
    let mut cache = snapshots().lock().map_err(|_| snapshot_error())?;
    if !cache.entries.contains_key(&key) {
        if cache.file.is_none() {
            cache.file = Some(
                tempfile::tempfile()
                    .map_err(|error| snapshot_io_error("image_snapshot_create", error))?,
            );
        }
        let file = cache.file.as_mut().ok_or_else(snapshot_error)?;
        let offset = file
            .seek(SeekFrom::End(0))
            .map_err(|error| snapshot_io_error("image_snapshot_seek", error))?;
        file.write_all(&bytes).map_err(|error| snapshot_io_error("image_snapshot_write", error))?;
        cache.entries.insert(key, (offset, bytes.len()));
    }
    Ok(oid.to_string())
}

pub fn is_image_path(path: &str) -> bool {
    let extension = path.rsplit_once('.').map(|(_, extension)| extension);
    extension.is_some_and(|value| {
        ["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg"]
            .iter()
            .any(|allowed| value.eq_ignore_ascii_case(allowed))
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
    } else if std::str::from_utf8(bytes).ok().is_some_and(|text| {
        let text = text.trim_start_matches('\u{feff}').trim_start();
        text.starts_with("<svg") || text.starts_with("<?xml") && text.contains("<svg")
    }) {
        Some("image/svg+xml")
    } else {
        None
    }
}

pub fn read_image_blob(repo_path: &str, oid: &str) -> Result<ImageBlobRead, Error> {
    let oid = validated_oid(oid)?;
    let repo = open_repository(repo_path)?;
    let mut cache = snapshots().lock().map_err(|_| snapshot_error())?;
    if let Some((offset, size)) = cache.entries.get(&(repo.path().to_path_buf(), oid)).copied() {
        let file = cache.file.as_mut().ok_or_else(snapshot_error)?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|error| snapshot_io_error("image_snapshot_seek", error))?;
        let mut bytes = vec![0; size];
        file.read_exact(&mut bytes)
            .map_err(|error| snapshot_io_error("image_snapshot_read", error))?;
        return Ok(image_blob_read(&bytes));
    }
    drop(cache);
    let odb = repo.odb().map_err(|error| git_err("image_blob_odb", error))?;
    let (size, kind) = odb.read_header(oid).map_err(|error| git_err("image_blob_header", error))?;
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

fn image_blob_read(bytes: &[u8]) -> ImageBlobRead {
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
