use crate::guest_layers::{host_architecture, pinned_artifact};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::guest_artifact::valid_digest;
use std::fs::{DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

pub const IMPORT_CHUNK_BYTES: usize = 192 * 1024;
const IMPORT_CHUNK_BASE64_BYTES: usize = IMPORT_CHUNK_BYTES.div_ceil(3) * 4;
pub const MAX_IMPORT_BLOB_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_IMPORT_BLOBS: usize = 8;
const IMPORT_DIRECTORY: &str = "guest-layer-import";
const BLOB_DIRECTORY: &str = "blobs/sha256";
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const PRIVATE_FILE_MODE: u32 = 0o600;
const BLOCKING_WORKER_FAILED: &str = "guest layer import worker failed";
const CHUNK_OUT_OF_ORDER: &str = "guest layer import chunk offset does not match the staged bytes";
const BLOB_TOO_LARGE: &str = "guest layer import blob exceeds the size cap";
const TOO_MANY_BLOBS: &str = "guest layer import has too many blobs";
const IMPORT_UNAVAILABLE: &str = "guest layer import staging is unavailable";

pub fn staging_root(data_dir: &Path, name: &str) -> Result<PathBuf> {
    pinned_artifact(host_architecture()?, name)?;
    Ok(data_dir.join(IMPORT_DIRECTORY).join(name))
}

pub async fn begin(data_dir: &Path, name: &str) -> Result<String> {
    let manifest_digest = pinned_artifact(host_architecture()?, name)?.oci_digest().to_owned();
    let root = staging_root(data_dir, name)?;
    blocking(move || {
        remove_tree(&root)?;
        DirBuilder::new()
            .recursive(true)
            .mode(PRIVATE_DIRECTORY_MODE)
            .create(root.join(BLOB_DIRECTORY))
            .map_err(|_| unavailable())
    })
    .await?;
    Ok(manifest_digest)
}

pub async fn append(
    data_dir: &Path,
    name: &str,
    digest: String,
    offset: u64,
    encoded: String,
) -> Result<()> {
    if !valid_digest(&digest) || encoded.len() > IMPORT_CHUNK_BASE64_BYTES {
        return Err(invalid());
    }
    let bytes = STANDARD.decode(encoded).map_err(|_| invalid())?;
    let blobs = staging_root(data_dir, name)?.join(BLOB_DIRECTORY);
    blocking(move || {
        let end = offset.checked_add(bytes.len() as u64).ok_or_else(invalid)?;
        if end > MAX_IMPORT_BLOB_BYTES {
            return Err(Error::Validation { reason: BLOB_TOO_LARGE.to_owned() });
        }
        let path = blobs.join(&digest);
        let mut options = OpenOptions::new();
        if offset == 0 {
            if std::fs::read_dir(&blobs).map_err(|_| unavailable())?.count() >= MAX_IMPORT_BLOBS {
                return Err(Error::Validation { reason: TOO_MANY_BLOBS.to_owned() });
            }
            options.write(true).create_new(true);
        } else {
            options.append(true);
        }
        let mut file = options.mode(PRIVATE_FILE_MODE).open(&path).map_err(|_| unavailable())?;
        if file.metadata().map_err(|_| unavailable())?.len() != offset {
            return Err(Error::Validation { reason: CHUNK_OUT_OF_ORDER.to_owned() });
        }
        file.write_all(&bytes).map_err(|_| unavailable())
    })
    .await
}

pub async fn discard(data_dir: &Path, name: &str) -> Result<()> {
    let root = staging_root(data_dir, name)?;
    blocking(move || remove_tree(&root)).await
}

fn remove_tree(root: &Path) -> Result<()> {
    match std::fs::remove_dir_all(root) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(unavailable()),
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Error::Validation { reason: BLOCKING_WORKER_FAILED.to_owned() })?
}

fn invalid() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::InvalidGuestDigest,
    }
}

fn unavailable() -> Error {
    Error::Validation { reason: IMPORT_UNAVAILABLE.to_owned() }
}
